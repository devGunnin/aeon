# Release benchmark

**Baselines.** [BASELINES.md](BASELINES.md) pins the results later Aeon and Tau
releases must not fall below, by exact commit, with the rule for telling a real
drop from noise. It is the single record. Update it after each release bench.

Run this manually before releasing **either** Aeon or Tau. There is no CI
trigger. The runner also refuses GitHub pull request, merge queue and push
events. The default panel runs 12 tasks twice in each of four arms, with ten
trials in parallel. The 96 trials have a planning estimate of $2.05 and a
runaway guard of $0.50 per trial ($48 summed across the panel). There is no
agent deadline or guaranteed wall time. Use a dedicated Linux host.

[Matched Sol comparison #214](evidence/sol-214/README.md) found 279/288
checks and 19/24 passes on #211 versus 275/288 and 17/24 on fresh #188.
Solver still favored #188. The overall deficit did not repeat.

[Merged Aeon Sol #211](evidence/sol-211/README.md) scored 276/288 checks
and 15/24 passes. Solver missed twice again. Tokens fell 9.6% vs #201.

[Sol repeat #201](evidence/v0.1.2-sol-repeat/README.md) scored 277/288
checks and 17/24 passes. Only solver accuracy fell in both runs vs #188.

[v0.1.2 validation](evidence/v0.1.2/README.md) recorded 276/288 checks
and 16/24 passes on Sol, down three checks and three passes from #188.
Haiku scored 125/174 and 2/16 before the operator pause and one verifier
timeout left eight slots unscored.

[v0.1.1 Aeon Sol results](evidence/v0.1.1-sol/README.md) flag a drop from
282 to 279 of 288 checks against #180. Full passes rose from 18 to 19 of 24.
Music harmony lost five checks and the solver recovered two.

[Aeon Sol rerun after PRs #68 and #72](evidence/v0.1.0-sol-rerun/README.md)
scored 282/288 checks and 18/24 passes. It matched #161 native Codex on
checks and trailed both comparison arms by one full pass.

[v0.1.0 reference summary](evidence/v0.1.0-sol/README.md) compares the
Haiku and GPT-6.2 Sol runs and links their trial records.

[v0.1.0 try 2](evidence/v0.1.0-try-2/README.md) met the operator's bar
on the 23 slots scored in item #89. Aeon `3a922aa` and Tau `9927a58`
completed all 48 new release trials. The orchestrator skipped the Haiku
exploratory trials to save Claude credits. Two unscored Claude records
from item #89 still prevent the four-arm statistical comparison.

The [v0.1.0 try 1 results](evidence/v0.1.0/README.md) combine a fresh Aeon arm
on `98d54eb` and Tau `8548c16` with the three comparison arms from item #89.
The report includes both panels, the item audit and the comparison with
[PR #28](https://github.com/devGunnin/aeon/pull/28). The combined records
contain unscored trials and cannot clear the release gate.

The [stored PR #28 run](release.json) recorded all 96 trials on Aeon
`7f87c70` and Tau `36f4a27`. **Preflight rejects this reference.**
Two errors and three verifier failures left five trials unscored. Start a
new full series with `--reference` before using the release gate.
[Results and screenshots](evidence/release/README.md) cover the release
panel and all 24 exploratory trials. The [pre-fix measurements](evidence/pre-fix/README.md)
keep the original 120 trials as history only. Both files use the current arm
names and preserve recorded trial IDs, binary metadata and measurements.
See [earlier review evidence](evidence/README.md)
for the regression controls.

## Submission and delivery

**`working-copy-v5` excludes Python bytecode.** It keeps the v4 selection
rules but leaves Python bytecode (`__pycache__`, `*.pyc` and `*.pyo`) out of
worker comparisons and out of every arm's submission. A cache file no longer
makes a stacked worker look like a competing one. The default pinned gate
remains usable. An explicit `--baseline PATH` rejects a v4 reference because
its submission protocol differs. Older Aeon grades remain historical unless
regraded. Where saved binary diffs are complete, offline regrading is possible.
Replay affected selections and verifier checks before certifying a migrated
reference. Otherwise, a fresh reference series is needed for an explicit
stored-run comparison.
The common prompt, tool pins, native and Tau working directories, declared
artifacts, spend policy and verifier are unchanged. Historical direct controls
can support descriptive comparisons only where task, prompt, tools, model,
effort, limits, repetitions and verifier checks match. Disclose reuse and
host differences. All arms now have the artifact paths in `/trial/roots.json`
for snapshotting. Recheck comparisons if a participant used that metadata.
Aeon's changed parent context and snapshot overhead can
affect behavior and time even when the submitted bytes match.

All arms submit declared regular files, except Python bytecode, once to one verifier. The Aeon trial
alone links the parent's working directory to the disposable `/app`. Workers
keep ordinary concurrent worktrees. Absolute paths in a worker still access
`/app`, including reads by existing scripts. A worker can therefore see stale
data or write there. The collector sees final files, without inferring who
wrote them.

* Save the actual declared input bytes from `/app` before launch. Fingerprint
  each worker's files and executable bits on its first launch. A fresh retry
  in a recreated checkout records its own bytes even at the same commit.
  Resumes and new sessions in a retained checkout keep the original baseline.
* Each launch discards the previous exit snapshot and pins the worktree's
  `.git` file with a hard link under `/trial`. This identifies the checkout
  even if a retry reuses its path and commit and is cancelled before launch.
  Explicit resumes associate the new checkout with the original baseline.
  If the pointer is gone, match the attempt number read from Aeon's database
  at launch. If recording fails, the wrapper still runs the CLI and pins
  the affected checkout in the logs. Its edits cannot become the starting
  bytes on a later retry. Uncertainty follows a resume even after cleanup.
  Only a fresh launch on a verified replacement can establish a new baseline.
  A failed start, missing evidence or conflicting records appear in
  `submission.unavailable` and send the root to grading. Otherwise, an older
  attempt record with a replaced or removed checkout identifies a retry
  that never launched. Its reason appears in `submission.unlaunched` and its
  diff remains available without affecting selection. The warning history
  stays in `snapshot-warnings.txt`.
* Snapshot worker outputs on CLI exit before cleanup. At settlement use a
  retained checkout if present, otherwise the snapshot, then the recorded
  tip if cleanup left only a commit. Ignored, new, staged, dirty and deleted
  files are eligible.
* A worker whose declared files are unchanged cannot take over. Follow actual
  start and tip IDs through such workers, even when they committed other files.
  A later writer supersedes only the complete output it inherited. It also
  carries another writer's complete output once a first-parent commit on its
  own branch, after its start, holds exactly those declared files, as a
  cherry-pick or merge leaves them. A merged side branch alone carries nothing.
  A copy edited before its first commit stays an independent draft. Every
  superseded draft must lead to the selected result. Drafts that only carry
  each other in a cycle stay competing.
  Remaining writers with byte-identical declared files are one result, listed
  in `identical_workers`. A superseded writer and an independent writer with
  the same bytes retain their own carrier links. Reviews reset into a cycle
  end the walk. With no writer, competing workers, uninherited drafts or
  missing start evidence, submit the root. Flag ambiguous handoffs. No merging
  or trying extra grades. [Cherry-pick replay](evidence/cherry-pick/README.md)
* With one remaining writer, compare its final snapshot with the first checkout
  in its verified stack. Inherited edits and net deletions count. Restored
  files have no net change. If just one side has a net change to an explicitly
  declared file, prefer that side. Otherwise submit the whole worker snapshot.
  If a changed root disagrees and neither side has stronger evidence,
  `ambiguous_source` identifies the worker. This includes disjoint edits
  inside broad directories.
  A worker's scratch file can displace a real absolute-path answer. Review
  flagged trials before drawing conclusions. Renaming scratch files has no
  role in breaking ties.
* Inspect `submission` and `final.diff`. Displaced changes are in `source.diff`
  or `worker-ID.diff`. Snapshot diffs compare captured bytes directly. For
  skipped or uncertain workers, preserve the recorded commit's changes from
  its start in `worker-ID.diff` if no snapshot survives, or separately in
  `worker-ID-commit.diff` if both exist. These diagnostics are best effort.
  Git cannot recover uncommitted files lost at cleanup.

The text summary reports verifier checks and full passes independently of
Aeon delegation and branch delivery. Delivery counts each completed agent
attempt once, including subsequent verifier failures. Unstarted and interrupted
attempts stay out. Scored and exploratory delivery are separate. A registered
item worker indicates delegation. Its recorded SHA must be on the item branch
and change requested output or implementation, even if incomplete or incorrect.
An exact declared file change must survive at the current branch head.
A full revert counts as no delivery. Later changes to the same files or
directory-only evidence need review against the prompt, `items.json` and
`branch-ID.diff`. The diff uses the current head and records both SHAs if
the branch advanced. Tests, notes and scratch alone do not count. Unknowns
remain in the denominator, so the unreviewed rate is a lower bound. To
resolve unknowns, keep a separate JSON
object mapping trial IDs to `"yes"` or `"no"` and run
`python3 bench/delivery.py review results.json decisions.json`. This prints
reviewed counts without changing results or invoking a verifier.

### Ordinary Aeon delivery smoke

Run separately on a merged build with ordinary Aeon settings. Prepare fresh
disposable cases, each with one request and its own `home/` as `AEON_HOME`.
Register `repo/` as `task` with local delivery. Use the normal parent directory,
`aeon serve` and `aeon chat`. Declare the intent in `intent` before the run.

* For `deliver`, request a small edit or new file with exact expected contents.
  For example, ask to add a line containing `green` to an empty `palette.txt`.
  Save the expected final file under `expected/` and copy unrelated user edits
  such as an uncommitted `notes.txt` under `preserve/`, using repo-relative paths.
* Also exercise `draft` with an explicit no-commit request and `report` with a
  read-only question. Keep those cases for inspection outside the denominator.

Before launching the daemon, stage the intended user edits, leave any
additional unstaged changes in place and run
`python3 bench/delivery.py prepare CASE...`. This records the complete staged
diff against HEAD in each case's `staged` file, including modes and deletions.
It does not alter the repository or overwrite earlier evidence.

After each chat and queue settle, stop that daemon. Run
`python3 bench/delivery.py smoke CASE...` with all case directories. It reads
the local database, journal and Git history. Check each case's delegation
and recorded commits. Success requires the expected changes together at
a recorded worker branch tip, identical saved working bytes and unchanged
staged edits. Missing staged evidence leaves otherwise successful delivery
unknown. Inspect draft content separately. This smoke has no effect on
Terminal-Bench.

## Run

Use Python 3.11+, Docker Engine, Git, patchelf, Rust, uv and the native Linux
Claude Code and Codex executables. Configure Git's user name and email on the
host. The trial Git repos use that same identity. Use dedicated subscription
logins for the two CLIs. Confirm `codex login status` uses `~/.codex/auth.json`.

For Claude, run [`claude setup-token`](https://code.claude.com/docs/en/authentication)
and save only the one-year token in `~/.claude/bench-token` (mode 600).
Renew it before expiry. All Claude-backed arms use this token so concurrent
trials never refresh copies of the interactive login. A Claude authentication
failure stops the trial and counts as infrastructure failure.

From the Aeon checkout, with the desired Tau checkout alongside it, run

```sh
cargo build --release --locked
cargo build --release --locked --manifest-path ../tau/Cargo.toml

# Download once, outside the checkout.
uvx --from harbor==0.28.0 harbor datasets download terminal-bench/terminal-bench@4.1.0 \
  --output-dir "$HOME/.cache/aeon-bench"
dataset="$HOME/.cache/aeon-bench/terminal-bench"
python3 bench/run.py --dataset "$dataset" --plan

# For the first run of a new series only. Omit --reference for a release gate.
python3 bench/run.py --dataset "$dataset" --reference \
  --aeon target/release/aeon --aeon-revision "$(git rev-parse HEAD)" \
  --tau ../tau/target/release/tau --tau-revision "$(git -C ../tau rev-parse HEAD)"
```

Later runs compare with [BASELINES.md](BASELINES.md) by default. A new reference
becomes a baseline only by updating that file and `baselines.json`; or supply
`--baseline PATH` to gate against a stored run. Arms or tasks
with no pinned baseline, or a changed task manifest, do not stop the run. The
report lists them as warnings and leaves them out of the noise comparison, and
only a significant drop exits nonzero. `--plan` prints the same warnings without
running agents.

The executable paths select the builds. Revisions are optional labels, so supply
them only for clean builds of those commits. The report also records versions
and SHA-256 hashes of the original binaries. To measure a Tau release
candidate, pass its binary to `--tau`. Both the private Aeon server and the
direct Tau arm use it. The default is the Tau on PATH.

The default engine for both wrappers is Claude Code. Use `--engine codex` for
the second comparison. Claude arms use `claude-haiku-5-5`, Codex arms use
`gpt-6.2-sol`, and effort defaults to low. The release baselines are Haiku 5.5
at low effort and Sol at **medium**, so a Sol release bench is
`--engine codex --effort medium`. Only comparisons **within an engine** isolate
orchestration overhead. The other native arm is a cross-model reference.
Change the models with `--claude-model` and `--codex-model`. Supply `--claude-rates` or `--codex-rates`
with input, output, cache-read and cache-write USD per million tokens for each
custom model.

For a quick run on the Codex engine or a different machine, explicitly start
a separate series. The stored baseline stays intact.

```sh
python3 bench/run.py --dataset "$dataset" --reference --engine codex \
  --task session-window-debug --reps 1 --jobs 4
python3 -m unittest discover -s bench
```

## Opt-in Aeon or Tau prompt pair

Run only after the planned changes have merged. Use the same clean builds,
dataset and dedicated benchmark host as above, plus OpenSSL and Bubblewrap
with network namespaces. Each invocation compares two fresh trials per task
and repetition on one engine. Order alternates. Select one wrapper per panel.

* `--prompt-pair` (or `--prompt-pair aeon`) uses the normal Aeon adapter,
  directives and Tau pins. The report shows **Aeon Default** and **Aeon Bare**
  (`Aeon` and `Aeon-noprompt` in JSON).
* `--prompt-pair tau` uses direct Tau, its normal delegation rule, bus and
  working-copy delivery. The report shows **Tau Default** and **Tau Bare**
  (`Tau` and `Tau-noprompt` in JSON). The launch audit requires one fresh
  parentless depth-zero job with Tau's own ID in place of Aeon's orchestrator.

Both modes keep the same permissions, tools, subscription checks, private
homes, network containment, spend guard and verifier. Always run a fresh
Default control. Release trials lack the pair's staged Codex catalog or
Claude traffic setting and the per-launch prompt audit. This experiment
cannot take a release baseline or serve as a release reference.

The two modes differ only in the vendor base override. All Aeon and Tau text
stays in its original role and order, including extras on resumes. Start
with fresh homes and repositories without Vision. The treatment measures
**bundled effects**.

* Claude Code 2.1.346 accepted `--system-prompt=`. The default base included
  denial and confirmation guidance. The separate Git status reminder in the
  user message also disappeared. Identity and billing text remained.
* Codex CLI 0.178.0 accepted `-c 'instructions=""'` and removed one developer
  message including guidance on authorization, external messages and irreversible
  actions. Separate permissions text remained. This use is undocumented and
  version-specific. The documented file setting rejected a zero-byte file.
  There is no fallback to filler, partial removal or reconstructed guidance.

The staged wrapper applies the same settings to both modes, including
resumes and helpers. Release arms and native controls are unchanged.

* Claude sets `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` in the fresh
  home. With the pinned CLI this kept the WebSearch note out of Bare
  even under the synthetic feature settings. No Claude cache is imported.
  With the stock endpoint the Default base splits across two text blocks.
  Removing the base moves the cache boundary from the first fragment to
  the identity and removes its global scope. The probe checks this change.
* Both Claude modes retain normal ToolSearch discovery. The initial
  Haiku request has 9 schema entries (18,732 bytes of sorted JSON).
  Discovering WebSearch expands it to 10 (19,659 bytes). The byte counts
  describe the audit serialization. Actual cost depends on token usage
  and caching.
* Codex requires exactly one matching entry with instructions in
  `~/.codex/models_cache.json`. The runner stages only that model, without
  access programs or cache metadata, in the temporary read-only tools bundle.
  Both modes use `model_catalog_json`. The probe requires Default to match
  the selected instruction template byte for byte. Missing entries or
  templates that need further rendering stop the series.

Before starting the trial clock or provider proxy, the runner probes fresh
and resumed requests in a network namespace. Each mode gets a new home,
Git repo, dummy subscription credentials and synthetic guidance. The probe
uses Tau's launch options. A loopback TLS stub handles the stock Claude
Messages and ChatGPT Responses WebSocket endpoints. Its temporary
certificate stays inside the namespace.

The stub returns empty restrictions for Claude's `policy_limits` lookup.
A 404 makes Claude 2.1.346 omit WebFetch. The stub rejects model requests
except for one synthetic ToolSearch call per Claude mode.
On the first resume it asks the CLI for every available tool
missing from the initial request. The CLI returns references and sends
the expanded list. A second resume must retain that list. Both modes must
agree on the full ordered catalog, including the initial placeholder.
The runner saves schema and deferred-name hashes in `prompt_probe.tool_catalog`.
Measured trials never supply the references for this catalog.

The probe compares requests and tools across modes, excluding volatile IDs,
times, cache keys and Claude's billing header. It verifies the same base and
tools on resume and runs the stopped-session audit on the fixture journals.
Review the fingerprints in `prompt_probe` in `plan.json` and `results.json`.
On failure check `prompt-probe.log`, namespace support, pinned hashes and
request format before spending. Run
`TEST_PROMPT_PROBE=1 python3 -m unittest discover -s bench` to exercise both
default model pins at low effort and the offline rejection controls.

For a Tau smoke on each engine, use Bash from the clean merged checkout.
Keep both builds and settings fixed through the full runs. The Sol rates
below reproduce the comparison's shared spend guard. They are estimates
for stopping trials, not provider prices.

```bash
pair=(python3 bench/run.py --prompt-pair tau --dataset "$dataset"
      --aeon target/release/aeon --aeon-revision "$(git rev-parse HEAD)"
      --tau ../tau/target/release/tau --tau-revision "$(git -C ../tau rev-parse HEAD)")
haiku=(--engine claude-code --claude-model claude-haiku-5-5 --effort low)
sol=(--engine codex --codex-model gpt-6.2-sol --effort medium --codex-rates 0.1 0.5 0.01 0.2)
smoke=(--task session-window-debug --reps 1 --jobs 2)
"${pair[@]}" "${haiku[@]}" "${smoke[@]}"
"${pair[@]}" "${sol[@]}" "${smoke[@]}"
```

Review both arms for subscription, delivery, verifier and usage errors.
Check `settings_warning`, `agent_runs`, `prompt_audit` and `session_evidence`.
Before grading, the runner matches every registration, including children
and resumes, to its launch record and transcript. Either missing file
invalidates the trial. Compare the two counts in `launch_evidence`.

For direct Tau, the first registration must be the sole fresh root.
Compare its `agent_runs` fingerprints with `expected_tau_root` for the
controller's `prompt.txt` and the delegation rule in `extra_system`.
Every helper must name an earlier parent and have depth one greater.
These checks establish what Tau registered. They cannot prove provider receipt.

After the agent clock stops, the runner reads the stopped container's
session journals via a temporary archive. Only counts, fingerprints and diagnostic labels from this audit
persist. Ordinary trial logs still contain sensitive material.

* **Codex** requires one rollout per thread, the staged probe's exact base
  digest for Default or zero bytes for Bare, and one matching model and
  effort context per launch. The stored base is session-level evidence.
  It cannot prove which text or tools reached the provider on each turn.
  The tool digest covers the offline requests only.
* **Claude** requires an SDK request for every recorded SDK turn. Each
  request must resolve a shape in that session and match the model, effort,
  identity and tool schema. The CLI's permission mode and full list of
  available tools must also match on every launch. Both the probe and the
  audit require empty skill and slash command lists. Each session starts
  with the probe's exact initial schemas. A successful ToolSearch result
  must match the call ID, source assistant, query and returned references
  before it can add schemas. Subsequent requests must contain exactly the
  corresponding entries in catalog order. This includes cached shapes on
  resume. Missing evidence or a reset after compaction can exclude a run.

  A resume can replay an initialization after a zero-turn task notification.
  The notification must belong to the resumed session, both inits must match
  apart from event ID and timestamp, and the replay must be followed by exactly
  one primary work result with a matching session ID and positive turn count.
  Each resume still needs its own SDK turn and request evidence. Launch transcript
  errors identify the launch phase and SHA-256 of the transcript basename.

  The system text must end with the original append, checked by byte count
  and SHA-256. Bare requires exactly the identity and the append.
  Default requires the exact separator and the SHA-256 of the entire staged
  base. Claude 2.1.346 can split that base across two text blocks. The audit
  rejoins those fragments with two newlines before hashing and records the
  first fragment's byte count to detect layout changes on resume. The probe
  runs in `/app`. For comparison only, the audit maps the single project
  name in the backtick-quoted `/trial/.claude/projects/-app/memory/` path
  back to `-app`. All surrounding bytes must match. The Git reminder
  difference is outside this system-text check.

  On a base or tool mismatch, inspect `session_evidence[].rejected_shape`.
  After verifying the append, the audit keeps the tools digest even when
  the base fails first. Compare Default's `canonical_sha256` with the probe's
  `removed_sha256`. For split bases, `middle_bytes` and `middle_sha256` identify
  the first fragment. For Bare, `prefix_bytes` counts everything before the
  append. The diagnostic `base_bytes` excludes one trailing pair of newlines
  if present. Any nonempty prefix still fails.

  Assistant response models in both the CLI transcript and project journal
  must match the requested model exactly. No equivalent aliases have been
  verified. Only explicitly flagged synthetic API errors may report
  `<synthetic>`. A matching request or usage summary cannot override a
  contradictory response.

Missing, unmatched, mixed or contradictory evidence produces `infra` and
skips grading. Review the error and fingerprints against the pinned CLI
and repeat the offline fixtures if the format changed. Never move sessions
between arms. Local records cannot establish authenticated provider
processing, hidden native activity or changes after compaction that the
CLI does not record. Hold the comparison on unexpected drift or if a
required protection depends on removed prose.

After both smokes pass review, match the full Aeon panels with all 15
locked tasks in manifest order and two repetitions. Keep the three
[exploratory tasks](tasks.md) separate from the 12 scored tasks in analysis.
Pair by engine, task and repetition. Exclude smokes, retain failures and
report incomplete pairs. Each command plans 60 trials in a fresh directory.
Remove `--plan` to run on merged main.

```bash
mapfile -t tasks < <(python3 -c 'import json; print(*json.load(open("bench/tasks.json")), sep="\n")')
full=(--reps 2 --jobs 3)
for task in "${tasks[@]}"; do full+=(--task "$task"); done
"${pair[@]}" "${haiku[@]}" "${full[@]}" --plan
"${pair[@]}" "${sol[@]}" "${full[@]}" --plan
```

## What is measured

We use the [Terminal-Bench 4.1.0 release](https://github.com/harbor-framework/terminal-bench/releases/tag/v4.1.0)
and its [separate verifiers](https://www.tbench.ai/news/terminal-bench-4-1).
Harbor 0.28 accepts a [BaseAgent](https://github.com/harbor-framework/harbor/blob/main/src/harbor/agents/base.py)
by `harbor run --agent module.path:Class` with asynchronous `setup` and `run`.
We use Harbor to obtain the dataset and run its digest-pinned Docker images
directly. This lets the same controller meter every CLI, including private
servers and their descendants, preserve failed runs and enforce one network
policy. This is a short release comparison, not a leaderboard submission.

* [Selection and historical signal](tasks.md) are fixed in advance.
  [tasks.json](tasks.json) pins each task's instruction and configuration by
  SHA-256. The configuration includes both image digests, artifact paths and
  resource limits. The harness uses the exact same operator text for all four
  arms. It removes the upstream eight-hour allowance, makes repository paths
  relative to the agent’s working copy and asks for a complete, verified
  solution without clarifying questions. Launch order rotates by task and
  repetition.
* The benchmark wrapper limits native delegation on fresh and resumed
  launches, including helpers and native controls. Claude disallows
  `Task`, `Agent` and `Workflow`. Codex uses `agents.enabled=false` and
  `features.multi_agent_v2=false`. Native children can select a different
  model or effort outside Tau registration, while the spend guard prices
  usage at the trial rates. Aeon and Tau agents can still use `tau run`.
* Every measured Claude arm also uses `--disable-slash-commands`. An inline
  skill can change effort, and a forked skill can launch a different model
  outside Tau. Denying only `Skill` leaves direct slash invocation available.
  This excludes bundled and project skills and slash commands from the
  comparison. Claude still reads `CLAUDE.md` and supports ToolSearch.
  Earlier runs with these tools enabled used a different tool set. These
  launch options do not constrain arbitrary commands run through the shell.
* Aeon sets the orchestrator configuration and a standing directive. Tau
  receives the same delegation rule via `--extra-system`. Both specify the
  exact engine, model and effort for all descendants. The staged `tau run` wrapper
  records differing requests and applies the pin before provider selection.
  Each trial records its pin. Aeon and Tau trials list every bus registration
  in `agent_runs`, excluding Aeon's expired inbox reservation. A
  `settings_warning` appears in the text summary and HTML trial details
  without changing the grade or gate.
* Each trial starts from a clean image, private home and Git history. The trial
  receives a read-only tool bundle and the selected CLI login. It has no mount
  of the checkout, Docker socket, grader, solution, other trials or host home.
  A local CONNECT proxy allows provider HTTPS only. **Treat trial code as trusted
  with that subscription**. The CLI and its tools run as the same non-root user
  and can read that login. Use only the locked dataset and trusted builds.
* Aeon gets a new `aeon serve`, a local-delivery repo named `task`, and an
  operator message via `aeon chat`. A standing directive says that no operator
  will answer. We wait for the reply, queue, workers and
  bus to settle. See [submission and delivery](#submission-and-delivery)
  for the current protocol. Tau runs on a fresh journaled bus. We wait for its detached
  helpers as well as the foreground process. Native runs call `claude -p` and `codex exec`.
* The agent clock starts after repository setup and includes server startup,
  orchestration and delivery. Agent seconds, whole-trial wall time and run
  elapsed time are separate. Setup, API operations and the official verifier
  have their own failure timeouts. An agent that stalls without spending can
  wait indefinitely. Agents may choose their own internal limits.
  Each stopped container's declared regular files are transferred to a second,
  networkless verifier. Only its official binary reward counts. An interrupted
  agent can receive a diagnostic reward but still counts as a nonpass.
* The cost forecast assumes 40k input, 12k output, 500k cache-read and 35k
  cache-write tokens per trial. It uses the shared guard rates for the default pins
  ([Haiku](https://platform.claude.com/docs/en/models/haiku-5-5/overview) and Sol),
  which are planning estimates, not provider prices.

### Runaway guard

Every arm gets the same `--spend 0.50` threshold and the same four rates.
For each token category the guard uses the higher of the two configured
model prices. With the defaults that is $0.10 per million uncached input
tokens, $0.50 for output, $0.01 for cache reads and $0.20 for cache writes.
The run records these as `spend_rates`. The controller checks the resulting
`estimated_usd` about every 250 ms. CLI-reported dollars never affect the stop.
Only reported dollars enter `cost`. Codex cost remains unknown.

Claude messages and streamed thinking estimates cover work in progress.
Claude can restart its counters or resume from an older checkpoint under
the same session ID. The meter keeps each result separately and adds
only the increment when it recognizes the starting checkpoint. Otherwise
it advances the running total by the reported increment and keeps any
higher cumulative count. If increments are missing, the meter uses the
invocation's own turn and streamed usage to infer its contribution.
Only the remaining checkpoint growth can cover earlier interruptions.
Event order establishes precedence within a file. Across files the
meter requires a strictly earlier modification time.
Empty results leave earlier measurements intact and coverage partial.
Codex rollout and CLI totals for the same thread count once, with cached
input split out. Distinct helpers count separately. Interrupted totals
remain unknown, with observed counts kept separately. This guard depends on
usage events. Missing or delayed counters and in-flight calls can overshoot.

The default is ten times the old threshold and over twenty times the planned
per-trial estimate. The [post-sweep run](https://github.com/devGunnin/aeon/pull/21)
stopped 46 of 96 trials at $0.05. Those interrupted runs give lower bounds
on the work required. The [PR #28 run](evidence/release/README.md) used the
shared guard and recorded one release spend stop.

## Results and release decision

Open `bench/runs/<timestamp>/report.html` locally in a modern browser. The
single file embeds compressed transcripts, prompts, chat, item logs, diffs and
grader output. Select a cell, then a trial or artifact. The run directory also
has the planned matrix, each trial's result, and `results.json`. Use `--out`
to select a fresh directory. Keep raw runs private. Journals and CLI output
can contain sensitive information. Only reviewable measurements and sanitized
screenshots belong in Git. The harness never retries a trial.

The default gate compares against the pinned [`baselines.json`](baselines.json)
with the paired test in BASELINES.md and exits 1 when it flags a drop. The p-values are
nominal against a best-of-N baseline, so a flag is a reason to investigate. `--baseline
PATH` selects a stored run instead, and then the task manifest,
exact prompt hashes, models, prices, effort, spend threshold and rates, repetitions, concurrency
and native CLI and Git binaries must match. The runner checks every planned
pair and rejects incomplete references before spending. It never promotes or
retries a run. An agent may retry its own operations inside a trial. Its time,
logs, usage and failed jobs remain part of the trial.

The report shows **checks passed / checks available** beside **trials passed /
trials graded**. A spend stop earns zero on both metrics. Any verifier output
after a stop is diagnostic. Engine and infrastructure errors are shown as
incomplete and invalidate the comparison. A verifier failure with valid results
is a scored nonpass. The report also flags higher mean cost or tokens on
successful trials when both totals are known.

With `--baseline`, each arm has three one-sided paired sign tests. One task contributes at most
one vote per metric across both repetitions.

* Compare full passes, then separately compare checks passed. Both ignore
  ties. The verifier counts must agree for each task, so comparing check
  counts is equivalent to comparing fractions within the task. Large test
  suites have more weight in the descriptive totals and still get one vote.
* Compare summed agent seconds on tasks with equal full-pass counts. Count a
  slowdown above 25% against all other comparable tasks. Exclude spend stops.

The gate uses the exact binomial tail with a Bonferroni correction across 12
tests at a family-wide 5% level. Eight losses without improvements suffice.
It assumes independent task signs under the null. Shared provider outages,
load and small samples can distort results. The gate detects broad losses.
It has little power for isolated changes. A reference must have at least
eight tasks with some check credit in **each** arm for a release comparison.
A sparse binary pass rate alone cannot establish stability.

| Exit | Meaning |
| --- | --- |
| 0 | No significant loss, successful plan or explicit reference run |
| 1 | Significant loss in one or more arms, or a pinned-baseline flag. Results are already saved |
| 2 | Incomplete comparison, invalid setup or agent or infrastructure error. The pinned-baseline comparison never returns 2 |

## First reference

The [stored measurements](evidence/pre-fix/baseline.json) are a pre-fix
reference from Aeon `29f4491` and Tau `d53b46b`, kept as history. They are not
a release baseline and `run.py` does not read them. See the [task grid](evidence/overview.png)
and [one trial](evidence/trial.png) as originally rendered. Too few tasks passed for the pass-rate
test to trigger against this reference. We added the separate check-count
comparison after observing this floor, using the original verifier records.

The first attempt at Aeon's second music-harmony trial delivered a branch.
The orchestrator also copied the committed file into the original repository.
The adapter tried to switch branches there and Git refused to overwrite
`harmony.mxl`. The container had already been removed when we diagnosed it.
That attempt has logs and recovered CLI usage, with no final diff or grade.
We fixed delivery collection and manually repeated that slot. The adapter
then aborted on a three-second status poll timeout before snapshot and
grading. We made polling tolerate transient timeouts within the trial limit
and repeated that one slot a final time. Both infrastructure failures are
in `prior_attempts`. The summary lists their usage separately.
The 120 paired measurements include the replacement. No task failure or
timeout was rerun.
