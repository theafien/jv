#!/usr/bin/env bash
# Installs the versions of the project and makes them available to later steps.
set -euo pipefail

# Later steps can use any shell, so on Windows they need its own kind of path.
native() {
    if command -v cygpath >/dev/null; then
        cygpath -w "$1"
    else
        echo "$1"
    fi
}

native "$JV_HOME/bin" >> "$GITHUB_PATH"
bin="$JV_HOME/bin"
if command -v cygpath >/dev/null; then
    bin="$(cygpath -u "$bin")"
fi
export PATH="$bin:$PATH"
jv --version

[[ $INPUT_SYNC == true ]] || exit 0
cd "$INPUT_DIRECTORY"
if [[ -f jv.lock ]]; then
    # What was tested has to be what is used here.
    jv sync --locked
elif [[ -f jv.toml ]]; then
    echo "::warning::There is no jv.lock, so versions can change between runs. Create it with: jv lock"
    jv venv
else
    echo "::error::There is no jv.toml in $PWD. Create it with 'jv init', or use 'sync: false'."
    exit 1
fi

# The last one ends up first in PATH.
for tool in groovy gradle maven java; do
    if [[ -d .jvenv/$tool ]]; then
        home="$(native "$PWD/.jvenv/$tool")"
        name="$(tr '[:lower:]' '[:upper:]' <<< "$tool")_HOME"
        echo "$name=$home" >> "$GITHUB_ENV"
        native "$PWD/.jvenv/$tool/bin" >> "$GITHUB_PATH"
    fi
done
