#!/bin/sh
# usage: demo-up.sh NAME PORT  (NAME = r1|head); isolated daemon with scripted agents
name=$1; port=$2
rm -rf $HOME/pr83/demo-$name
cd $HOME/pr83/$name
env -u TAU_BUS -u TAU_DEPTH -u TAU_RUN -u TAU_NAME -u TAU_TOKEN AEON_BIN=$HOME/pr83/target-$name/debug/aeon AEON_DEMO_DIR=$HOME/pr83/demo-$name \
  nohup scripts/demo.sh $port > $HOME/pr83/demo-$name.log 2>&1 &
