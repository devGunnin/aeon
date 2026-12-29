#!/bin/sh
set -eu

install_pair() {
    aeon_version=v0.1.10
    tau_version=v0.1.4
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) platform=linux-x86_64 ;;
        Darwin-arm64) platform=macos-arm64 ;;
        *) echo "Supported platforms: Linux x86_64 and macOS arm64" >&2; exit 1 ;;
    esac

    bin=${HOME:?HOME is required}/.local/bin
    mkdir -p "$bin"
    stage=$(mktemp -d "$bin/.aeon.XXXXXXXX")
    trap 'rm -rf "$stage"' EXIT
    trap 'exit 1' HUP INT TERM
    cd "$stage"

    for name in tau aeon; do
        if [ -d "$bin/$name" ]; then
            echo "Cannot replace directory $bin/$name" >&2
            exit 1
        fi
        case "$name" in
            aeon) version=$aeon_version ;;
            tau) version=$tau_version ;;
        esac
        asset=$name-$platform
        url=https://github.com/devGunnin/$name/releases/download/$version/$asset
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

    mv -f "tau-$platform" "$bin/tau"
    mv -f "aeon-$platform" "$bin/aeon"
    echo "Installed Aeon $aeon_version and Tau $tau_version in $bin"
    echo "Run: export PATH=\"\$HOME/.local/bin:\$PATH\""
}

install_pair
