#!/bin/bash
set -eo pipefail
cli=${0##*/}
logs=${TRIAL_LOG:-/trial/logs}
if [[ $cli == claude ]]; then
    CLAUDE_CODE_OAUTH_TOKEN=$(< /trial/.claude/bench-token)
    export CLAUDE_CODE_OAUTH_TOKEN
fi
if [[ $1 != exec && $1 != -p ]]; then
    exec "$0.bin" "$@"
fi

record_settings() {
    local model="" effort=""
    while (( $# )); do
        case "$1" in
            -m|--model) model=$2; shift ;;
            --model=*) model=${1#*=} ;;
            --effort) effort=$2; shift ;;
            --effort=*|model_reasoning_effort=*) effort=${1#*=} ;;
        esac
        shift
    done
    if [[ $cli != "${TRIAL_ENGINE%-code}" || $model != "$TRIAL_MODEL" || ${effort//\"/} != "$TRIAL_EFFORT" ]]; then
        local warning="${TAU_RUN:-native} launched $cli $model $effort"
        # Keep SIGPIPE from a broken stderr fallback inside the subshell.
        (
            printf '%s\n' "$warning" >> "$logs/mismatch.txt" || printf '%s\n' "$warning" >&2
        ) || return 0
    fi
}

record_settings "$@"
transcript=$(mktemp "$logs/$cli.XXXXXXXX.jsonl")
"$0.bin" "$@" | tee "$transcript"
