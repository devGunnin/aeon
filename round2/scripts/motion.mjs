import fs from "node:fs";
import { open } from "./cdp.mjs";
const [port, label] = process.argv.slice(2);
const lib = fs.readFileSync(process.env.HOME + "/pr83/scripts/page-lib.js", "utf8");
for (const reduced of [false, true]) {
  const p = await open(`http://127.0.0.1:${port}/#/chat`, { reduced }); await p.eval(lib);
  const r = await p.eval(`(async () => {
    const seen = new Map(); let stop = false; let max = 0;
    const sample = () => { const a = document.getAnimations(); max = Math.max(max, a.length); for (const x of a) { const k = (x.effect?.target?.tagName ?? "?") + "." + [...(x.effect?.target?.classList ?? [])].join(".") + ":" + (x.animationName ?? x.transitionProperty ?? "waapi"); seen.set(k, (seen.get(k) ?? 0) + 1); } if (!stop) requestAnimationFrame(sample); };
    requestAnimationFrame(sample);
    H.reset(); H.drop([await H.photo("a.jpg", 2000, 1500), H.bad("damaged.png"), await H.png("c.png")]); H.type("motion check"); await H.until(() => H.tiles().length === 3);
    H.send(); await H.until(() => H.reasons().includes("damaged.png")); await H.until(() => !H.sendBtn().disabled && H.field().value === "motion check"); await H.sleep(150);
    H.drop([await H.png("late.png")]); await H.sleep(500);
    document.querySelector(".refusals button").click(); await H.sleep(300);
    document.querySelector(".attachments li button").click(); await H.sleep(500);
    stop = true; await H.sleep(50); await H.clearTray();
    return { maxConcurrent: max, animated: Object.fromEntries(seen) }; })()`);
  console.log(`${label} prefers-reduced-motion=${reduced ? "reduce" : "no-preference"}:`, JSON.stringify(r));
  await p.close();
}
