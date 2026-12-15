#!/bin/bash
# usage: run.sh BIN SIGNAL|stop
BIN=$1; MODE=$2; H=/tmp/r78/hang
rm -rf $H/home $H/child.pid; mkdir $H/home
env -i HOME=$HOME PATH=$H/bin:/usr/bin:/bin $BIN --home $H/home serve --port 18601 --tau $H/bin/tau > $H/serve.log 2>&1 &
D=$!
for i in $(seq 50); do curl -s localhost:18601/api/settings >/dev/null && break; sleep 0.2; done
curl -s localhost:18601/api/engines; echo
for i in $(seq 50); do [ -s $H/child.pid ] && break; sleep 0.1; done
C=$(cat $H/child.pid); echo "probe child pid $C alive: $(ps -o pid,pgid,stat,cmd -p $C | tail -1)"
if [ "$MODE" = timeout ]; then
  sleep 6; curl -s localhost:18601/api/engines | head -c 300; echo
  echo "after timeout (daemon still up): $(ps -o pid,stat,cmd -p $C | tail -1)"
else
  kill -$MODE $D; sleep 1.5
  echo "after SIG$MODE to daemon: $(ps -o pid,stat,cmd -p $C | tail -1)  daemon: $(ps -o pid -p $D | tail -1)"
fi
kill -9 $D 2>/dev/null; kill -9 $C 2>/dev/null; true
