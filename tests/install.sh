#!/bin/sh
# Install the release job's binary in an empty home without contacting GitHub.
set -eu
bin=$1
platform=$2
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
tau_version=$(sed -n 's/^ *tau_version=//p' install.sh)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/home" PATH="$tmp:$PATH"
export releases="$tmp/releases"

cat > "$tmp/curl" <<'CURL'
#!/bin/sh
set -eu
cp "$releases/${2#https://github.com/devGunnin/}" "$4"
CURL
chmod +x "$tmp/curl"

asset=$bin-$platform
dir=$releases/aeon/releases/download/v$version
mkdir -p "$dir"
cp "dist/$asset" "dist/$asset.sha256" "$dir/"
installed=$HOME/.local/bin
if [ "$bin" = aeon ]; then
    # Only the Aeon and Tau downloads exist here.
    tau=$releases/tau/releases/download/$tau_version
    mkdir -p "$tau"
    (cd "$tau" && echo fixture > "tau-$platform" && shasum -a 256 "tau-$platform" > "tau-$platform.sha256")
    set --
else
    # Only Talk exists here. It must install independently.
    set -- --talk
fi

sh install.sh "$@"
test "$("$installed/$bin" --version)" = "$bin $version"
if [ "$bin" = aeon ]; then
    test -x "$installed/tau"
    test ! -e "$installed/aeon-talk"
    if [ "$platform" = macos-arm64 ]; then
        if sh install.sh --talk 2>"$tmp/error"; then exit 1; fi
        grep -q 'only for Linux' "$tmp/error"
    fi
else
    test ! -e "$installed/aeon"
    test ! -e "$installed/tau"
    test ! -e "$HOME/.local/share/aeon-talk"
fi

# A damaged download must leave every installed binary alone.
echo corrupt > "$dir/$asset"
if [ "$bin" = aeon ]; then echo previous > "$installed/tau"; fi
if sh install.sh "$@" 2>"$tmp/error"; then exit 1; fi
grep -q 'SHA-256 mismatch' "$tmp/error"
cmp "$installed/$bin" "dist/$asset"
if [ "$bin" = aeon ]; then grep -q previous "$installed/tau"; fi
