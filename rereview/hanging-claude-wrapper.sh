#!/bin/sh
sleep 120 &
echo $! > /tmp/r78/hang/child.pid
wait
