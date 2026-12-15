#!/bin/zsh
# mutate-rs.sh LABEL FILE FROM TO -> run cargo test --test chat_images in a copy ($HOME/pr83/mutrs)
label=$1; file=$2; from=$3; to=$4
cd $HOME/pr83/mutrs || exit 1
git checkout -q -- .
python3 -I - "$file" "$from" "$to" <<'PY' || { echo "[$label] MUTATION DID NOT APPLY"; exit 2; }
import sys
f, a, b = sys.argv[1:4]
s = open(f).read()
if a not in s: sys.exit(1)
open(f, "w").write(s.replace(a, b, 1))
PY
echo "=== [$label] $file"; git diff --stat | tail -1
CARGO_TARGET_DIR=$HOME/pr83/target-mutrs cargo test --test chat_images 2>&1 | grep -E "^test |test result|panicked|assertion|left:|right:|status|error(\[|:)" | head -20
git checkout -q -- .
