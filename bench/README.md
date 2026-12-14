# Release benchmark

Run this manually before releasing **either** Agora or Pneuma. There is no CI
trigger. The runner also refuses GitHub pull request, merge queue and push
events. The default panel runs 12 tasks twice in each of four arms, with ten
trials in parallel. The 96 trials have a planning estimate of $2.05 and a
combined estimated stop of $4.80. There is no agent deadline or guaranteed
wall time. Use a dedicated Linux host.

The [post-sweep baseline](release.json) records all 96 release trials.
**Preflight rejects it.** Three verifier timeouts left missing scores and
three arms earned credit on fewer than eight tasks. A release decision needs
a complete reference with enough signal. See the [results and screenshots](evidence/post-sweep/README.md).
[baseline.json](baseline.json) preserves the original 120 trials as recorded,
including the old accounting errors.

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

# Start a new series. Omit --reference for a gate with a validated baseline.
python3 bench/run.py --dataset "$dataset" --reference \
  --agora target/release/agora --agora-revision "$(git rev-parse HEAD)" \
  --pneuma ../pneuma/target/release/pneuma --pneuma-revision "$(git -C ../pneuma rev-parse HEAD)"
```

Review a candidate with `--plan --baseline PATH` before using it for a gate.
Keep earlier measurements as history when replacing `bench/release.json`, or
supply `--baseline PATH` on later runs. Without a valid reference the release
gate stops before launching any trials.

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
  arms. It removes the upstream eight-hour allowance, makes repository paths
  relative to the agent’s working copy and asks for a complete, verified
  solution without clarifying questions. Native system prompts and the agents'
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
  Independent tips with no single delivery are reported as an error. A trial
  with no shipped commit submits a clean copy of the starting commit. Changes
  in the original checkout or an unfinished worker tree cannot substitute for
  delivery. Pneuma runs on a fresh journaled bus. We wait for its detached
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
  cache-write tokens per trial. It uses the short-context rates for
  [Haiku](https://platform.claude.com/docs/en/models/haiku-5-5/overview) and
  [Luna](https://developers.openai.com/api/docs/models/gpt-6-luna). The default
  `--spend 0.05` USD is a **metered stop**, not a hard billing guarantee.
  The controller checks reported usage about every 250 ms, using per-message
  Claude estimates and streamed thinking estimates until a final result.
  Resumed Claude sessions contribute their cumulative model usage and cost
  once. Codex rollout and CLI totals for the same thread count once. Distinct
  helpers count separately. In-flight requests, delayed usage and pricing tiers can overshoot.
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

The default gate compares against `bench/release.json`. The task manifest,
exact prompt hashes, models, prices, effort, spend, repetitions, concurrency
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

Each arm has three one-sided paired sign tests. One task contributes at most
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
| 1 | Significant loss in one or more arms |
| 2 | Incomplete comparison, invalid setup or agent or infrastructure error |

## First reference

The [stored measurements](baseline.json) are a pre-fix reference from Agora
`29f4491` and Pneuma `d53b46b`. See the [task grid](evidence/overview.png)
and [one trial](evidence/trial.png) as originally rendered. Too few tasks passed for the pass-rate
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
