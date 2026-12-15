#!/bin/bash
# usage: suite.sh DIR LABEL RUNS
cd "$1" || exit 1
for i in $(seq "$3"); do
  log=$HOME/.cache/aeon-81-runs/$2-$i.log; mkdir -p "${log%/*}"
  echo "load $(cut -d' ' -f1 /proc/loadavg)" > "$log"; s=$(date +%s)
  env -u AEON_HOME -u AEON_AGENT -u TAU_BUS -u TAU_RUN -u TAU_DEPTH -u TAU_NAME CARGO_TARGET_DIR="$1/target" cargo test --no-fail-fast >> "$log" 2>&1
  echo "secs $(( $(date +%s)-s )) load-end $(cut -d' ' -f1 /proc/loadavg)" >> "$log"
  awk -v n="$2-$i" '/^test result/{p+=$4;f+=$6;g+=$8}/^load|^secs/{l=l" "$0}END{print n,"passed",p,"failed",f,"ignored",g,l}' "$log"
  grep -E '^test .*FAILED' "$log" | sort -u
done
