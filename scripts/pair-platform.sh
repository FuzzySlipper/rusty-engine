# Sourced by the pair scripts: the target this machine builds. Windows builds
# run in Git Bash inside the MSVC developer environment; macOS builds with GNU
# coreutils, tar and findutils first on PATH (build-macos-pair.sh).
case "$(uname -s)" in
    MINGW* | MSYS*)
        pair_target=win-x64 pair_exe=.exe
        # jq writes CRLF on Windows unless asked for binary output.
        jq() { command jq -b "$@"; }
        ;;
    Darwin) pair_target=osx-arm64 pair_exe= ;;
    *) pair_target=linux-x64 pair_exe= ;;
esac
