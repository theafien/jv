#!/bin/sh
# Installs jv for the current user on Linux:
#   curl -fsSL https://github.com/theafien/jv/releases/latest/download/install.sh | sh
# Set JV_VERSION, such as 0.1.0, to install that version instead of the newest.
set -eu

main() {
    releases="${JV_RELEASES_URL:-https://github.com/theafien/jv/releases}"
    if [ -n "${JV_VERSION:-}" ]; then
        sums="$releases/download/v${JV_VERSION#v}/SHA256SUMS"
    else
        sums="$releases/latest/download/SHA256SUMS"
    fi

    case "$(uname -s)" in
        Linux) os=linux ;;
        Darwin) os=macos ;;
        *) fail "$(uname -s) is not supported; on Windows, use install.ps1" ;;
    esac
    case "$(uname -m)" in
        x86_64 | amd64) arch=x64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) fail "$(uname -m) is not supported" ;;
    esac

    dir="$(mktemp -d)"
    trap 'rm -rf "$dir"' EXIT
    download "$sums" "$dir/sums" ||
        fail "could not find the release ${JV_VERSION:-of jv}"
    line="$(grep -E "[ *]jv-[^ ]*-$os-$arch\.tar\.gz\$" "$dir/sums")" ||
        fail "there is no release for $os-$arch; build it with: cargo install --locked --git https://github.com/theafien/jv javenv"
    expected="${line%% *}"
    name="${line##*[ *]}"
    version="${name#jv-}"
    version="${version%-"$os-$arch.tar.gz"}"

    echo "Downloading jv $version"
    download "$releases/download/v$version/$name" "$dir/$name" ||
        fail "could not download $name"
    if command -v sha256sum >/dev/null; then
        actual="$(sha256sum "$dir/$name")"
    else
        actual="$(shasum -a 256 "$dir/$name")"
    fi
    [ "${actual%% *}" = "$expected" ] || fail "$name does not match its checksum"

    tar -xzf "$dir/$name" -C "$dir"
    "$dir/${name%.tar.gz}/jv" self install
}

download() {
    if command -v curl >/dev/null; then
        curl -fsSL --retry 3 -o "$2" "$1"
    else
        wget -q --tries=4 -O "$2" "$1"
    fi
}

fail() {
    echo "error: $1" >&2
    exit 1
}

# Everything is in functions, so that half a download does nothing.
main
