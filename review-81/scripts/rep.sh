#!/bin/bash
# rep.sh DIR N: the wakeups file N times, beside 24 burners
cd "$1"; bin=$(ls -t target/debug/deps/wakeups-* | grep -v '\.d$' | head -1); ok=0; bad=0
for i in $(seq $2); do
 if env -u AEON_HOME -u AEON_AGENT -u TAU_BUS -u TAU_RUN -u TAU_DEPTH -u TAU_NAME $bin > /tmp/null-$$ 2>&1; then ok=$((ok+1)); else bad=$((bad+1)); grep FAILED /tmp/null-$$ | head -2; fi
done; echo "$1 ok $ok bad $bad"; unlink /tmp/null-$$
