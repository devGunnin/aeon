import fs from "node:fs";
import { open } from "./cdp.mjs";
const [port, label] = process.argv.slice(2);
const lib = fs.readFileSync(process.env.HOME + "/pr83/scripts/page-lib.js", "utf8");
const p = await open(`http://127.0.0.1:${port}/#/chat`);
await p.eval(lib);
for (const mode of ["success", "network-failure"]) {
  const out = await p.eval(`(async () => {
    H.reset(); H.delay = 2500; H.fail = ${mode === "network-failure" ? '"network"' : "null"};
    const eight = []; for (let i = 1; i <= 8; i++) eight.push(await H.png("img" + i + ".png", 120 + i, 90));
    H.drop(eight); H.type("eight"); await H.until(() => H.tiles().filter((t) => !t.includes("preparing")).length === 8);
    H.send(); await H.until(() => H.posts.length === 1);
    H.mark("8 on their way; attach a ninth");
    H.drop([await H.png("ninth.png")]); await H.sleep(500);
    const during = { tiles: H.tiles().length, notInert: H.tiles().filter((t) => !t.includes("(inert)")), reason: H.reasons() };
    H.mark("500 ms later: tray " + during.tiles + " tiles, waiting " + JSON.stringify(during.notInert) + ", reason: " + JSON.stringify(during.reason));
    await H.until(() => !H.sendBtn().disabled || H.tiles().length === 1, 15000); await H.sleep(300);
    H.mark("send ended: tray " + JSON.stringify(H.tiles().length) + " " + (H.tiles().length < 9 ? H.tiles() : "(nine)") + "; toasts " + JSON.stringify(H.toasts));
    let second = null;
    if (H.tiles().length === 9) {
      H.delay = 0; H.send(); await H.sleep(900);
      H.mark("Send again with nine: posts " + H.posts.length + ", reason: " + JSON.stringify(H.reasons()));
      const first = document.querySelector(".attachments li:not([inert]) button"); first.click(); await H.sleep(400);
      H.send(); await H.until(() => H.posts.length === 2, 8000); await H.sleep(500);
      H.mark("after removing one and sending: posts " + H.posts.map((q) => q.images.length) + " reason " + JSON.stringify(H.reasons()));
    } else if (H.tiles().length === 1) { H.delay = 0; H.send(); await H.until(() => H.posts.length === 2, 8000); await H.sleep(500); H.mark("ninth sent as its own message: posts " + H.posts.map((q) => q.images.join("+"))); }
    const r = { log: [...H.log], errors: [...H.errors] }; H.delay = 0; H.fail = null; await H.clearTray(); return r; })()`);
  console.log(`--- ${label}: ninth attached while eight are on their way; the eight then ${mode} ---`); console.log(out.log.join("\n")); if (out.errors.length) console.log("ERRORS", out.errors);
}
await p.close();
