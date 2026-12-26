#!/usr/bin/env bash
# The Rusty Tales canary on den-agents (Den #11918).
#
# Builds, tests and serves Rusty Tales' main on each published Engine pair, as
# a product receives it (never --engine-source), and reports it. It never
# gates a release: pairs are already published when it runs. A user systemd
# timer on den-agents runs it (docs/verification.md).
#
#   scripts/tales-canary.sh [--pair VERSION] [--tales REPOSITORY] [--state DIR] [--to ADDRESS]...
#
# Each run checks the published pairs that have no result yet, in the order
# they were published, at most 3 a run so a backlog after downtime stays short
# (the rest wait for the next run). Pairs published before the canary's first
# run are left alone: that run checks only the newest. --pair checks just that
# pair. After a good build the tests and the serve check
# both run. A step that fails runs again on the pair: den-agents can be busy
# enough to break a test's time limit. If it then passes, the pair passes and
# the report says so. If not, the step runs on Tales' own pin, so the report
# says which failures are new with the pair.
#
# Reports go as crew mail from system/tales-canary (crew-system) to the
# rusty-engine.lead and rusty-tales.lead seats, or to each --to address. A
# report that did not reach every address is sent again on the next run; an
# outcome that repeats the last one sent is recorded, not sent again.
# crew-system refuses to run inside an agent session: run a manual round with
# `env -u CLAUDE_CODE_SESSION_ID -u CLAUDECODE`.
set -uo pipefail

engine_repo=FuzzySlipper/rusty-engine
tales=git@github.com:FuzzySlipper/rusty-tales.git
state=$HOME/.local/state/rusty-tales-canary
project=src/RustyTales.Game/RustyTales.Game.csproj
tests=tests/RustyTales.Tests
bootstrap_id='"id":"rusty-tales"'
results_kept_days=30
releases_listed=100
pairs_per_run=3
only_pair=
recipients=()

while (($#)); do
    case $1 in
        --pair) only_pair=$2; shift 2 ;;
        --tales) tales=$2; shift 2 ;;
        --state) state=$2; shift 2 ;;
        --to) recipients+=("$2"); shift 2 ;;
        *) echo "usage: $0 [--pair VERSION] [--tales REPOSITORY] [--state DIR] [--to ADDRESS]..." >&2; exit 2 ;;
    esac
done
((${#recipients[@]})) || recipients=(rusty-engine.lead rusty-tales.lead)
state=$(realpath -m "$state")

# One run at a time. Children get the lock's descriptor closed (9>&-):
# dotnet's build servers outlive the run and would keep holding it.
mkdir -p "$state/results"
exec 9>"$state/lock"
flock -n 9 || { echo "tales-canary: another run is going"; exit 0; }

# The canary's own pair cache: a pair is about 250 MB and several publish a
# day, so it keeps only the pairs of the current round. XDG_CACHE_HOME is where
# rusty and Tales' Directory.Build.props already look for pairs.
export XDG_CACHE_HOME=$state/cache
checkout=$state/rusty-tales

serve() {
    local started url status=1
    started=$(rusty dev start --project "$project" --label tales-canary) || return 1
    url=$(jq -r .url <<<"$started")
    curl -sf "${url%/}/product-bootstrap.json" -o bootstrap.json && grep -qF "$bootstrap_id" bootstrap.json && status=0
    ((status == 0)) || echo "The product served at $url without $bootstrap_id in /product-bootstrap.json."
    sed -n 1,400p "$(jq -r .log <<<"$started")" 2>/dev/null
    rusty dev stop "$(jq -r .id <<<"$started")"
    return $status
}

step() {
    case $1 in
        # rusty update installs nothing when Tales already pins the pair, so
        # install the pin it leaves either way.
        update) rusty update --project "$project" --to "$pair" && rusty install ;;
        build) rusty build --project "$project" ;;
        test) dotnet test "$tests" ;;
        serve) serve ;;
    esac
}

