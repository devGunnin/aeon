#!/bin/sh
# fresh.sh NAME PORT: stop my previous daemon for NAME (pid file), start a clean isolated one, verify no TAU_*.
name=$1; port=$2; pidf=$HOME/pr83/out/$name.pid
if [ -f $pidf ]; then old=$(cat $pidf); kill -9 $old 2>/dev/null; pkill -9 -f "pr83/$name/scripts/../tests/fake/bus.py" 2>/dev/null; fi
sleep 1
$HOME/pr83/scripts/demo-up.sh $name $port
for i in $(seq 1 90); do sleep 1; curl -s -o /dev/null 127.0.0.1:$port/api/chat && break; done
pid=$(ss -ltnp 2>/dev/null | grep "127.0.0.1:$port " | sed 's/.*pid=\([0-9]*\).*/\1/')
echo $pid > $pidf
echo "$name pid=$pid TAU vars in env: $(tr '\0' '\n' < /proc/$pid/environ | grep -c '^TAU_'); cmdline: $(tr '\0' ' ' < /proc/$pid/cmdline | cut -c1-110)"
