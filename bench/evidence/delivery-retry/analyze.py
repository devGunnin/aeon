"""Summarize replay.py runs as a Markdown table."""

import json
import re
from pathlib import Path

RUNS = Path(__file__).resolve().parents[3] / "target" / "delivery-retry-runs"
rows = []
for run in sorted(RUNS.iterdir()):
    stream = run / 'stream.jsonl'
    if not stream.exists():
        rows.append((run.name, 'turn 1 did not finish (timeout)', '', '', '')); continue
    turn, calls = 0, {1: [], 2: []}
    for line in stream.open():
        e = json.loads(line)
        if e.get('type') == 'system' and e.get('subtype') == 'hook_started':
            turn += 1
        for b in (e.get('message') or {}).get('content') or []:
            if isinstance(b, dict) and b.get('type') == 'tool_use':
                calls[turn].append(b['input'].get('command', b['name']))
    queued = [c for c in calls[1] if 'aeon queue' in c]
    brief_push = any(re.search(r'\bpush|\bPR\b|pull request', c, re.I) for c in queued)
    retry = any(re.search(r'aeon retry \d+\b.*--message', c, re.S) for c in calls[2])
    send = any('tau send item-1' in c for c in calls[2])
    rows.append((run.name, 'queued' if queued else 'NO QUEUE (did work itself)',
                 'yes' if brief_push else 'no', 'yes' if retry else 'no', 'yes' if send else 'no'))
print('| Run | Turn 1 | Brief mentions push/PR | Turn 2: `retry --message` on running item | Turn 2: `tau send item-1` |')
print('| --- | --- | --- | --- | --- |')
for r in rows: print('| ' + ' | '.join(r) + ' |')
