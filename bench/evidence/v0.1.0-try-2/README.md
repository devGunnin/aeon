# v0.1.0 release benchmark, try 2

**The reported results meet the matched release bar.** Across the 23 slots that
scored in item #89, Aeon gained one check (202/278 vs 201/278), kept
4/23 full passes and reported $6.50 vs $6.72. All 48 new trials were
graded. There were no engine errors, infrastructure failures, spend stops
or failed items in either new arm.

**All 24 Aeon trials scored 207/288 (71.9%) and 4/24.** This falls below
#89's 72.3% on its smaller sample. Telecom repetition 2, unscored in #89
after a commit identity error, added 5/10 here. The operator specified
using the 23 common slots for the decision. Two resumed workers have
incomplete usage, so reported cost may be understated.

[All 96 records](release.json) · [Delivery audit and follow-ups](audit.md) ·
[HTML overview](overview.png) · [Layout detail](trial.png)

## Release results

Each row reads [PR #51, item #129](../v0.1.0/README.md) → try 2.
Dollar and token columns sum available totals. Trial wall seconds include
setup and grading, and overlap. The HTML grid shows agent seconds.
The 48 fresh trials took 8,942.09 seconds elapsed. There is no common
elapsed time for the combined runs.

| Arm | Partial credit | Full passes | Reported USD | Tokens with final counts | Trial wall s |
| --- | --- | --- | --- | --- | --- |
| Aeon | 197/288 (68.4%) → 207/288 (71.9%) | 4/24 → 4/24 | 7.902238 → 6.713714 | 110,321,009 → 85,518,267 | 28,543 → 20,943 |
| Tau | 181/256 (70.7%) → 204/288 (70.8%) | 3/21 → 4/24 | 4.099772 → 4.307512 | 59,089,331 → 69,135,203 | 29,500 → 21,551 |
| Claude, reused | 180/268 (67.2%) | 2/22 | 3.752378 | 42,512,371 | 32,102 |
| Codex, reused | 116/288 (40.3%) | 0/24 | Unknown | 8,914,265 | 5,387 |

Aeon gained ten checks over try 1, including six on music and five on
sound change. CAD and HOF each lost two. All 24 trials shipped work.
The 22 final token totals plus 6,603,762 observed on two incomplete
streams give **92,122,029 observed**. Sound change 1 and layout 1
reported $0.051118 and $0.076445, respectively. Both may omit usage after
a zero-turn result. [The audit](audit.md#benchmark-accounting) shows
the corrections for restarted counters and shared checkpoints.

Tau's earlier three verifier timeouts now scored 9/11 on embedding 2,
7/8 on retro console 1 and 8/13 on music 1. On the 21 common graded
slots Tau moved from 181/256 to 180/256 and from 3/21 to 4/21 full passes.
The longest new agent run was Tau layout 2, a 9/9 pass after 7,380.882 s.

### Aeon on the 23 slots scored in item #89

| Run | Checks | Passes | Reported USD | Tokens with final counts | Additional observed tokens | Wall s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Item #89](../token-cost/README.md) | 201/278 (72.3%) | 4/23 | 6.721537 | 97,016,187 | — | 24,505 |
| [Try 1](../v0.1.0/README.md) | 191/278 (68.7%) | 4/23 | 7.391734 | 103,524,745 | — | 27,566 |
| Try 2 | 202/278 (72.7%) | 4/23 | 6.497871 | 81,742,911 | 6,603,762 | 18,216 |

Matching the 23 scored IDs in [agora.csv](../token-cost/agora.csv)
gives $6.49787123 vs $6.72153711 (down 3.3%) and 88,346,673 observed
tokens vs 97,016,187. All 23 trials finished and scored. Final spend
and token totals remain unverified for sound change 1 and layout 1.
The sample is small and the one-check gain is descriptive.

## Outcomes and exceptions

| Arm | Full pass | Task miss | Spend stop | Engine error | Infra |
| --- | ---: | ---: | ---: | ---: | ---: |
| Aeon | 4 | 20 | 0 | 0 | 0 |
| Tau | 4 | 20 | 0 | 0 | 0 |
| Claude | 2 | 19 | 1 | 1 | 1 |
| Codex | 0 | 24 | 0 | 0 | 0 |
| Total | 10 | 83 | 1 | 1 | 1 |

All three exceptions are unchanged Claude records from item #89.

* **Infrastructure failure.** Embedding 1's verifier timed out at 300 s.
  The trial is unscored. Its known usage and wall time remain included.
* **Spend stop.** Layout 1 reached $0.510893 estimated and earned 0/9.
  The diagnostic 9/9 does not count. Observed 37,103,796 tokens.
* **Engine error.** Layout 2 reported revoked authorization and exited 1.
  The diagnostic 1/9 is unscored. Observed 21,021,225 tokens.

Both Claude layout trials lack final costs and tokens. Codex reports
no dollar totals. The two unscored Claude slots prevent the four-arm
statistical gate from running. No new reference was installed. The
[aborted launch on the earlier Tau build](audit.md#earlier-launch-on-tau-7cfa681)
is separate from these results.

### Every release trial

Cells show checks earned in repetitions 1 and 2. A tick marks an official
binary pass. Other numerical results are scored task misses unless marked
as a stop.

| Task | Aeon | Tau | Claude | Codex |
| --- | --- | --- | --- | --- |
| session-window-debug | 8/9 · 5/9 | 6/9 · 6/9 | 6/9 · 6/9 | 6/9 · 6/9 |
| embedding-drift-monitor | 11/11 ✓ · 9/11 | 11/11 ✓ · 9/11 | Infra · 10/11 | 10/11 · 10/11 |
| batched-eval-parity | 4/5 · 5/5 ✓ | 5/5 ✓ · 5/5 ✓ | 5/5 ✓ · 5/5 ✓ | 2/5 · 2/5 |
| sound-change-cascade | 5/7 · 5/7 | 5/7 · 5/7 | 5/7 · 5/7 | 0/7 · 0/7 |
| layout-config-recreation2 | 8/9 · 9/9 ✓ | 8/9 · 9/9 ✓ | Stop (0/9) · Error | 8/9 · 8/9 |
| cad-model | 2/8 · 0/8 | 0/8 · 0/8 | 2/8 · 0/8 | 0/8 · 0/8 |
| telecom-entity-resolution | 5/10 · 5/10 | 5/10 · 4/10 | 7/10 · 4/10 | 6/10 · 6/10 |
| retro-console-soc | 6/8 · 8/8 ✓ | 7/8 · 6/8 | 7/8 · 6/8 | 5/8 · 6/8 |
| music-harmony | 8/13 · 8/13 | 8/13 · 9/13 | 7/13 · 8/13 | 0/13 · 0/13 |
| fin-saccr-rwa | 21/24 · 21/24 | 20/24 · 20/24 | 21/24 · 20/24 | 21/24 · 19/24 |
| ks-solver-cpp | 1/2 · 1/2 | 1/2 · 1/2 | 1/2 · 1/2 | 0/2 · 1/2 |
| hof-topology-interpenetration | 27/38 · 25/38 | 27/38 · 27/38 | 27/38 · 27/38 | 0/38 · 0/38 |

### Exploratory tasks skipped

The orchestrator skipped the Haiku exploratory panel to save Claude
credits. For each of `risk-scorer-replay`, `wal-recovery-ordering`
and `photonic-waveguide-routing`, both repetitions of Aeon and Tau were
skipped. These 12 slots are outside the counts above. Try 2 does not
retest the exploratory Haiku spend stop or OAuth failures from
[try 1](../v0.1.0/exploratory.json). No historical exploratory results
were substituted.

## Builds and method

| Arm | PR #51 | Try 2 |
| --- | --- | --- |
| Aeon | `98d54eb4cab75b8d8ff13034265642f8171bf926` with Tau `8548c167316c9569e98689e9d3f61cb490392740` | `3a922aa57ccb0bd7d88f1f151c121abccb18616e` with Tau `9927a58f3b67706e9c42f215ebfed3cf24288186` |
| Direct Tau | `c8fb20fc2d96f3d9c88a1a39d6e671ec49bed48f` from #89 | `9927a58f3b67706e9c42f215ebfed3cf24288186` |
| Claude Code | 2.1.346 from #89 | Same records |
| Codex | codex-cli 0.177.4 from #89 | Same records |

Item #89 used Aeon and runner `668751032be01fa48852bddb46b48b3b52a15f2d`
with Tau `c8fb20fc2d96f3d9c88a1a39d6e671ec49bed48f`. Native CLIs ran
directly. The records identify binaries by version and SHA-256.
Try 2 used locked builds and [the release runner](../../run.py) from
`3a922aa` with `run.ARMS = ("Aeon", "Tau")` set in memory in reference
mode. The [12 pinned Terminal-Bench 4.1.0 tasks](../../tasks.md) ran
twice with ten concurrent slots. Haiku 5.5 and native Codex's GPT-6 Luna
used low effort. The shared $0.50 estimated guard, verifier timeouts and
absence of an agent deadline were unchanged. No measured trial was replaced.

I checked the prompt and manifest hashes, native binaries, per-trial
records, verifier counts and rewards, and replayed the usage logs for
all 96 slots. The [meter fix](../../usage.py) changed three Aeon records.
Replaying #89 and try 1 left historical costs and tokens unchanged.
The screenshots use the existing offline HTML renderer with PR #51 as
baseline and only sanitized measurements attached. Raw reports and logs
remain private.
