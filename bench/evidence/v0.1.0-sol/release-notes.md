Install Aeon and Tau v0.1.0 on Linux x86-64 or Apple silicon macOS.

```sh
script=$(curl -fsSL https://raw.githubusercontent.com/devGunnin/aeon/v0.1.0/install.sh) && sh -c "$script" && export PATH="$HOME/.local/bin:$PATH"
```

On the 23 slots matched with #89 in the [Haiku benchmark](https://github.com/devGunnin/aeon/tree/v0.1.0/bench/evidence/v0.1.0-try-2), Aeon passed 72.7% of checks (202/278) and 4/23 tasks in full. No trials failed. Reported cost was $6.50 and may be understated because two resumed workers had incomplete usage data.

## Sol reference results

GPT-6.2 Sol at medium effort, 12 scored tasks × 2 repetitions. List USD uses standard short-context prices. [Full results and trial records](https://github.com/devGunnin/aeon/blob/main/bench/evidence/v0.1.0-sol/README.md).

| Arm | Checks | Passes | List USD | Tokens/trial |
| --- | ---: | ---: | ---: | ---: |
| Aeon | 274/288 | 16/24 | $10.40 | 1.372M |
| Tau | 281/288 | 19/24 | $7.47 | 886k |
| Native Codex | 282/288 | 19/24 | $7.67 | 855k |

Aeon trails on Sol, and a fix is in progress. There were 0 infrastructure failures across release and exploratory trials.

| Exploratory arm | Checks returned | Passes | List USD | Tokens/trial |
| --- | ---: | ---: | ---: | ---: |
| Aeon | 134/136* | 4/6 | $2.48 | 1.107M |
| Tau | 232/232 | 6/6 | $1.56 | 592k |
| Native Codex | 232/232 | 6/6 | $1.65 | 620k |

* Aeon's exploratory counts are not comparable: WAL repetition 1 scored 96/97 and repetition 2 scored 0/1 after the structural gate rejected a new `unittest` import. All other exploratory submissions passed.
