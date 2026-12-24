#!/usr/bin/env bash
# Check the Rust workspace: usage: scripts/verify.sh [lint | tests SHARE/SHARES]
#
# Without a part, everything. CI runs the parts on separate machines: `lint` is
# all but the tests, and `tests 1/5` the first of five shares of them.
set -euo pipefail

part=${1:-all}
case "$part:$#" in
    all:0 | lint:1 | tests:2) ;;
    *) echo "usage: scripts/verify.sh [lint | tests SHARE/SHARES]" >&2; exit 2 ;;
esac

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

if [[ "$part" == tests ]]; then
    exec ./scripts/run_tests.py "$2"
fi

METADATA_DIR="$(mktemp -d -t rusty-engine-verify-metadata.XXXXXX)"
trap 'rm -rf "$METADATA_DIR"' EXIT
METADATA_PATH="$METADATA_DIR/cargo-metadata.json"

cargo fmt --all --check
# web/ has a lockfile of its own, which a crate added here changes too.
cargo update --workspace --locked --manifest-path web/Cargo.toml || {
    echo "web/Cargo.lock is out of date: cargo update --workspace --manifest-path web/Cargo.toml" >&2
    exit 1
}
# The dependency checker and architecture tests share this resolved graph.
cargo metadata --format-version 1 --locked --all-features > "$METADATA_PATH"
./scripts/audit-standalone.sh
python3 ./scripts/dependency_boundary_check.py --metadata "$METADATA_PATH"
PYTHONDONTWRITEBYTECODE=1 python3 ./scripts/test_architecture_checks.py --metadata "$METADATA_PATH"
cargo clippy --workspace --all-targets --locked -- -D warnings
# Every test target runs, including new renderer targets. Individual
# hardware-only tests stay visibly ignored here and run through the GPU lane.
# Last, since it ends with what the adapter kept the tests from checking.
if [[ "$part" == all ]]; then
    ./scripts/run_tests.py
fi
