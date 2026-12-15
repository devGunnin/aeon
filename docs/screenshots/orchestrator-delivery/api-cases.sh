#!/bin/sh
# usage: cases.sh PORT   -- PUT each value, print status and what is stored afterwards
port=$1
put() { # key json-string
  body=$(printf '{"%s":%s}' "$1" "$2")
  out=$(curl -s -o /tmp/ev/resp -w '%{http_code}' -X PUT -H 'Content-Type: application/json' -d "$body" localhost:$port/api/settings)
  shown=$(printf '%s' "$2" | head -c 40)
  msg=$(python3 -c 'import json;d=json.load(open("/tmp/ev/resp"));print(d.get("error","") if isinstance(d,dict) else "")' 2>/dev/null)
  stored=$(curl -s localhost:$port/api/settings | python3 -c 'import json,sys;d=json.load(sys.stdin)["settings"];print({s["key"]:s["value"] for s in d}["'$1'"][:30].__repr__())')
  printf '%-18s %-44s -> %s stored=%s %s\n' "$1" "$shown" "$out" "$stored" "$msg"
}
put orchestrator_effort '"very high"'
put orchestrator_effort '"a\"b"'
put orchestrator_model '"-x"'
put orchestrator_model '" opus\n"'
put orchestrator_model "\"$(python3 -c 'print("m"*100000)')\""
put orchestrator_model '"claude-fable-5-2"'
put orchestrator_effort '"high"'
