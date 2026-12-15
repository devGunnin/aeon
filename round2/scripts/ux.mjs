import fs from "node:fs";
import { open } from "./cdp.mjs";
const [port, label] = process.argv.slice(2);
const out = process.env.HOME + "/pr83/out";
const lib = fs.readFileSync(process.env.HOME + "/pr83/scripts/page-lib.js", "utf8");
// 1. text over the limit beside an image, from the composer
{
  const p = await open(`http://127.0.0.1:${port}/#/chat`); await p.eval(lib);
  const r = await p.eval(`(async () => { H.reset(); H.drop([await H.png("one.png")]); await H.until(() => H.tiles().length === 1 && !H.tiles()[0].includes("preparing"));
    H.type("x".repeat(2100000)); H.send(); await H.until(() => H.toasts.length > 0, 20000); await H.sleep(500);
    const r = { toasts: [...H.toasts], tiles: H.tiles(), fieldLen: H.field().value.length, disabled: H.sendBtn().disabled, errors: [...H.errors] }; H.type(""); await H.clearTray(); return r; })()`);
  console.log(label, "text of 2,100,000 chars beside an image:", JSON.stringify(r));
  await p.close();
}
// 2. screenshots: the held message after the hold ended and another image attached; the vanished file; the long name
for (const [w, h, scheme, tag] of [[1440, 960, "light", "1440-light"], [390, 844, "dark", "390-dark"]]) {
  const p = await open(`http://127.0.0.1:${port}/#/chat`, { w, h, scheme }); await p.eval(lib);
  await p.eval(`(async () => { H.reset(); H.drop([await H.photo("a.jpg"), H.bad("damaged.png"), await H.photo("b.jpg")]); H.type("Here are the mockups, can you compare them?"); await H.until(() => H.tiles().length === 3);
    H.send(); await H.until(() => H.reasons().includes("damaged.png")); await H.until(() => H.field().value.startsWith("Here") && !H.sendBtn().disabled); await H.sleep(300);
    H.drop([await H.png("late.png", 400, 300)]); await H.sleep(900); })()`);
  await p.shot(`${out}/held-late-${label}-${tag}.png`);
  console.log(label, tag, "held after later attach:", await p.eval(`JSON.stringify({ reason: H.reasons().slice(0, 80), tiles: H.tiles() })`));
  await p.eval(`H.clearTray()`);
  await p.eval(`(async () => { H.reset(); H.drop([new File(["%PDF-1.7"], "n".repeat(400000) + ".pdf")]); await H.until(() => H.reasons()); await H.sleep(500); })()`);
  await p.shot(`${out}/longname-${label}-${tag}.png`);
  await p.close();
}
