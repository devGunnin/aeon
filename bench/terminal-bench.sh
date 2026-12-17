#!/bin/bash
# Score this checkout on the release panel. Usage and options: bench/README.md.
set -euo pipefail
cd "$(dirname "$0")/.."

tau_revision=b2ca419277eb1ee3dcf206ce274446bbbd84a209
cache=${AEON_BENCH_CACHE:-$HOME/.cache/aeon-bench}
check=
if [[ ${1:-} == --check ]]; then
    check=1
    shift
fi

fail() {
    echo "$1" >&2
    exit 2
}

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

# The staged CLI binaries take hundreds of MB, too much for a RAM-backed /tmp.
mkdir -p "$cache/tmp"
export TMPDIR=$cache/tmp

[[ -d $cache/tau ]] || git clone --quiet https://github.com/devGunnin/tau "$cache/tau"
git -C "$cache/tau" cat-file -e "$tau_revision^{commit}" 2>/dev/null || git -C "$cache/tau" fetch --quiet
git -C "$cache/tau" checkout --quiet --detach "$tau_revision"
cargo build --release --locked
cargo build --release --locked --manifest-path "$cache/tau/Cargo.toml" --target-dir "$cache/tau/target"

dataset=$cache/terminal-bench
[[ -d $dataset ]] || uvx --from harbor==0.28.0 harbor datasets download \
    terminal-bench/terminal-bench@4.1.0 --output-dir "$cache"

run=(python3 bench/run.py --dataset "$dataset"
    --aeon target/release/aeon --aeon-revision "$(git rev-parse HEAD)"
    --tau "$cache/tau/target/release/tau" --tau-revision "$tau_revision")
"${run[@]}" --rehearse
[[ -z $check ]] || exit 0
"${run[@]}" --reference --arm Aeon --arm Claude "$@"