# Runs a step on the pair, again if it fails: the last run is the one judged
# (NAME.log), and the first failure is kept (NAME-first.log). Sets `check`'s
# `retried`.
step_on_pair() {
    step "$1" >"$out/$1.log" 2>&1 9>&- && return
    mv "$out/$1.log" "$out/$1-first.log"
    step "$1" >"$out/$1.log" 2>&1 9>&- || return
    retried+=("$1")
}

# What failed, one line each: compiler errors, rusty CLI diagnostics
# (RUSTY_NETWORK: and the like), host faults, an aborted test run (a crashed
# test host), and each failed
# test with its whole error message (up to 12 lines, joined with " | "), so
# the same test failing with other values is a different line. They tell a
# repeat from a new failure and a pair's failures from Tales' own. A test's
# temporary folder has a new random name each run, so that name is left out.
failure_lines() {
    [[ -f $1 ]] || return 0
    sed -E "s|$checkout/||g; s/[0-9a-f]{8}(-?[0-9a-f]{4}){3}-?[0-9a-f]{12}/<random>/g" "$1" | awk '
        function flush() { if (name != "") print name (text != "" ? ": " text : ""); name = ""; text = ""; lines = 0; message = 0 }
        /Test Run Aborted|test run was aborted|Test host process crashed/ { flush(); print; next }
        /^ +Failed [A-Za-z_]/ { flush(); sub(/ \[[0-9.]+ m?s\]$/, ""); name = $0; next }
        name != "" && /^ +Error Message:/ { message = 1; next }
        name != "" && message && /^ +Stack Trace:/ { flush(); next }
        name != "" && message {
            line = $0; gsub(/^ +| +$/, "", line); gsub(/ +/, " ", line)
            if (line != "" && lines++ < 12) text = text (text != "" ? " | " : "") line
            next
        }
        /: error [A-Z]+[0-9]+|^error|RUSTY_[A-Z_]+:|faulted|served at/ { print }
        END { flush() }' | sort -u
}

aborted='Test Run Aborted|test run was aborted|Test host process crashed'

# Lines for the report: an aborted run first, at most 40, then how many more.
shown() {
    local lines count
    lines=$({ grep -E "$aborted" <<<"$1"; grep -vE "$aborted" <<<"$1"; } | sed '/^$/d')
    count=$(grep -c . <<<"$lines")
    head -n 40 <<<"$lines"
    ((count <= 40)) || echo "  ... and $((count - 40)) more"
}

# The same lines with each failed test's first error line, an aborted run
# first, then in log order, at most 40.
failure_details() {
    { grep -E "$aborted" "$1"; grep -E -A2 ": error [A-Z]+[0-9]+|^ +Failed [A-Za-z_]|^error|RUSTY_[A-Z_]+:|$aborted|faulted|served at" "$1"; } \
        | grep -vE '^--$|Error Message:' | sed -E "s|$checkout/||g" | awk '!seen[$0]++' | head -n 40
}

