#!/bin/zsh
# seed.sh LABEL: adds an interface merge without pictures, and a card with an animated page
unset AEON_HOME AEON_AGENT TAU_BUS TAU_RUN TAU_DEPTH TAU_NAME
S=$HOME/.cache/aeon-81-shots; D=$S/demo-$1; A=$HOME/.cache/aeon-81-bin/$1/aeon; P=$D/plays
aeon() { $A --home $D/home "$@"; }
cat > $P/banner <<'X'
TOOL 1 Edit: web/settings.css
RUN mkdir -p web && printf '.settings {\n  color: var(--ink);\n  background: var(--paper);\n}\n.settings h2 {\n  letter-spacing: -.03em;\n}\n' > web/settings.css && printf 'export const theme = "auto";\n' > web/settings.js && git add -A && git commit -qm "Give the settings pages the theme"
SAY The settings pages follow the theme. Both modes checked by hand.
X
cat > $P/card-settings <<'X'
TOOL 1 Bash: aeon show 9
RUN aeon card write < "$AEON_DEMO_PLAYS/settings.card"
X
cat > $P/settings.card <<'X'
{"title": "Merge the themed settings pages?", "suggest": "Merge"}

The settings pages follow the light and dark theme like the rest of the app. Until now they stayed white.

> **I recommend merging.** Only colours change. The worker says it checked both modes by hand.

```facets
[{"facet": "ui", "level": 2, "value": "settings pages recoloured", "evidence": [{"file": "web/settings.css", "quote": "background: var(--paper);"}]},
 {"facet": "data", "level": 0}]
```
X
cat > $P/card-spinner <<'X'
RUN aeon card write < "$AEON_DEMO_PLAYS/spinner.card"
X
python3 - > $P/spinner.card <<'X'
boxes=''.join('<i></i>' for _ in range(40))
print('''{"title": "Which spinner?", "options": [{"label": "Ring"}, {"label": "Bar"}]}

A page with forty blurred, animated boxes.

```html 420 Forty animated boxes
<!doctype html><style>body{margin:0;background:#fff}i{display:inline-block;width:120px;height:80px;margin:8px;background:linear-gradient(#e95112,#36c);filter:blur(12px);animation:s 1s infinite alternate linear}@keyframes s{to{transform:translateX(60px) rotate(40deg);filter:blur(28px)}}p{opacity:0;animation:in .4s forwards;font:600 28px sans-serif}@keyframes in{to{opacity:1}}</style><p>Arrives by a fade</p>%s
```''' % boxes)
X
aeon config max_agents 6 >/dev/null
aeon queue --engine claude-code --model sonnet --effort high --repo web --title "Settings follow the theme" --brief "$(printf 'Theme the settings pages.\n\nPLAY: banner')"
sleep 14
N=$(aeon list --json 2>/dev/null | jq -r 'map(select(.title=="Settings follow the theme"))[0].id' 2>/dev/null); N=${N:-9}
aeon ask --merge --item $N "Merge the themed settings pages?"
aeon ask --repo web "Which spinner fits the app?"
sleep 8
