#!/bin/bash
set -eo pipefail
cli=${0##*/}
if [[ $cli == claude ]]; then
    CLAUDE_CODE_OAUTH_TOKEN=$(< /trial/.claude/bench-token)
    export CLAUDE_CODE_OAUTH_TOKEN
fi
if [[ $1 != exec && $1 != -p ]]; then
    exec "/tools/$cli.bin" "$@"
fi

verify_settings() {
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
        printf 'Rejected %s: %s %s %s\n' "${TAU_RUN:-native}" "$cli" "$model" "$effort" >> /trial/logs/mismatch.txt
        exit 2
    fi
}

verify_settings "$@"
transcript=$(mktemp "/trial/logs/$cli.XXXXXXXX.jsonl")
"/tools/$cli.bin" "$@" | tee "$transcript"
