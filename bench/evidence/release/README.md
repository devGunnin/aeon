# Release benchmark · 14 December 2026

**Incomplete reference.** All [96 release trials](../../release.json) ran
once. The run and `--plan --baseline bench/release.json` both exited 2.
Two errors and three infrastructure failures leave 91 scored trials.
The gate cannot establish a regression or clear a release. No slots were
replaced. The [24 exploratory trials](exploratory.json) ran separately.

[HTML overview](overview.png) · [Layout error and verifier detail](trial.png) · [Product and meter follow-ups](findings.md)

| Project | [Pre-fix](../../baseline.json) | Measured main at launch |
| --- | --- | --- |
| Agora | `29f44914b1c0e8b24ba853b565d024c2f29d8d34` | `7f87c70893e4ad829c9cebed8029505d1c7a0a1f` |
| Pneuma | `d53b46b447f8d3f5de1c7aa768bfcba20def6d76` | `36f4a27d321f3b3068e69cde942e9310a53f90a5` |

Both new panels used the same locked release builds, Terminal-Bench 4.1.0
pins, low effort, two repetitions, ten jobs and no harness agent deadline.
Agora, Pneuma and native Claude used `claude-haiku-5-5`. Native Codex used
`gpt-6-luna`. [PR #21](https://github.com/devGunnin/agora/pull/21)
(item #29) is excluded. Its $0.05 guard stopped 45 Claude-based trials
and one Codex trial. This run includes PRs #22–25.

## Release results

The 12 shared tasks earned **699/1,108 checks (63.1%)** and **7/91 passes
(7.7%)** in 6,940.75 s. Reported costs totaled $11.246932 with 27 unknown.
Agora passed embedding twice, batched evaluation once, layout once and
retro console once. Pneuma and Claude each passed batched evaluation once.

| Arm | Checks before → after | Passes before → after | Reported USD (unknown trials) | Agent s | Trial wall s |
| --- | --- | --- | --- | ---: | ---: |
| Agora | 121/288 (42.0%) → 200/271 (73.8%) | 2/24 (8.3%) → 5/22 (22.7%) | $0.251750 (5) → $4.175935 (2) | 2,529 → 20,286 | 3,305 → 21,575 |
| Pneuma | 142/288 (49.3%) → 201/288 (69.8%) | 1/24 (4.2%) → 1/24 (4.2%) | $0.287707 (0) → $4.695577 (0) | 1,368 → 11,999 | 2,223 → 13,480 |
| Claude | 149/288 (51.7%) → 174/277 (62.8%) | 1/24 (4.2%) → 1/23 (4.3%) | $0.259889 (0) → $2.375421 (1) | 1,290 → 15,391 | 2,155 → 16,602 |
| Codex | 112/288 (38.9%) → 124/272 (45.6%) | 0/24 (0%) → 0/22 (0%) | Unknown (24) → unknown (24) | 2,892 → 3,755 | 4,394 → 5,870 |

Totals include time and available cost for unscored trials. Wall seconds
sum overlapping trials including setup and grading. Agent seconds exclude
both. The original 15-task run took 1,810.96 s. The table filters its
recorded values to the release tasks and scores timeouts at zero. The old
240 s deadline, $0.05 guard, prompts, delivery rules and accounting differ.
These figures cannot isolate the effect of the fixes.

| Arm | Pass | Task fail | Agent timeout | Spend stop | Error | Infra |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Agora | 5 | 17 | 0 | 0 | 2 | 0 |
| Pneuma | 1 | 23 | 0 | 0 | 0 | 0 |
| Claude | 1 | 21 | 0 | 1 | 0 | 1 |
| Codex | 0 | 22 | 0 | 0 | 0 | 2 |

The historical release subset had four passes, 84 task failures, five
Agora timeouts and three Codex timeouts. Two earlier Agora infrastructure
attempts for music remain separate in `baseline.json` under `prior_attempts`.

## Exceptions

| Trial | Outcome | Evidence |
| --- | --- | --- |
| `layout-config-recreation2-agora-1` | Error | A worker hit its agent-selected 3,600 s limit. Two internal retries shipped work. The bus failure still counts. Diagnostic 8/9. |
| `cad-model-agora-2` | Error | Item 3 targeted a SHA as a branch. Item 4 verified the delivery on the branch. Diagnostic 1/8. |
| `embedding-drift-monitor-claude-1` | Infra | Agent finished in 823.356 s. Verifier exceeded 300 s. |
| `retro-console-soc-codex-1` | Infra | Agent finished in 111.058 s. Verifier exceeded 1,200 s. |
| `cad-model-codex-2` | Infra | Verifier exited 1 without a reward. Its convex hull criterion raised “No points given”. |
| `retro-console-soc-claude-2` | Spend | Stopped at $0.502328 estimated after 2,759.097 s. Diagnostic 7/8, credited 0/8 and a nonpass. |

The guard prices uncached input, output, cache reads and cache writes at
$0.10, $0.50, $0.01 and $0.20 per million tokens in every arm. Reported
dollars can exceed $0.50. For example, `retro-console-soc-pneuma-2` reported
$1.544384 at a guard estimate of $0.420583. Codex reported no dollars.

## Remaining pinned tasks

The [three exploratory tasks](../../tasks.md#release-subset) ran in
12,397.26 s. All five passes came from `risk-scorer-replay`. There were
18 task failures, one engine error and no infrastructure failures,
agent timeouts or spend stops. In `photonic-waveguide-routing-pneuma-1`,
Claude returned HTTP 401 for an expired OAuth token after 12,156.635 agent
seconds. Pneuma reported the error and exited 1. The verifier's 12/14 is
diagnostic only. This panel also exited 2.

| Arm | Checks | Passes | Task fail | Reported USD (unknown trials) | Agent s | Trial wall s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Agora | 223/232 | 2/6 | 4 | $4.453946 (0) | 15,448 | 15,682 |
| Pneuma | 212/218 | 2/5 | 3 | $2.939459 (1) | 21,894 | 22,261 |
| Claude | 221/232 | 1/6 | 5 | $4.244553 (0) | 7,366 | 7,563 |
| Codex | 212/232 | 0/6 | 6 | Unknown (6) | 1,376 | 1,833 |

## All 15 tasks for historical context

These totals include both panels. The WAL task alone contributes 194
checks per arm. The release gate uses only the 12-task table above.

| Arm | Checks before → after | Passes before → after | Reported USD (unknown trials) | Trial wall s |
| --- | --- | --- | --- | ---: |
| Agora | 325/520 → 423/503 | 2/30 → 7/28 | $0.305836 (7) → $8.629880 (2) | 4,370 → 37,257 |
| Pneuma | 358/520 → 413/506 | 1/30 → 3/29 | $0.368986 (0) → $7.635036 (1) | 2,964 → 35,741 |
| Claude | 366/520 → 395/509 | 1/30 → 2/29 | $0.341981 (0) → $6.619974 (1) | 2,828 → 24,165 |
| Codex | 321/520 → 336/504 | 0/30 → 0/28 | Unknown (30) → unknown (30) | 5,487 → 7,702 |

Both panels were checked against the planned trial IDs, prompts, raw trial
records and available verifier counts and rewards. The release JSON shortens
the three infrastructure messages to omit host paths and Docker commands.
The exploratory JSON replaces the failed job ID with the engine's reason.
Logs and self-contained reports remain private.
