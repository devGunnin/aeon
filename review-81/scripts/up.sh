#!/bin/zsh
# up.sh LABEL PORT: a scripted demo (demo-tau, no model) from build LABEL
unset AEON_HOME AEON_AGENT TAU_BUS TAU_RUN TAU_DEPTH TAU_NAME
S=$HOME/.cache/aeon-81-shots; rm -rf $S/demo-$1
AEON_BIN=$HOME/.cache/aeon-81-bin/$1/aeon AEON_DEMO_DIR=$S/demo-$1 setsid sh $HOME/.local/share/aeon/worktrees/aeon/54/scripts/demo.sh $2 > $S/$1.log 2>&1 &!
