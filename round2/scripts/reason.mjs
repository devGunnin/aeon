// Finding 2: reason of a held message vs a later attach. Gaps are measured from the moment the hold ended.
import fs from "node:fs";
import { open } from "./cdp.mjs";
const [port, label, ...gaps] = process.argv.slice(2);
const lib = fs.readFileSync(process.env.HOME + "/pr83/scripts/page-lib.js", "utf8");
const p = await open(`http://127.0.0.1:${port}/#/chat`);
await p.eval(lib);
for (const gap of gaps.map(Number)) {
  const out = await p.eval(`(async () => {
    H.reset(); const gap = ${gap};
    H.drop([await H.photo("a.jpg"), H.bad("damaged.png"), await H.photo("b.jpg")]);
    H.type("hello world"); await H.until(() => H.tiles().length === 3);
    H.t0 = performance.now(); H.mark("Send pressed"); H.send();
    await H.until(() => H.reasons().includes("damaged.png"), 20000); H.mark("reason visible");
    await H.until(() => H.field().value === "hello world" && !H.sendBtn().disabled, 20000); const heldAt = H.now(); H.mark("hold ended: text back, button enabled");
    await H.sleep(gap);
    H.mark("attach another image (gap " + gap + " ms after the hold ended, " + (H.now()) + " ms after Send)");
    H.drop([await H.png("late.png")]);
    await H.sleep(600);
    const keep = H.reasons().includes("damaged.png");
    H.mark("600 ms later: reason " + (keep ? "STILL THERE" : "GONE") + "; tiles " + H.tiles().join(","));
    const r = { keep, posts: H.posts.length, log: [...H.log], toasts: [...H.toasts], errors: [...H.errors] };
    await H.clearTray(); return r; })()`);
  console.log(`--- ${label}: attach ${gap} ms after the hold ended ---`); console.log(out.log.join("\n")); console.log("reason kept:", out.keep, "| posts:", out.posts, "| toasts:", out.toasts.length, "| errors:", out.errors.length);
}
await p.close();
