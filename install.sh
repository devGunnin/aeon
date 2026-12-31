#!/bin/sh
set -eu

install_release() {
    aeon_version=v0.1.13
    tau_version=v0.1.4
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) platform=linux-x86_64 ;;
        Darwin-arm64) platform=macos-arm64 ;;
        *) echo "Supported platforms: Linux x86_64 and macOS arm64" >&2; exit 1 ;;
    esac
    if [ "$#" -eq 0 ]; then
        set -- tau aeon
    elif [ "$#" -eq 1 ] && [ "$1" = --talk ]; then
        if [ "$platform" != linux-x86_64 ]; then
            echo "Talk is available only for Linux x86_64" >&2
            exit 1
        fi
        set -- aeon-talk
    else
        echo "Usage: sh install.sh [--talk]" >&2
        exit 1
    fi

    bin=${HOME:?HOME is required}/.local/bin
    mkdir -p "$bin"
    stage=$(mktemp -d "$bin/.aeon.XXXXXXXX")
    trap 'rm -rf "$stage"' EXIT
    trap 'exit 1' HUP INT TERM
    cd "$stage"

    for name do
        if [ -d "$bin/$name" ]; then
            echo "Cannot replace directory $bin/$name" >&2
            exit 1
        fi
        case "$name" in
            aeon|aeon-talk) repo=aeon; version=$aeon_version ;;
            tau) repo=tau; version=$tau_version ;;
        esac
        asset=$name-$platform
        url=https://github.com/devGunnin/$repo/releases/download/$version/$asset
        curl -fsSL "$url" -o "$asset"
        curl -fsSL "$url.sha256" -o "$asset.sha256"
        if command -v sha256sum >/dev/null 2>&1; then
            actual=$(sha256sum "$asset")
        else
            actual=$(shasum -a 256 "$asset")
        fi
        expected=$(cat "$asset.sha256")
        if [ "$actual" != "$expected" ]; then
            echo "SHA-256 mismatch for $asset" >&2
            exit 1
        fi
        chmod 755 "$asset"
    done

    for name do
        mv -f "$name-$platform" "$bin/$name"
    done
    if [ "$1" = aeon-talk ]; then
        echo "Installed aeon-talk $aeon_version in $bin"
    else
        echo "Installed Aeon $aeon_version and Tau $tau_version in $bin"
    fi
    echo "Run: export PATH=\"\$HOME/.local/bin:\$PATH\""
}

install_release "$@"