# Checks one pair and writes its result, signature and report into its
# results directory. Fails without a result when the round could not run (no
# Tales checkout), so the next run tries again.
check() {
    local pair=$1 out=$state/results/$1 commit pin name fresh known details known_only=false failed=() retried=() result signature
    local -A baseline
    rm -rf "$out"
    mkdir -p "$out"
    if [[ -d $checkout/.git ]]; then
        git -C "$checkout" remote set-url origin "$tales"
    else
        rm -rf "$checkout"
        git clone -q "$tales" "$checkout" || return 1
    fi
    git -C "$checkout" fetch -q origin main || return 1
    git -C "$checkout" reset -q --hard origin/main
    git -C "$checkout" clean -qfdx
    cd "$checkout" || return 1
    commit=$(git rev-parse HEAD)
    pin=$(sed -n 's|.*<RustyEnginePackageVersion>\([^<]*\)</RustyEnginePackageVersion>.*|\1|p' Directory.Build.props)

    if ! step_on_pair update; then
        failed=(update)
    elif ! step_on_pair build; then
        failed=(build)
    else
        for name in test serve; do
            step_on_pair "$name" || failed+=("$name")
        done
    fi

    # Run each failing step on Tales' own pin and split its lines into new and
    # known. known_only stays true while every failure so far also fails on
    # the pin, line for line.
    if ((${#failed[@]})) && [[ ${failed[0]} != update && $pin != "$pair" ]]; then
        git checkout -q -- Directory.Build.props
        if ! rusty install >"$out/pin-install.log" 2>&1 9>&-; then
            for name in "${failed[@]}"; do baseline[$name]="Tales' own pin $pin could not be installed to compare (pin-install.log)."; done
        else
            known_only=true
            for name in "${failed[@]}"; do
                if step "$name" >"$out/$name-on-pin.log" 2>&1 9>&-; then
                    baseline[$name]="On Tales' own pin $pin this step passes, so this pair is the suspect."
                    known_only=false
                    continue
                fi
                fresh=$(comm -23 <(failure_lines "$out/$name.log") <(failure_lines "$out/$name-on-pin.log"))
                known=$(comm -12 <(failure_lines "$out/$name.log") <(failure_lines "$out/$name-on-pin.log"))
                [[ -z $fresh && -n $known ]] || known_only=false
                baseline[$name]="On Tales' own pin $pin this step fails too ($name-on-pin.log).
New with this pair:
$(if [[ -n $fresh ]]; then shown "$fresh"; else echo "  (none)"; fi)
Also failing on the pin, so not this pair's:
$(if [[ -n $known ]]; then shown "$known"; else echo "  (none line for line; compare the two logs)"; fi)"
            done
        fi
    fi

    # Keep only this round's pairs, and logs and reports from the last month.
    # A pair's small result files stay, so it is never checked again.
    for dir in "$XDG_CACHE_HOME"/rusty-engine/pairs/*; do
        case ${dir##*/} in "$pair" | "$pin") ;; *) rm -rf "$dir" ;; esac
    done
    find "$state/results" -mindepth 2 -maxdepth 2 \( -name '*.log' -o -name report.md \) -mtime +"$results_kept_days" -delete

    if ((${#failed[@]} == 0)); then
        result=pass
        signature=pass
        echo "Rusty Tales canary: Tales main ${commit:0:12} builds, passes RustyTales.Tests and serves on Engine pair $pair. Logs: $out" >"$out/report.md"
    else
        result="fail:$(IFS=,; echo "${failed[*]}")"
        # The outcome: what failed and how it compares with the pin, so the
        # same failure becoming new with a pair is a different outcome.
        # A failed step with no line the parser knows can't be compared, so
        # its outcome names the pair and is never taken for a repeat.
        signature=$({
            for name in "${failed[@]}"; do
                echo "$name"; failure_lines "$out/$name.log"; echo "${baseline[$name]:-}"
                [[ -n $(failure_lines "$out/$name.log") ]] || echo "unclassified $pair"
            done
            echo "$known_only"
        } | sha256sum | cut -c1-16)
        {
            if $known_only; then
                echo "Rusty Tales canary: nothing new on Engine pair $pair; Tales main ${commit:0:12} still fails its own known ${failed[*]} failures (also on its pin $pin)."
            else
                echo "Rusty Tales canary: Tales main ${commit:0:12} fails at **${failed[*]}** on Engine pair $pair (report only; the pair stays published)."
            fi
            for name in "${failed[@]}"; do
                details=$(failure_details "$out/$name.log")
                echo
                echo "**$name** ($out/$name.log)"
                [[ -n ${baseline[$name]:-} ]] && echo "${baseline[$name]}"
                echo '```'
                echo "${details:-$(tail -n 20 "$out/$name.log")}"
                echo '```'
            done
            echo
            echo "Release notes: https://github.com/$engine_repo/releases/tag/csharp-sdk-v$pair"
            echo "Reproduce: in a Tales checkout, \`rusty update --to $pair\`, then \`rusty build\`, \`dotnet test $tests\`, or \`rusty dev\` and /product-bootstrap.json."
        } >"$out/report.md"
    fi
    for name in "${retried[@]}"; do
        details=$(failure_details "$out/$name-first.log")
        echo
        echo "**$name** failed once on this pair and passed when run again ($out/$name-first.log). A busy machine does that, and so does a fault that comes and goes."
        echo '```'
        echo "${details:-$(tail -n 20 "$out/$name-first.log")}"
        echo '```'
    done >>"$out/report.md"
    ((${#retried[@]} == 0)) || touch "$out/retried"
    # Nothing reads mail sent to system/tales-canary.
    echo "Answer on Den rusty-engine #11918 or to the rusty-engine.lead seat; replies to this sender are not delivered." >>"$out/report.md"
    echo "$signature" >"$out/signature"
    echo "$result" >"$out/result"
    echo "tales-canary: $pair $result (Tales ${commit:0:12}, pin $pin)"
}

# Sends a pair's report to every address, unless it repeats the last outcome
# sent and no step had to run again. The operation id names the pair, the outcome and the address, so
# sending again after a partial failure reaches only the missed addresses.
# Only a report that reached every address is marked sent.
report() {
    local pair=$1 out=$state/results/$1 signature address all=true
    signature=$(cat "$out/signature")
    if [[ $signature == "$(cat "$state/delivered" 2>/dev/null)" && ! -f $out/retried ]]; then
        echo "tales-canary: $pair has the same outcome as the last report sent; recorded, not sent again"
    else
        for address in "${recipients[@]}"; do
            crew-system --name tales-canary send --to "$address" --op "tales-canary-$pair-$signature-$address" - <"$out/report.md" \
                || { all=false; echo "tales-canary: could not send $pair to $address" >&2; }
        done
        $all || return 1
        echo "$signature" >"$state/delivered"
    fi
    touch "$out/sent"
}

status=0

# Reports from earlier runs that did not reach every address, oldest first.
while read -r out; do
    [[ -f $out/result && -f $out/report.md && ! -f $out/sent ]] || continue
    report "$(basename "$out")" || status=1
done < <(ls -dtr "$state"/results/*/ 2>/dev/null)

if [[ -n $only_pair ]]; then
    pairs=("- $only_pair")
else
    # Published pairs in publication order, as "publishedAt version". A pair
    # is staged as a draft and published later, so its publication time, not
    # its creation, says when it became a candidate. $state/since is the
    # first run's newest publication time; nothing published before it is
    # checked.
    listed=$(gh release list --repo "$engine_repo" --limit "$releases_listed" --json tagName,isDraft,publishedAt \
        --jq '[.[] | select(.isDraft | not) | select(.tagName | startswith("csharp-sdk-v"))] | sort_by(.publishedAt) | .[] | "\(.publishedAt) \(.tagName | ltrimstr("csharp-sdk-v"))"') || exit 1
    [[ -s $state/since ]] || tail -n 1 <<<"$listed" | cut -d' ' -f1 >"$state/since"
    mapfile -t pairs < <(awk -v since="$(cat "$state/since")" '$1 >= since' <<<"$listed")
fi

checked=0
for entry in "${pairs[@]}"; do
    [[ -n $entry ]] || continue
    pair=${entry#* }
    [[ -f $state/results/$pair/result ]] && continue
    if ((checked == pairs_per_run)); then
        echo "tales-canary: $pairs_per_run pairs checked; $pair and later wait for the next run"
        break
    fi
    checked=$((checked + 1))
    (check "$pair") || { echo "tales-canary: $pair could not be checked; the next run tries again" >&2; exit 1; }
    report "$pair" || status=1
    [[ $(cat "$state/results/$pair/result") == pass ]] || status=1
done
exit $status
