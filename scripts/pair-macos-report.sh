#!/usr/bin/env bash
# Reports a failed osx-arm64 pair build on den-agents (Den #11946).
#
# The pair-macos workflow builds the osx-arm64 pair after a pair has
# published and attaches it to the release; nothing waits on it (Patch), and a
# failure only leaves that release without osx-arm64. The user timer
# rusty-pair-macos-report.timer on den-agents runs this every 30 minutes. Each
# failed pair-macos run on main is sent once as crew mail from
# system/pair-macos to the rusty-engine.lead seat, or to each --to address,
# naming the pair and the failing step.
#
#   scripts/pair-macos-report.sh [--run ID] [--dry-run] [--to ADDRESS]...
#
# --run looks at that one run whether or not it was reported; --dry-run prints
# each message instead of sending it and records nothing. crew-system refuses
# to run inside an agent session: run a manual round with
# `env -u CLAUDE_CODE_SESSION_ID -u CLAUDECODE`.
set -euo pipefail

repo=FuzzySlipper/rusty-engine
state=$HOME/.local/state/rusty-pair-macos-report
runs_listed=30
only_run=
dry_run=false
recipients=()

while (($#)); do
    case $1 in
        --run) only_run=$2; shift 2 ;;
        --dry-run) dry_run=true; shift ;;
        --to) recipients+=("$2"); shift 2 ;;
        *) echo "usage: $0 [--run ID] [--dry-run] [--to ADDRESS]..." >&2; exit 2 ;;
    esac
done
((${#recipients[@]})) || recipients=(rusty-engine.lead)
mkdir -p "$state/reported"

# Each run is named `pair-macos <pair version or revision>`.
if [[ -n $only_run ]]; then
    runs=$(gh api "repos/$repo/actions/runs/$only_run" \
        --jq '[.id, .run_attempt, .conclusion, .display_title, .html_url] | @tsv')
else
    runs=$(gh run list -R "$repo" --workflow pair-macos.yml --branch main --status completed --limit "$runs_listed" \
        --json databaseId,attempt,conclusion,displayTitle,url \
        --jq '.[] | [.databaseId, .attempt, .conclusion, .displayTitle, .url] | @tsv')
fi

while IFS=$'\t' read -r id attempt conclusion title url; do
    [[ -n $id ]] || continue
    key=$id-$attempt
    [[ -n $only_run || ! -e $state/reported/$key ]] || continue
    if [[ $conclusion != failure && $conclusion != timed_out ]]; then
        $dry_run || touch "$state/reported/$key"
        continue
    fi
    pair=${title#pair-macos }
    [[ $pair == 0.1.0-dev.* ]] || pair=0.1.0-dev.${pair:0:12}
    failed=$(gh api "repos/$repo/actions/runs/$id/attempts/$attempt/jobs" --paginate \
        --jq '.jobs[] | select(.conclusion == "failure" or .conclusion == "timed_out")
              | "\(.name): \([.steps[] | select(.conclusion == "failure") | .name][0] // .conclusion)\t\(.html_url)"' |
        head -n 1)
    step=${failed%%$'\t'*}
    job_url=${failed#*$'\t'}
    message="pair-macos failed for Engine pair $pair, at \"${step:-$conclusion}\".

${job_url:-$url}

Its release has no osx-arm64 archives; a Mac's \`rusty install\` of it says so. Rerun the failed jobs, or dispatch pair-macos with this version once the cause is fixed. pair-macos never holds back \`pair\` (Den #11946).
Answer on Den rusty-engine #11946 or to the rusty-engine.lead seat; replies to this sender are not delivered."
    if $dry_run; then
        printf '%s\n\n' "$message"
        continue
    fi
    all=true
    for address in "${recipients[@]}"; do
        crew-system --name pair-macos send --to "$address" --op "pair-macos-$key-$address" - <<<"$message" \
            || { all=false; echo "pair-macos-report: could not send $pair to $address" >&2; }
    done
    if $all; then
        touch "$state/reported/$key"
    fi
done <<<"$runs"
