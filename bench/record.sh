#!/bin/bash
set -eo pipefail
cli=${0##*/}
logs=${TRIAL_LOG:-/trial/logs}
if [[ $cli == claude ]]; then
    CLAUDE_CODE_OAUTH_TOKEN=$(< /trial/.claude/bench-token)
    export CLAUDE_CODE_OAUTH_TOKEN
    if [[ -n ${TRIAL_PROMPT_MODE:-} ]]; then
        export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1
    fi
fi
if [[ $1 != exec && $1 != -p ]]; then
    exec "$0.bin" "$@"
fi

phase=fresh
record_settings() {
    local model="" effort=""
    while (( $# )); do
        case "$1" in
            resume|--resume=*) phase=resume ;;
            -m|--model) model=$2; shift ;;
            --model=*) model=${1#*=} ;;
            --effort) effort=$2; shift ;;
            --effort=*|model_reasoning_effort=*) effort=${1#*=} ;;
        esac
        shift
    done
    if [[ $cli != "${TRIAL_ENGINE%-code}" || $model != "$TRIAL_MODEL" || ${effort//\"/} != "$TRIAL_EFFORT" ]]; then
        if [[ -n ${TRIAL_PROMPT_MODE:-} ]]; then
            echo "Unexpected prompt-pair launch: $cli $model $effort" >&2
            exit 2
        fi
        local warning="${TAU_RUN:-native} launched $cli $model $effort"
        # Keep SIGPIPE from a broken stderr fallback inside the subshell.
        (
            printf '%s\n' "$warning" >> "$logs/mismatch.txt" || printf '%s\n' "$warning" >&2
        ) || return 0
    fi
}

record_settings "$@"
transcript=$(mktemp "$logs/$cli.XXXXXXXX.jsonl")
if [[ -n ${TRIAL_PROMPT_MODE:-} ]]; then
    for arg in "$@"; do
        case "$arg" in
            --append-system-prompt=*) append=${arg#*=} ;;
            --system-prompt*|instructions=*|model_instructions_file=*|model_catalog_json=*)
                echo "Conflicting prompt override" >&2
                exit 2 ;;
        esac
    done
    if [[ $cli == claude && $phase == fresh ]]; then
        (
            export LC_ALL=C
            hash=$(printf '%s' "${append:?Missing Claude append}" | sha256sum)
            printf '%s %s\n' "${#append}" "${hash%% *}" > "$transcript.append"
        )
    fi
    case "$TRIAL_PROMPT_MODE:$cli" in
        default:claude) ;;
        noprompt:claude) set -- "$@" --system-prompt= ;;
        default:codex|noprompt:codex)
            settings=(-c 'model_catalog_json="/tools/catalog.json"')
            if [[ $TRIAL_PROMPT_MODE == noprompt ]]; then
                settings+=(-c 'instructions=""')
            fi
            if [[ $2 == resume ]]; then
                set -- exec resume "${settings[@]}" "${@:3}"
            else
                set -- exec "${settings[@]}" "${@:2}"
            fi ;;
        *) echo "Invalid prompt pair" >&2; exit 2 ;;
    esac
    printf '%s\n' "$TRIAL_PROMPT_MODE" "$phase" "${TAU_RUN:?}" > "$transcript.launch"
fi
# Native subagents can bypass Tau registration and the trial model and effort pins.
if [[ $cli == claude ]]; then
    # Denying the Skill tool alone still lets a /command change effort or fork another model.
    set -- "$@" --disallowedTools=Task,Agent,Workflow --disable-slash-commands
elif [[ $cli == codex ]]; then
    set -- -c agents.enabled=false -c features.multi_agent_v2=false "$@"
fi
if [[ $PWD =~ ^/trial/aeon/worktrees/task/([0-9]+)$ && ${TAU_RUN:-} == item-${BASH_REMATCH[1]} ]]; then
    failed_start="$logs/$TAU_RUN.start-failed"
    record_snapshot() {
        if python3 -I /tools/submission.py "$1"; then
            [[ $1 == finish ]] || rm -f "$failed_start" "$failed_start.checkout" || true
        else
            (
                if [[ $1 != finish ]]; then
                    : > "$failed_start"
                    rm -f "$failed_start.checkout"
                    ln .git "$failed_start.checkout"
                fi
                echo "$TAU_RUN $1 snapshot failed" >> "$logs/snapshot-warnings.txt" || echo "Worker snapshot failed" >&2
            ) || true
        fi
    }
    record_snapshot "$phase"
    trap 'record_snapshot finish' EXIT
fi
"$0.bin" "$@" | tee "$transcript"
