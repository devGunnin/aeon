#!/bin/bash
# Score this checkout on the release panel. Usage and options: bench/README.md.
set -euo pipefail
cd "$(dirname "$0")/.."

cache=${AEON_BENCH_CACHE:-$HOME/.cache/aeon-bench}
check=
shipped=v0.1.0

fail() {
    echo "$1" >&2
    exit 2
}

while [[ ${1:-} == --check || ${1:-} == --shipped ]]; do
    if [[ $1 == --check ]]; then
        check=1
    else
        shipped=${2:?--shipped needs a tag or commit}
        shift
    fi
    shift
done

[[ $(uname -sm) == "Linux x86_64" ]] || fail "The pinned task images need a Linux x86_64 host"
[[ -n ${CLAUDE_CODE_OAUTH_TOKEN:-} || -s $HOME/.claude/bench-token ]] ||
    fail "Run 'claude setup-token' and export the result as CLAUDE_CODE_OAUTH_TOKEN"
for tool in cargo claude docker git openssl patchelf python3 uvx; do
    command -v "$tool" >/dev/null || fail "Missing $tool"
done
python3 -c 'import sys; sys.exit(sys.version_info < (3, 11))' || fail "Python 3.11+ is required"
docker info >/dev/null || fail "Docker is not available to this user"
for key in user.name user.email; do
    git config "$key" >/dev/null || fail "Set Git's $key"
done
[[ -z $(git status --porcelain) ]] || fail "Commit or remove local changes so the result names one commit"
shipped_revision=$(git rev-parse --verify --quiet "$shipped^{commit}") ||
    fail "Unknown release $shipped. Run git fetch --tags"
# Both Aeon builds run with the Tau that this checkout's installer ships.
tau_version=$(sed -n 's/^ *tau_version=//p' install.sh)
[[ -n $tau_version ]] || fail "No tau_version in install.sh"

# The staged CLI binaries take hundreds of MB, too much for a RAM-backed /tmp.
mkdir -p "$cache/tmp"
export TMPDIR=$cache/tmp

[[ -d $cache/tau ]] || git clone --quiet https://github.com/devGunnin/tau "$cache/tau"
git -C "$cache/tau" fetch --quiet --tags
git -C "$cache/tau" checkout --quiet --detach "$tau_version"
tau_revision=$(git -C "$cache/tau" rev-parse HEAD)
release=$cache/aeon-$shipped_revision
if [[ ! -d $release ]]; then
    mkdir -p "$release.tmp"
    git archive "$shipped_revision" | tar -x -C "$release.tmp"
    mv "$release.tmp" "$release"
fi
cargo build --release --locked
cargo build --release --locked --manifest-path "$release/Cargo.toml" --target-dir "$release/target"
cargo build --release --locked --manifest-path "$cache/tau/Cargo.toml" --target-dir "$cache/tau/target"

dataset=$cache/terminal-bench
[[ -d $dataset ]] || uvx --from harbor==0.28.0 harbor datasets download \
    terminal-bench/terminal-bench@4.1.0 --output-dir "$cache"

run=(python3 bench/run.py --dataset "$dataset"
    --aeon target/release/aeon --aeon-revision "$(git rev-parse HEAD)"
    --shipped "$release/target/release/aeon" --shipped-revision "$shipped_revision"
    --tau "$cache/tau/target/release/tau" --tau-revision "$tau_revision")
echo "Aeon $(git rev-parse --short HEAD) against $shipped, both with Tau $tau_version"
"${run[@]}" --rehearse
[[ -z $check ]] || exit 0
"${run[@]}" --reference --arm Aeon --arm Claude "$@"
