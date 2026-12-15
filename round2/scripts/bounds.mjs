// Finding 3: how much text the daemon takes beside an image, and on /api/chat.
import fs from "node:fs";
const [port, label] = process.argv.slice(2);
const base = `http://127.0.0.1:${port}`;
const img = fs.readFileSync(process.env.HOME + "/pr83/samples/small.png");
async function withImage(bytes, fill = "T") {
  const f = new FormData();
  f.append("text", fill.repeat(bytes));
  f.append("image", new Blob([img], { type: "image/png" }), "small.png");
  const t = performance.now();
  const r = await fetch(`${base}/api/chat/images`, { method: "POST", body: f });
  const j = await r.json().catch(() => ({}));
  return `${r.status} ${(performance.now() - t).toFixed(0)} ms ${j.error ?? (j.messages ? "stored " + j.messages[0].text.length : "")}`;
}
async function plain(bytes) {
  const r = await fetch(`${base}/api/chat`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ text: "T".repeat(bytes) }) });
  const j = await r.text();
  return `${r.status} ${j.slice(0, 80)}`;
}
console.log(label, "/api/chat/images text bytes:");
for (const n of [1_999_999, 2_000_001, 5_000_000, 40_000_000, 150_000_000]) console.log("  ", n, await withImage(n));
console.log(label, "/api/chat text bytes (JSON):");
for (const n of [2_000_000, 2_097_000, 2_100_000, 5_000_000]) console.log("  ", n, await plain(n));
