# d61 post-release benchmark · 20–21 December 2026

Each cell gives **checks passed (partial credit) · full passes · USD · tokens · summed wall seconds**. Differences use percentage points for credit and counts for passes. Native rows are shared references. One old Haiku trial has partial usage, so its cost and token differences are approximate.

| Model | v0.1.4 + Tau v0.1.1 | v0.1.5 + Tau v0.1.3 | New − old |
|---|---|---|---|
| Haiku | 207/288 (71.9%) · 4/24 · ≥$4.174 · ≥77.30M · 28,297s | 212/288 (73.6%) · 5/24 · $7.494 · 106.96M · 38,734s | +1.74 pp · +1 · ≈+$3.319 · ≈+29.66M · +10,437s |
| Sol | 272/288 (94.4%) · 14/24 · $7.748 · 25.07M · 7,433s | 268/288 (93.1%) · 16/24 · $8.233 · 27.27M · 8,090s | -1.39 pp · +2 · +$0.484 · +2.20M · +657s |
| Claude native | 196/288 (68.1%) · 5/24 · $4.403 · 60.10M · 26,925s | shared reference | — |
| Codex native | 271/288 (94.1%) · 15/24 · $5.037 · 15.18M · 6,777s | shared reference | — |

**Keep Aeon v0.1.5.** Both models gained full passes. Haiku gained five checks, led by telecom (+5), while finance and topology lost nine combined. Sol lost four checks overall. CAD fell from 16/16 to 6/16 and the other tasks gained six combined. Neither model flags a paired quality drop. The extra usage is real enough to investigate. Even excluding layout on both sides, Haiku rose from $3.58 and 47.92M tokens to $5.16 and 65.62M. Sound change alone took 17,447 seconds against 1,221 previously for the same 10/14 checks. Excluding that task reverses the Haiku wall comparison.

**Keep Tau v0.1.3 provisionally.** Standalone Sol scored 274/288 and 16 passes versus native's 271 and 15, using 2.48M more tokens. On 23 matched Haiku slots Tau scored 177/277 and three passes versus native's 185 and four, using 11.78M fewer tokens. Neither comparison flags a drop. The independent version effect remains inconclusive because both components changed and the old standalone control is incomplete.

## Scored panel

A is the new pair, R the previous pair, T direct Tau v0.1.3 and N native. The [trial ledger](trials.csv) records the arm, exact revisions, prompt digest, trial status and grade. The [launch ledger](launches.csv) records engine, model, effort and role by trial, including workers, nested runs and resumes.

| Model | Arm | Checks · passes · USD · tokens · wall | Worker branch evidence |
|---|---|---|---|
| Haiku | R | 207/288 (71.9%) · 4/24 · ≥$4.174 · ≥77.30M · 28,297s | 14 confirmed plus 10 reviewed |
| Haiku | A | 212/288 (73.6%) · 5/24 · $7.494 · 106.96M · 38,734s | 14 confirmed plus 10 reviewed |
| Haiku | T | 177/277 (63.9%) · 3/23 · $2.985 · 47.61M · 20,001s |  |
| Haiku | N | 196/288 (68.1%) · 5/24 · $4.403 · 60.10M · 26,925s |  |
| Sol | R | 272/288 (94.4%) · 14/24 · $7.748 · 25.07M · 7,433s | 14 confirmed plus 10 reviewed |
| Sol | A | 268/288 (93.1%) · 16/24 · $8.233 · 27.27M · 8,090s | 14 confirmed plus 10 reviewed |
| Sol | T | 274/288 (95.1%) · 16/24 · $5.711 · 17.66M · 5,739s |  |
| Sol | N | 271/288 (94.1%) · 15/24 · $5.037 · 15.18M · 6,777s |  |

### Matched differences

Within each task, average the check fractions of shared repetitions. Give each task equal weight. W/T/L counts tasks by sign. The [one-sided test](../../BASELINES.md) enumerates all sign flips of nonzero task differences. A loss probability under the null of 0.05 or less flags investigation. These are nominal tests with only 12 tasks, two draws and overlapping workloads. A result above the threshold leaves equivalence unresolved.

| Model | Contrast | Slots | Mean credit Δ pp | W/T/L | p(loss) |
|---|---|---:|---:|---:|---:|
| Haiku | A − R | 24 | +6.32 | 6/3/3 | 0.9414 |
| Haiku | A − N | 24 | +10.85 | 6/4/2 | 0.9609 |
| Haiku | T − N | 23 | -2.82 | 3/5/4 | 0.3047 |
| Haiku | A − T | 23 | +13.67 | 8/2/2 | 0.9893 |
| Sol | A − R | 24 | -3.13 | 4/6/2 | 0.4844 |
| Sol | A − N | 24 | -2.75 | 3/6/3 | 0.2500 |
| Sol | T − N | 24 | +1.12 | 3/8/1 | 0.8750 |
| Sol | A − T | 24 | -3.87 | 2/7/3 | 0.1875 |

## Exploratory panel

Risk, WAL and photonics stay separate because of [verifier behavior](../../tasks.md). Denominators can change with the submission. These descriptive totals do not enter the recommendation.

