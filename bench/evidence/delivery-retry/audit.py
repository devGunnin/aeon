"""Count push/PR wording, push attempts, worker messages and retries in bench trial records."""

import json, re, sys, glob, os
for d in sys.argv[1:]:
    name = os.path.basename(d.rstrip('/'))
    items = json.load(open(f'{d}/items.json'))
    briefs = [it['brief'] for it in items]
    push_brief = sum(bool(re.search(r'\bpush|\bPR\b|pull request', b, re.I)) for b in briefs)
    sends, retries, pushes, gh = [], 0, 0, 0
    for l in open(f'{d}/bus.jsonl'):
        e = json.loads(l)
        if e['type'] == 'send' and e['message']['to'] == 'orchestrator':
            sends.append(e['message']['text'][:160])
    for f in glob.glob(f'{d}/claude.*.jsonl'):
        for l in open(f):
            e = json.loads(l); c = (e.get('message') or {}).get('content')
            if not isinstance(c, list): continue
            for b in c:
                if b.get('type') == 'tool_use':
                    cmd = json.dumps(b['input'])
                    retries += bool(re.search(r'aeon retry \d+ [^"]*--message', cmd))
                    pushes += 'git push' in cmd
                    gh += bool(re.search(r'\bgh pr\b', cmd))
    remote_msgs = [s for s in sends if re.search(r'push|remote|\bPR\b|pull request', s, re.I)]
    print(f"{name}: items={len(items)} attempts={[it['attempt'] for it in items]} heads={[ (it['commit_sha'] or '')[:8] for it in items]}")
    print(f"  briefs mentioning push/PR: {push_brief}/{len(briefs)}; git push calls: {pushes}; gh pr calls: {gh}; aeon retry --message calls: {retries}")
    print(f"  worker->orchestrator messages: {len(sends)}; about push/remote/PR: {len(remote_msgs)}")
    for s in sends: print('    >', s)
