#!/bin/sh
# The web app at work without a model: `scripts/demo.sh [PORT [SERVE OPTIONS]]` starts
# a throwaway Aeon with scripted agents (scripts/demo-tau). See the README.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
port=${1:-7421}
[ $# -eq 0 ] || shift
aeon=${AEON_BIN:-$root/target/debug/aeon}
[ -x "$aeon" ] || (cd "$root" && cargo build)
[ -x "$aeon" ] || { echo "demo: no aeon binary at $aeon; set AEON_BIN" >&2; exit 1; }
demo=${AEON_DEMO_DIR:-$(mktemp -d)}
mkdir -p -- "$demo"
demo=$(CDPATH= cd -- "$demo" && pwd -P)
home=$demo/home
plays=$demo/plays
entries=$(ls -A "$demo") || { echo "demo: $demo cannot be listed; give AEON_DEMO_DIR a new or empty directory" >&2; exit 1; }
[ -z "$entries" ] || { echo "demo: $demo is not empty; give AEON_DEMO_DIR a new or empty directory" >&2; exit 1; }
# Made here and new: no `git init` ever runs in a directory that was already there.
mkdir "$home" "$plays" "$demo/web" "$demo/api"
cp "$root"/scripts/demo-cards/* "$plays"
aeon() { "$aeon" --home "$home" "$@"; }

for repo in web api; do
  git init -q -b main "$demo/$repo"
  git -C "$demo/$repo" config user.name "Demo Operator"
  git -C "$demo/$repo" config user.email "operator@example.test"
  printf '# %s\n' "$repo" > "$demo/$repo/README.md"
  git -C "$demo/$repo" add README.md
  git -C "$demo/$repo" commit -q -m "initial commit"
  aeon repo add "$repo" "$demo/$repo" --base main --delivery local > /dev/null
done
aeon config max_agents 3 > /dev/null
aeon directive set "Never merge on a Friday. Ask me first when a change touches billing." > /dev/null
aeon directive set "Open pull requests as drafts until the tests pass." > /dev/null
aeon remember "web: the test suite needs Node 22; the WebAuthn mocks fail on anything older." > /dev/null
aeon remember "api: rate limits are per API key, not per IP. The operator decided this on 2 December." > /dev/null
aeon remember "The icon font is still imported by the legacy admin pages; a sprite migration has to cover them too." > /dev/null

queue() { printf 'aeon queue --engine claude-code --model sonnet --effort high --repo %s --title "%s" --brief "$(printf '"'"'%s\\n\\nPLAY: %s'"'"')" %s' "$1" "$2" "$3" "$4" "${5:-}"; }
cat > "$plays/when-passkeys" <<EOF
TEXT 1 That is three pieces of work in web and two in api. I will queue them so the independent ones run side by side.
TOOL 1 Bash: aeon queue --repo api --title "Audit log export"
RUN $(queue api "Audit log export" "Let an admin download the audit log as CSV." audit)
RUN $(queue web "Migrate icons to an SVG sprite" "Replace the icon font with one SVG sprite." icons)
TOOL 1 Bash: aeon queue --repo web --title "Passkey sign-in"
RUN $(queue web "Passkey sign-in" "Add WebAuthn passkeys beside the password form." passkeys)
RUN $(queue api "Configurable rate limits" "Read the rate limits from the config file instead of constants." limits)
TOOL 1 Bash: aeon queue --repo web --title "Session expiry banner" --after 3
RUN $(queue web "Session expiry banner" "Warn two minutes before the session ends." banner "--after 3")
RUN $(queue web "Dark mode for settings" "The settings pages ignore the theme." dark)
RUN $(queue api "API quickstart" "A ten minute quickstart in docs/." docs)
RUN $(queue web "Release notes for 2.4" "Collect the merged changes into release notes." notes "--after 2")
SAY Queued **eight items**. Three agents work at once, the rest wait their turn:~~- #1 audit log export and #4 configurable rate limits, in \`api\`~- #3 passkey sign-in, then #5 the session expiry banner on top of it~- #2 the icon sprite, #6 dark mode for settings, #7 the quickstart and #8 the release notes~~I will tell you when something ships or needs a decision.
EOF
cat > "$plays/when-going" <<EOF
TOOL 2 Bash: aeon show 3
TEXT 2 #3 has the registration ceremony working and is writing the sign-in half now; its tests pass so far.
TOOL 2 Bash: aeon list
HOLD 20
SAY #3 is about two thirds done, #4 and #6 are under way, and nothing is stuck except #8, which waits on the failed #2.
EOF
cat > "$plays/audit" <<EOF
TOOL 1 Read: src/audit/mod.rs
TOOL 1 Edit: src/audit/export.rs
RUN sh "\$AEON_DEMO_PLAYS/audit.sh"
TOOL 1 Bash: cargo test audit
TEXT 1 running 9 tests~test audit::export::quotes_fields_with_commas ... ok~test audit::export::refuses_members ... ok~test result: ok. 9 passed; 0 failed
SAY Added \`GET /audit/export.csv\` with a streaming CSV writer and a test for quoting. One year exports in 6.2 s, down from 41 s without the index.
EOF
cat > "$plays/icons" <<EOF
TOOL 1 Bash: rg -l icon-font src/
RUN sh "\$AEON_DEMO_PLAYS/icons.sh"
TEXT 1 icons: 118 KB as a font, 28 KB as a sprite
TOOL 2 Bash: npm run build
FAIL the build failed: 14 components still import the icon font
EOF
cat > "$plays/passkeys" <<EOF
TOOL 2 Read: src/auth/login.tsx
TEXT 2 The password form posts to /session. I will add the passkey ceremony beside it and keep the form as the fallback.
TOOL 2 Edit: src/auth/passkey.ts
RUN printf 'export async function registerPasskey(user: User) {\n  const options = await fetchOptions(user);\n  return navigator.credentials.create({ publicKey: options });\n}\n' > passkey.ts
TOOL 3 Bash: npm test -- auth/passkey
HOLD 900
EOF
cat > "$plays/limits" <<EOF
TOOL 2 Bash: rg RATE_LIMIT src/
TOOL 3 Read: src/config.rs
TEXT 2 Three constants in two modules. Moving them into one \`[limits]\` table with the old values as defaults.
TEXT 1 Last week 9 of 212 customers spread their traffic over several keys. A limit per plan would stop that.
HOLD 900
EOF
cat > "$plays/dark" <<EOF
TOOL 3 Read: src/settings/theme.css
TEXT 3 The settings pages hard-code their colours. Replacing them with the theme's variables.
TOOL 4 Edit: src/settings/theme.css
HOLD 900
EOF

echo "demo: http://127.0.0.1:$port (data in $demo)"
(sleep 2 && aeon chat "Add sign-in with passkeys to web, make the API rate limits configurable, and clear the small backlog while you are at it." > /dev/null) &
export AEON_DEMO_PLAYS="$plays"
exec "$aeon" --home "$home" serve --port "$port" --usage-every 0 --tau "$root/scripts/demo-tau" "$@"
