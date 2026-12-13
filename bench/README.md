# Release benchmark

Run this by hand on a dedicated Linux host before releasing **either** Agora or
Pneuma. There is no CI trigger. The four arms run the same 15 tasks twice. A full
run targets 45 minutes on warm images, with ten trials at a time. Cold pulls,
provider queues, slow disks and verifier runtimes can push it past that target.

## Run

Use Python 3.11+, Docker Engine, Git, patchelf, Rust, uv and the native Linux
Claude Code and Codex executables. Configure Git's user name and email on the
host. The trial Git repos use that same identity. Use dedicated subscription
logins for the two CLIs. Confirm them with `claude auth status` and
`codex login status`. The adapter expects their file-based logins at
`~/.claude/.credentials.json` and `~/.codex/auth.json`.

From the Agora checkout, with the desired Pneuma checkout alongside it, run

```sh
cargo build --release --locked
cargo build --release --locked --manifest-path ../pneuma/Cargo.toml

# Download once, outside the checkout.
uvx --from harbor==0.28.0 harbor datasets download terminal-bench/terminal-bench@4.1.0 \
  --output-dir "$HOME/.cache/agora-bench"
dataset="$HOME/.cache/agora-bench/terminal-bench"
python3 bench/run.py --dataset "$dataset" --plan

python3 bench/run.py --dataset "$dataset" \
  --agora target/release/agora --agora-revision "$(git rev-parse HEAD)" \
  --pneuma ../pneuma/target/release/pneuma --pneuma-revision "$(git -C ../pneuma rev-parse HEAD)"
```

The executable paths select the builds. Revisions are optional labels, so supply
them only for clean builds of those commits. The report also records versions
and SHA-256 hashes of the original binaries. To measure a Pneuma release
candidate, pass its binary to `--pneuma`. Both the private Agora server and the
direct Pneuma arm use it. The default is the Pneuma on PATH.

The default engine for both wrappers is Claude Code. Use `--engine codex` for
the second comparison. Claude arms use `claude-haiku-5-5`, Codex arms use
`gpt-6-luna`, all at low effort. Only comparisons **within an engine** isolate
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
  arms. It changes the upstream eight-hour allowance to the trial limit,
  normalizes `/app/` paths to repository-relative paths for Git worktrees, and
  adds the shared delivery instructions. Native system prompts and the agents'
  own orchestration remain intact. Launch order rotates by task and repetition.
* Each trial starts from a clean image, private home and Git history. The trial
  receives a read-only tool bundle and the selected CLI login. It has no mount
  of the checkout, Docker socket, grader, solution, other trials or host home.
  A local CONNECT proxy allows provider HTTPS only. **Treat trial code as trusted
  with that subscription**. The CLI and its tools run as the same non-root user
  and can read that login. Use only the locked dataset and trusted builds.
* Agora gets a new `agora serve`, a local-delivery repo named `task`, and an
  operator message via `agora chat`. We wait for the reply, queue, workers and
  bus to settle. A single delivered branch tip or the top of a stack is graded
  in a fresh detached worktree, even if the orchestrator also wrote to /app.
  Independent unintegrated tips are ambiguous and reported as an error. With no
  shipped commit we collect the original checkout. The agent decides how to do
  the work. Pneuma runs on a fresh journaled bus with its ordinary peer and
  helper tools. Native runs call `claude -p` and `codex exec`.
* The agent clock starts after repository setup and includes server startup,
  orchestration and delivery. The default `--limit 240` seconds allows for the
  observed 143 s Agora and 164 s Pneuma runs on risk-scorer-replay. Agent
  seconds, whole-trial wall time and total elapsed run time are separate.
  Each stopped container's declared regular files are transferred to a second,
  networkless verifier. Only its official binary reward counts. An interrupted
  agent can receive a diagnostic reward but still counts as a nonpass.
* The cost forecast assumes 40k input, 12k output, 500k cache-read and 35k
  cache-write tokens per trial. It uses the short-context rates for
  [Haiku](https://platform.claude.com/docs/en/models/haiku-5-5/overview) and
  [Luna](https://developers.openai.com/api/docs/models/gpt-6-luna). The default
  `--spend 0.05` USD is a **metered stop**, not a hard billing guarantee.
  The controller checks reported usage about every 250 ms, using per-message
  Claude estimates until final results and cumulative Codex rollout counters
  per session. In-flight requests, delayed usage and pricing tiers can overshoot.
  Claude's reported dollars are list-price equivalents on a subscription.
  Codex reports no dollars. Estimates never fill the measured dollar column.
  Interrupted totals are unknown, with observed counts kept separately.

## Results and release decision

Open `bench/runs/<timestamp>/report.html` locally in a modern browser. The
single file embeds compressed transcripts, prompts, chat, item logs, diffs and
grader output. Select a cell, then a trial or artifact. The run directory also
has the planned matrix, each trial's result, and `results.json`. Use `--out`
to select a fresh directory. Keep raw runs private. Journals and CLI output
can contain sensitive information. Only reviewable measurements and sanitized
screenshots belong in Git. The harness never retries a trial.

By default the script compares against [baseline.json](baseline.json).
`--baseline PATH` selects another stored release. The settings and trial pairs
must match. The HTML highlights lower pass rates, fewer verifier checks passed,
time increases over 25% at equal pass counts, and higher mean tokens or cost
among successful trials. Those descriptive changes can be noisy.

The gate counts one vote per task for each arm, using the change in number of
passes over both repetitions. It ignores ties, tests the probability of at
least as many losses under a fair sign flip, then applies a Bonferroni correction
over the four arms and three metrics. Eight worse tasks and no improvements
are significant. A single flaky task cannot trip the gate. A low-scoring
baseline with fewer than eight solved tasks in an arm cannot detect a
significant drop in that arm’s pass rate.

The second metric compares the number of verifier checks passed per task,
summed across repetitions. Time and spend stops get zero credit. This can
detect widespread losses even when neither version fully solved a task.
Checks within one task still yield only one vote. Only the binary verifier
reward determines a pass.

The third metric tests for a typical slowdown beyond 25% in agent time.
It compares summed agent seconds across repetitions on tasks with unchanged
pass counts, including failed tasks and timeouts. It excludes pairs stopped
by spend limits. The one-sided sign test counts tasks over that threshold
against all other comparable tasks. The same multiple-testing correction
applies. This catches sustained latency increases even when successes are rare.

A trial hitting its time or spend limit is a nonpass, distinct from a
grader failure. Agent errors and infrastructure failures are inconclusive.

| Exit | Meaning |
| --- | --- |
| 0 | No significant loss, or explicit reference run |
| 1 | One or more arms significantly worse at family-wide 5% |
| 2 | Incomplete comparison, engine error, infrastructure problem or invalid arguments |

Promote a reviewed release by replacing `bench/baseline.json` with its
`results.json` in a deliberate commit. Keep the previous version in Git history.
The runner never promotes a candidate itself.

## First reference

The [stored measurements](baseline.json) are a pre-fix reference from Agora
`29f4491` and Pneuma `d53b46b`. See the [task grid](evidence/overview.png)
and [one trial](evidence/trial.png). Too few tasks passed for the pass-rate
test to trigger against this reference. We added the separate check-count
comparison after observing this floor, using the original verifier records.

The first attempt at Agora's second music-harmony trial delivered a branch.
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
