# Sourced by the pair scripts: the target this machine builds. Windows builds
# run in Git Bash inside the MSVC developer environment.
case "$(uname -s)" in
    MINGW* | MSYS*)
        pair_target=win-x64 pair_exe=.exe
        # jq writes CRLF on Windows unless asked for binary output.
        jq() { command jq -b "$@"; }
        ;;
    *) pair_target=linux-x64 pair_exe= ;;
esac

# Archive a pack's debug information, with its .sha256, so that it unpacks
# over the installed pack: archive_symbols <directory> <archive.tar.xz> <mtime>
archive_symbols() {
    tar --sort=name --mtime="@$3" --owner=0 --group=0 --numeric-owner -C "$1" -cf - . | xz -T0 -1 > "$2"
    (cd "$(dirname "$2")" && sha256sum "$(basename "$2")" > "$(basename "$2").sha256")
}
