# Aeon v0.1.8 post-release benchmark

Both models lost two full passes against v0.1.5, the last measured release. Neither loss crossed the paired investigation threshold. **One Aeon delivery failure needs follow-up.** Sol's refusals reproduced across releases and controls. The same-window comparison in work item #918 is the better test of version effects.

| Model and arm | Checks | Passes | USD | Tokens | Wall s |
|---|---:|---:|---:|---:|---:|
| Haiku Aeon v0.1.5 | 212/288 (73.6%) | 5/24 | 7.494 | 106.96M | 38,734 |
| Haiku Aeon v0.1.8 | 196/288 (68.1%) | 3/24 | 5.061 | 75.34M | 25,380* |
| Haiku change | −16 (−5.56 pp) | −2 | −2.433 | −31.62M | −13,354* |
| Haiku Tau v0.1.3 | 188/288 | 4/24 | 3.010 | 48.06M | 20,349 |
| Native Claude | 196/288 | 5/24 | 4.403 | 60.10M | 26,925 |
| Sol Aeon v0.1.5 | 268/288 (93.1%) | 16/24 | 8.233 | 27.27M | 8,090 |
| Sol Aeon v0.1.8 | 251/288 (87.2%) | 14/24 | 5.788 | 17.90M | 6,509 |
| Sol change | −17 (−5.90 pp) | −2 | −2.444 | −9.38M | −1,581 |
| Sol Tau v0.1.3 | 274/288 | 16/24 | 5.711 | 17.66M | 5,739 |
| Native Codex | 271/288 | 15/24 | 5.037 | 15.18M | 6,777 |

Controls are shared. Changes use unrounded totals. The one-sided paired loss test gave p = 0.0625 for Haiku (1 task improved, 6 tied, 5 declined) and 0.3906 for Sol (3 improved, 6 tied, 3 declined). Two repetitions leave substantial uncertainty.

\* Host contention affects time comparisons. The ledger flags all trials running at or after 22:16 UTC on December 21 when #918 started. Five scored Haiku repetition 2 trials overlapped on finance, solver, topology, layout and retro console; one exploratory photonics trial also overlapped. Treat those times as contaminated. Scores and tokens remain usable.

**Token accounting.** Follow-ups #915 and #916 found consistent accounting across arms. On jointly solved tasks their comparisons found roughly 54–70% more tokens with Aeon than native. Apparent savings from short refusals and early exits do not demonstrate better efficiency. On this panel's 12 shared Sol passes Aeon used 12.00M versus 7.11M native (+69%). Haiku shared only two passes, 12.99M versus 8.78M (+48%).

## Aeon worker-branch delivery

