#!/bin/zsh
# unwritten.sh LABEL PORT: keeps what the API says of a merge card in its first moment
unset AEON_HOME AEON_AGENT TAU_BUS TAU_RUN TAU_DEPTH TAU_NAME
S=$HOME/.cache/aeon-81-shots; D=$S/demo-$1; A=$HOME/.cache/aeon-81-bin/$1/aeon; mkdir -p $S/first-$1; rm -f $S/first-$1/*
printf 'RUN mkdir -p web && echo ".list {gap: 8px}" > web/list.css && git add -A && git commit -qm "Give lists room"\nSAY Lists have room now.\n' > $D/plays/room
printf 'TOOL 30 Bash: aeon show 10\n' > $D/plays/card-lists
$A --home $D/home queue --engine claude-code --model sonnet --effort high --repo web --title "Give lists room" --brief "$(printf 'Room.\n\nPLAY: room')"
sleep 10
(for i in {1..150}; do curl -s http://127.0.0.1:$2/api/cards > $S/first-$1/$(printf %03d $i).json; done) &
$A --home $D/home ask --merge --item 10 "Merge more room in lists?"
wait
cd $S/first-$1; for f in *.json; do jq -c '.cards[]|select(.question|test("lists"))|[.revision,.lands.into,.withheld,[.options[].label],.work]' $f; done | uniq -c
