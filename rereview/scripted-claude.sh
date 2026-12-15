#!/bin/sh
d=$(dirname "$0")/..
[ "$1 $2" = "auth status" ] || exit 1
sleep "$(cat $d/delay 2>/dev/null || echo 0)"
case "$(cat $d/claude-state)" in
  out) echo '{"loggedIn":false}'; exit 1;;
  *) printf '{"loggedIn":true,"authMethod":"%s","apiProvider":"firstParty"}\n' "$(cat $d/claude-state)";;
esac