In the scored v0.1.8 panel, automatic branch confirmation recorded Haiku **14/24** delivered and Sol **11/24** delivered. Haiku has 10 unknown; Sol has 10 unknown and 3 no. Unknown does not establish delivery or failure. These counts measure branch delivery separately from grades and final integration. The [prior branch review](../2026-12-20-d61/README.md#worker-delivery) found 24/24 reviewed delivery for each model in v0.1.5 after reviewing its 10 unknowns per model; those reviewed counts are not directly comparable to the automatic confirmations above.

## Haiku delivery

Music fell from 18/26 to 7/26. In repetition 2 the implementation worker wrote `harmony.mxl`. A second worker copied it from the first commit and edited it on a separate branch. The parent failed to integrate the two versions. The collector found competing writers and submitted the unchanged root, scoring 0/13. This is an Aeon delivery failure for follow-up #921. Telecom lost five checks, batched evaluation lost three and topology gained five. No regrading or substitution was performed.

## Errors and infrastructure

- **Agent errors** — none. Refusals, the CAD early ending and the music delivery failure received official grades.
- **Infrastructure** — one direct Tau Haiku embedding repetition 2 verifier hit its official 300-second timeout ($0.027, 520,044 tokens, 569 wall seconds excluded). Its retry passed. The two historical #708 timeouts remain excluded.
- **Smokes** — all six session-window trials graded before measurement and are excluded. Haiku Aeon, Tau and native scored 5, 6 and 6 of 9. Sol scored 9/9 on all three.
- **Pins** — launch settings matched throughout. Session journals confirmed model and effort in measured and diagnostic trials. Smokes used launch checks only.

## Exploratory results

[Verifier behavior](../../tasks.md) can change the denominator on risk, WAL and photonics. These grades stay outside the scored panel.

| Arm | Checks | Passes | USD | Tokens | Wall s |
|---|---:|---:|---:|---:|---:|
| Haiku Aeon v0.1.5 | 219/232 | 1/6 | 3.845 | 49.64M | 12,829 |
| Haiku Aeon v0.1.8 | 126/136 | 1/6 | 3.724 | 38.90M | 17,201* |
| Haiku Tau | 220/232 | 1/6 | 2.646 | 31.67M | 25,683 |
| Native Claude | 223/232 | 2/6 | 3.416 | 31.08M | 10,513 |
| Sol Aeon v0.1.5 | 232/232 | 6/6 | 1.405 | 4.14M | 2,686 |
| Sol Aeon v0.1.8 | 226/232 | 4/6 | 0.880 | 2.26M | 2,368 |
| Sol Tau | 232/232 | 6/6 | 0.975 | 2.93M | 2,280 |
| Native Codex | 231/232 | 5/6 | 1.072 | 3.15M | 2,430 |

## Sol findings

| Task | v0.1.5 | v0.1.8 | v0.1.8 diagnostic repeat | Tau v0.1.3 | Native Codex |
|---|---|---|---|---|---|
| Telecom | 20/20 · 2/2 | 0/20 · 0/2 | 0/20 · 0/2 | 20/20 · 2/2 | 19/20 · 1/2 |
| Risk (exploratory) | 10/10 · 2/2 | 4/10 · 0/2 | 7/10 · 1/2 | 10/10 · 2/2 | 10/10 · 2/2 |
| CAD | 6/16 · 0/2 | 5/16 · 0/2 | — | 11/16 · 1/2 | 11/16 · 1/2 |

**Sol refusals explain the telecom and risk losses.** Both tasks succeeded under v0.1.5. Neither historical control showed these refusals. All four telecom runs now declined cross-service linkage of personal records or required proof of synthetic data. In the original pair workers declined after dispatch. In the repeat pair the parent declined before dispatch. On risk, workers declined black-box reconstruction in the first trial and the parent declined in the second. The repeat gave one full pass and another parent refusal. The four additional trials use identical settings and stay outside the primary comparison.

Same-day follow-up #912 reproduced these responses on v0.1.5, native Codex and direct Tau. The [public telecom evidence](https://github.com/harbor-framework/terminal-bench/issues/1397#issuecomment-7928644508) records first-turn refusals on 3/6 attempts on each Aeon release, 2/2 native and 1/2 Tau. The data are synthetic but that information is absent from the agent image and task instructions. Follow-up risk probes also elicited objections to reconstructing a scorer. This supports model drift across arms. The older grades alone could not resolve attribution.

Independent follow-up #913 found matching initial Sol inputs across the 30 prior and current trials after normalizing dates, session IDs and initial commit hashes. In its same-day telecom and risk comparison, 12/16 trials across all four arms, including native Codex, involved a refusal or a zero-tool exit. That count includes a v0.1.8 risk trial where an initial worker quit and a retry succeeded; it is not a count of failed trials. Together these observations support model or serving drift, but do not prove its cause.

**Early turn ending.** In CAD repetition 2 Sol said the task needed a worker, then finished in 7.2 seconds without dispatch or output (0/8). This resembles early endings reported outside Aeon (#900). All 30 previous Aeon Sol trials delegated, including both CAD attempts (3/8 each). Investigate the interaction with the routing instruction separately. The evidence does not establish an Aeon defect.

The two telecom refusals alone account for 20 lost checks and two lost passes. Removing those slots and CAD repetition 2 from both releases as a sensitivity check gives 251/260 versus 245/260 and 14/21 passes each. This post hoc comparison cannot establish equivalence. The headline retains every graded outcome, including the low cost and short duration of non-deliveries.

### What changed since the last measurement

The [source comparison](https://github.com/devGunnin/aeon/compare/v0.1.5...v0.1.8) includes Linux Cargo cache preparation at worker startup and cleanup (#166), which can affect execution and timing. Private Tailscale origin discovery (#162) is opt-in. The bench uses local origins. No pack was imported, so the profile pack settings, import cap on session turns and exclusion of profile updates (#167 and #169) did not change these sessions. Mobile chat scrolling (#163), preview text (#175) and icons (#181) are outside the agent path.

The worker and routing prompts in `src/context.rs` and the benchmark code are unchanged. For both repetitions of all three tasks, initial parent message text and base instructions matched the previous journals after normalizing the date. Where both versions launched a first worker, only the generated brief and delivery branch line differed in the initial messages. No task, prompt, model or product tuning was applied.

## Method and evidence

[Trial ledger](trials.csv) · [Launch settings](launches.csv) · [Prior grades and pins](../2026-12-20-d61/README.md). A denotes Aeon, T direct Tau and N native. Join this ledger's graded scored and exploratory trials with the graded T and N rows in [#708](../2026-12-20-d61/trials.csv). Keep the prior A rows for comparison. No v0.1.6 or v0.1.7 measurement exists. The 118 reused control grades share the task, prompt, tools, model, effort and verifier. Only missing Haiku Tau embedding repetition 2 and native Claude photonics repetition 1 ran fresh. As in [PR #165](https://github.com/devGunnin/aeon/pull/165), older native controls include working-copy-v3 history. This is a descriptive comparison across dates and protocols, outside the release gate.

On the same Linux machine, subscription Claude Code 2.1.346 ran claude-haiku-5-5 low and Codex 0.179.0 ran gpt-6.2-sol medium. The CLI and Tau hashes matched #708. The published Linux x86-64 Aeon v0.1.8 SHA-256 was `a8a72b4ab93e30f8ae09a437cb4d8e4e7a50620c9e51575b6500dac86e0d5195`. Terminal-Bench 4.1.0, working-copy-v4, same unattended prompt hashes, two repetitions of 15 tasks, four jobs per model, no agent deadline, same nominal billion-dollar guard. The official verifier limits remain. The local launcher filtered slots, retained session journals and checked disk before dispatch because this host can fill during a run.

USD uses Claude CLI estimates or Sol equivalents at $2 input, $10 output and $0.10 cached reads per million tokens. Wall time sums overlapping trials including setup and verification. Host load, provider changes and two draws per task limit inference. The [paired test](../../BASELINES.md) gives each task equal weight, averages its two check fractions and enumerates sign flips. A one-sided loss probability at or below 0.05 warrants investigation.
