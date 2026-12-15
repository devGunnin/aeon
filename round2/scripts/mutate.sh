#!/bin/zsh
# mutate.sh LABEL FILE 'python-regex-from' 'to'   (in $HOME/pr83/mut): apply one edit, run browser tests, report failures, restore.
cd $HOME/pr83/mut || exit 1
label=$1; file=$2; from=$3; to=$4
git checkout -q -- . 
python3 -I - "$file" "$from" "$to" <<'PY' || { echo "[$label] MUTATION DID NOT APPLY"; exit 2; }
import sys
f, a, b = sys.argv[1:4]
s = open(f).read()
if a not in s: sys.exit(1)
open(f, "w").write(s.replace(a, b, 1))
PY
echo "=== [$label] $file"; git diff --stat | tail -1
node --test tests/web-ui.test.mjs 2>&1 | grep -E "^# FAIL" | sed 's/^\(.\{0,260\}\).*/\1/' | sort | uniq -c | sort -rn | head -8
git checkout -q -- .
