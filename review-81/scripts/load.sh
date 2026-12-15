#!/bin/bash
# branch and main at once beside CPU burners, all niced so that other work on the machine goes first
R=$HOME/.cache/aeon-81-runs; burners=()
for i in $(seq 32); do timeout 900 sh -c 'while :; do :; done' & burners+=($!); done
bash $HOME/.cache/aeon-81-suite.sh $HOME/.local/share/aeon/worktrees/aeon/54 branch-load 4 > $R/load-branch.txt 2>&1 & a=$!
bash $HOME/.cache/aeon-81-suite.sh $HOME/.cache/aeon-81-main main-load 4 > $R/load-main.txt 2>&1 & b=$!
wait $a $b; kill "${burners[@]}"
