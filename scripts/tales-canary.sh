#!/usr/bin/env bash
# One round of the Rusty Tales canary on den-agents (Den #11918).
#
# Builds, tests and serves Rusty Tales' main on the newest published Engine
# pair, as a product receives it (never --engine-source), and reports it. It
# never gates a release: pairs are already published when it runs.
# A user systemd timer on den-agents runs it (docs/verification.md).
#
#   scripts/tales-canary.sh [--pair VERSION] [--tales REPOSITORY] [--state DIR] [--to ADDRESS]...
#
# Reports go as crew mail from system/tales-canary (crew-system) to the
# rusty-engine.lead and rusty-tales.lead seats, or to each --to address.
# crew-system refuses to run inside an agent session: run a manual round with
# `env -u CLAUDE_CODE_SESSION_ID -u CLAUDECODE`.
#
# A pair that already has a result is skipped. After a good build the tests and
# the serve check both run. A failing step runs once more on Tales' own pin, so
# the report says which failures are new with the pair. An outcome that repeats
# the last one sent is recorded, not sent again.
set -uo pipefail

engine_repo=FuzzySlipper/rusty-engine
tales=git@github.com:FuzzySlipper/rusty-tales.git
state=$HOME/.local/state/rusty-tales-canary
project=src/RustyTales.Game/RustyTales.Game.csproj
tests=tests/RustyTales.Tests
bootstrap_id='"id":"rusty-tales"'
results_kept_days=30
pair=
recipients=()

while (($#)); do
    case $1 in
        --pair) pair=$2; shift 2 ;;
        --tales) tales=$2; shift 2 ;;
        --state) state=$2; shift 2 ;;
        --to) recipients+=("$2"); shift 2 ;;
        *) echo "usage: $0 [--pair VERSION] [--tales REPOSITORY] [--state DIR] [--to ADDRESS]..." >&2; exit 2 ;;
    esac
done
((${#recipients[@]})) || recipients=(rusty-engine.lead rusty-tales.lead)
state=$(realpath -m "$state")

# One round at a time. Children get the lock's descriptor closed (9>&-):
# dotnet's build servers outlive the round and would keep holding it.
mkdir -p "$state/results"
exec 9>"$state/lock"
flock -n 9 || { echo "tales-canary: another round is running"; exit 0; }

if [[ -z $pair ]]; then
    tag=$(gh release list --repo "$engine_repo" --limit 20 --json tagName,isDraft,createdAt \
        --jq '[.[] | select(.isDraft | not) | select(.tagName | startswith("csharp-sdk-v"))] | sort_by(.createdAt) | last | .tagName') || exit 1
    pair=${tag#csharp-sdk-v}
fi
[[ -n $pair ]] || { echo "tales-canary: no published pair found" >&2; exit 1; }

out=$state/results/$pair
if [[ -f $out/result ]]; then
    echo "tales-canary: $pair already has a result ($(cat "$out/result"))"
    exit 0
fi
rm -rf "$out"
mkdir -p "$out"

# The canary's own pair cache: a pair is about 250 MB and several publish a
# day, so it keeps only the pairs of the current round. XDG_CACHE_HOME is where
# rusty and Tales' Directory.Build.props already look for pairs.
export XDG_CACHE_HOME=$state/cache
checkout=$state/rusty-tales
if [[ -d $checkout/.git ]]; then
    git -C "$checkout" remote set-url origin "$tales"
else
    rm -rf "$checkout"
    git clone -q "$tales" "$checkout" || exit 1
fi
git -C "$checkout" fetch -q origin main || exit 1
git -C "$checkout" reset -q --hard origin/main
git -C "$checkout" clean -qfdx
cd "$checkout" || exit 1
commit=$(git rev-parse HEAD)
pin=$(sed -n 's|.*<RustyEnginePackageVersion>\([^<]*\)</RustyEnginePackageVersion>.*|\1|p' Directory.Build.props)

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
        build) rusty build --project "$project" ;;
        test) dotnet test "$tests" ;;
        serve) serve ;;
    esac
}

# What failed, one line each: compiler errors, failed tests, host faults. They
# tell a repeat from a new failure and a pair's failures from Tales' own.
failure_lines() {
    [[ -f $1 ]] || return 0
    grep -E ': error [A-Z]+[0-9]+|^ +Failed [A-Za-z_]|^error|faulted|served at' "$1" \
        | sed -E "s|$checkout/||g; s/ \[[0-9.]+ m?s\]$//" | sort -u | head -n 40
}

# The same lines with each failed test's first error line, in log order.
failure_details() {
    grep -E -A2 ': error [A-Z]+[0-9]+|^ +Failed [A-Za-z_]|^error|faulted|served at' "$1" \
        | grep -vE '^--$|Error Message:' | sed -E "s|$checkout/||g" | awk '!seen[$0]++' | head -n 40
}

failed=()
if ! rusty update --project "$project" --to "$pair" >"$out/update.log" 2>&1 9>&-; then
    failed=(update)
elif ! step build >"$out/build.log" 2>&1 9>&-; then
    failed=(build)
else
    for name in test serve; do
        step "$name" >"$out/$name.log" 2>&1 9>&- || failed+=("$name")
    done
fi

# Run each failing step on Tales' own pin and split its lines into new and known.
# known_only stays true while every failure so far also fails on the pin.
declare -A baseline
known_only=false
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
${fresh:-  (none)}
Also failing on the pin, so not this pair's:
${known:-  (none line for line; compare the two logs)}"
        done
    fi
fi

# Keep only this round's pairs, and results from the last month.
for dir in "$XDG_CACHE_HOME"/rusty-engine/pairs/*; do
    case ${dir##*/} in "$pair" | "$pin") ;; *) rm -rf "$dir" ;; esac
done
find "$state/results" -mindepth 1 -maxdepth 1 -type d -mtime +"$results_kept_days" -exec rm -rf {} +

if ((${#failed[@]} == 0)); then
    result=pass
    signature=pass
    report="Rusty Tales canary: Tales main ${commit:0:12} builds, passes RustyTales.Tests and serves on Engine pair $pair. Logs: $out"
else
    result="fail:$(IFS=,; echo "${failed[*]}")"
    signature=$(for name in "${failed[@]}"; do echo "$name"; failure_lines "$out/$name.log"; done | sha256sum | cut -c1-16)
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
[[ $result == pass ]] && echo "$report" >"$out/report.md"
# Nothing reads mail sent to system/tales-canary.
echo "Answer on Den rusty-engine #11918 or to the rusty-engine.lead seat; replies to this sender are not delivered." >>"$out/report.md"

echo "$signature" >"$out/signature"
echo "$result" >"$out/result"
echo "tales-canary: $pair $result (Tales ${commit:0:12}, pin $pin)"

# Sends the report to one crew address. The operation id names the pair, the
# outcome and the address, so a retried round sends nothing new.
deliver() {
    crew-system --name tales-canary send --to "$1" --op "tales-canary-$pair-$signature-$1" - <"$2"
}

# Only an outcome that reached every address counts as told.
if [[ $signature == "$(cat "$state/delivered" 2>/dev/null)" ]]; then
    echo "tales-canary: same outcome as the last report sent; recorded, not sent again"
else
    delivered=true
    for address in "${recipients[@]}"; do
        deliver "$address" "$out/report.md" || { delivered=false; echo "tales-canary: could not send to $address" >&2; }
    done
    $delivered && echo "$signature" >"$state/delivered"
fi
[[ $result == pass ]]