| Model | Arm | Checks · passes · USD · tokens · wall | Worker branch evidence |
|---|---|---|---|
| Haiku | R | 220/232 (94.8%) · 1/6 · $2.138 · 26.11M · 15,352s | 0 confirmed plus 4 reviewed |
| Haiku | A | 219/232 (94.4%) · 1/6 · $3.845 · 49.64M · 12,829s | 1 confirmed plus 4 reviewed |
| Haiku | T | 220/232 (94.8%) · 1/6 · $2.646 · 31.67M · 25,683s |  |
| Haiku | N | 211/218 (96.8%) · 2/5 · $2.445 · 24.02M · 4,512s |  |
| Sol | R | 232/232 (100.0%) · 6/6 · $1.304 · 4.12M · 2,993s | 2 confirmed plus 4 reviewed |
| Sol | A | 232/232 (100.0%) · 6/6 · $1.405 · 4.14M · 2,686s | 2 confirmed plus 4 reviewed |
| Sol | T | 232/232 (100.0%) · 6/6 · $0.975 · 2.93M · 2,280s |  |
| Sol | N | 231/232 (99.6%) · 5/6 · $1.072 · 3.15M · 2,430s |  |

### Worker delivery

Every measured Aeon attempt delegated. In each model and release, 14/24 scored attempts had automatic branch confirmation. Review of the other ten found implementation changes on the item branches in all ten, giving **24/24 reviewed delivery** per group. The [branch review](branch-review.csv) records evidence for each directory case. It includes the current branch diff when the head advanced. Tests, notes and caches alone do not count. Exploratory delivery was Haiku 4/6 old and 5/6 new, Sol 6/6 both. All three missing deliveries were photonics.

Grades use the final declared files once, independent of branch delivery. In old Haiku session-window repetition 2, competing worker snapshots left the root unchanged despite branch work. Old Haiku risk repetition 2 selected the worker with a root conflict involving cache files. Both retain their original grade.

## Exceptions

* **Agent errors** — zero measured agent errors. A failed check is a graded outcome.
* **Unscored infrastructure** — Haiku T embedding repetition 2 timed out after 300 verifier seconds. A positive log line lacked the completed check record. Native Claude photonics repetition 1 also hit the verifier timeout. Excluded usage was respectively $0.033, 714,246 tokens, 582 seconds and $0.400, 4,154,633 tokens, 9,275 seconds.
* **Recovered transfer** — Haiku T CAD repetition 2 exceeded temporary storage quota before grading. Applying the single new-file diff for out.step reproduced Git blob 1c345373fa37600c20594991c3e6632d63781e57, matching the recorded prefix. Its first and only official grade was 0/8. Wall includes 183 additional verifier seconds.
* **Audit** — session model and effort matched in all measured trials. One exploratory Sol A WAL repetition 1 session had a different Codex base instruction digest than the historical probe. The common task prompt and pins matched. Its 97/97 is retained with strict_audit false.
* **Smokes** — session-window-debug ran first on each arm and model. New Aeon Haiku required forced shutdown after the adapter's six-second grace period. New Aeon Sol hit a verifier timeout. Both reran successfully through grading. All 12 smoke attempts are excluded. Smoke records use launch settings without the full session audit.

## Method and comparability

On this Linux host, the release checkout at 1b096b4 ran Terminal-Bench 4.1.0 in manifest order with two repetitions of all 15 tasks per model. Subscription CLIs were Claude Code 2.1.346 with claude-haiku-5-5 low and Codex 0.179.0 with gpt-6.2-sol medium. The unchanged unattended prompt forbids clarification and requires verification. No agent deadline, same nominal $1 billion guard as #420, four jobs per fresh series, up to eight concurrent. The launcher selected arms, skipped historical slots, retained session journals and summarized separately. The agent, collector and verifier code were unchanged. Official verifier limits still apply.

[PR #156](https://github.com/devGunnin/aeon/pull/156) supplied 40 R and 39 N grades from #414 and #420. For each task and model, take the earliest two graded, pin-checked, audited results by series start then trial ID. Exclude histories with more than two writers because supersession of duplicate output could change selection. R used 03871f5 with the same src and web trees as v0.1.4, paired with released Tau v0.1.1. The remaining 41 slots used published controls. All new pair and direct T slots ran fresh. SHA-256 checks verified the published Linux x86-64 assets.

| Release | Aeon SHA-256 | Tau SHA-256 |
|---|---|---|
| v0.1.5 + v0.1.3 | 83eba755980b0c3e9878f913441919a449167f4175b98cf874de3b98c800239a | eae7c5a9c06261698d6ada553a4b0051918a533056cd208fb3e098985e8bc32b |
| v0.1.4 + v0.1.1 | 9c1e8c28f1e222782f02237ea9ce870b830cb7e2dfd0e5bc473364e3c0343e2b | 0a74486a356b55a6f7e6df56b3c9c52579937ab7d010e9ab7999c30cc00e815a |

Historical working-copy-v3 and fresh v4 share task, prompt, CLI hashes and verifier. The collector change groups identical outputs after writer supersession. Selected historical submissions are comparable for description only. This mixed series cannot clear a cross-protocol release gate or replace the pinned baselines. Historical repetition labels denote selection order. Provider drift, variable concurrency and host load can affect results.

At the orchestrator's subscription-saving request, standalone Tau v0.1.1 stopped dispatch after 14 Sol trials had started. All finished. **X** in the ledger is excluded from comparisons. It recorded 96/106 checks and 7/11 passes on scored tasks and 116/116 and 3/3 exploratory. No old direct Haiku panel ran.

USD sums Claude CLI cost or Sol equivalents at $2 input, $10 output and $0.10 cache reads per million tokens. These are subscription usage estimates. Old Haiku layout repetition 1 includes 20,353,594 observed tokens priced at $0.296 using harness rates. The ≥ figures include this partial measurement. Wall seconds sum overlapping graded trials including setup and verification. Deltas use unrounded values.
