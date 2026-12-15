# What the demo's worker leaves behind when "Migrate icons to an SVG sprite" fails its build.
set -eu
mkdir -p src/icons
printf '<svg xmlns="http://www.w3.org/2000/svg">\n' > src/icons/sprite.svg
for name in add back bell check close cog download edit eye filter home key lock mail menu more next search share star trash user; do
  printf '  <symbol id="%s" viewBox="0 0 24 24"><use href="%s.svg#i"/></symbol>\n' "$name" "$name" >> src/icons/sprite.svg
done
printf '</svg>\n' >> src/icons/sprite.svg
cat > src/icons/Icon.tsx <<'EOF'
export function Icon({ name, size = 18 }: { name: IconName; size?: number }) {
  return (
    <svg width={size} height={size} aria-hidden="true">
      <use href={`/icons/sprite.svg#${name}`} />
    </svg>
  );
}
EOF
cat > package.json <<'EOF'
{
  "name": "web",
  "dependencies": {
    "react": "19.1.0"
  }
}
EOF
git add .
git commit -q -m "feat: draw icons from one sprite"
# The same page with the font and with the sprite, for whoever has to decide about it.
cp "$AEON_DEMO_PLAYS"/before-*.web? "$AEON_DEMO_PLAYS"/after-*.web? .aeon/assets/
