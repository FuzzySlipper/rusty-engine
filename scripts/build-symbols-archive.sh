#!/usr/bin/env bash
set -euo pipefail

# Archive this exact revision's debug information for one target:
# rusty-engine-symbols-<version>-<target>.tar.xz and its .sha256. <directory>
# holds runtime-pack/ and, on targets with a desktop pack, desktop-pack/, which
# build-csharp-release-pair.sh and
# build-desktop-runtime-pack-archive.sh wrote there with --symbols, each file
# at the path it has in an installed pair, so the archive unpacks over one
# (docs/runtime-profiling.md).
#
# usage: scripts/build-symbols-archive.sh --symbols <directory> --output <new-directory>
script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
source "$script_dir/pair-platform.sh"
[[ $# -eq 4 && $1 == --symbols && $3 == --output ]] || {
    echo "usage: scripts/build-symbols-archive.sh --symbols <directory> --output <new-directory>" >&2
    exit 2
}
symbols=$2
output=$4

version=$("$script_dir/build-csharp-release-pair.sh" --print-version)
name="rusty-engine-symbols-$version-$pair_target.tar.xz"
packs=(runtime-pack)
if [[ -d "$symbols/desktop-pack" ]]; then
    packs+=(desktop-pack)
    # The desktop pack takes every binary but its host from the runtime pack:
    # the archive holds one copy of their debug information and a hard link.
    while IFS= read -r file; do
        [[ ! -e "$symbols/desktop-pack/$file" ]] || continue
        install -d "$symbols/desktop-pack/$(dirname "$file")"
        ln "$symbols/runtime-pack/$file" "$symbols/desktop-pack/$file"
    done < <(cd "$symbols/runtime-pack" && find . -type f)
fi
mkdir "$output"
tar --mtime="@$(git -C "$script_dir" show -s --format=%ct HEAD)" --owner=0 --group=0 --numeric-owner --sort=name \
    -C "$symbols" -cf - "${packs[@]}" | xz -T0 -1 > "$output/$name"
(cd "$output" && sha256sum "$name" > "$name.sha256")
printf '%s\n' "$output/$name"
