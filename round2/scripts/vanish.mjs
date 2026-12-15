// Finding: a file deleted or written to between attaching it from disk and Send.
import fs from "node:fs";
import { open } from "./cdp.mjs";
const [port, label] = process.argv.slice(2);
const dir = `${process.env.HOME}/pr83/samples/disk-${label}`; fs.rmSync(dir, { recursive: true, force: true }); fs.mkdirSync(dir, { recursive: true });
const lib = fs.readFileSync(process.env.HOME + "/pr83/scripts/page-lib.js", "utf8");
const p = await open(`http://127.0.0.1:${port}/#/chat`);
await p.eval(lib);
async function pick(paths) {
  const { root } = await p.send("DOM.getDocument", { depth: 1 });
  const { nodeId } = await p.send("DOM.querySelector", { nodeId: root.nodeId, selector: ".attach input[type=file]" });
  await p.send("DOM.setFileInputFiles", { files: paths, nodeId });
}
for (const mode of (process.env.MODES || "deleted,appended").split(",")) {
  const gone = `${dir}/mockup-${mode}.png`, kept = `${dir}/kept-${mode}.png`;
  fs.copyFileSync(process.env.HOME + "/pr83/samples/b.png", gone); fs.copyFileSync(process.env.HOME + "/pr83/samples/small.png", kept);
  await p.eval(`H.reset(); H.type("look at these")`);
  await pick([gone, kept]);
  await p.eval(`H.until(() => H.tiles().length === 2 && H.tiles().every((t) => !t.includes("preparing")))`);
  if (mode === "deleted") fs.unlinkSync(gone); else if (mode === "appended") fs.appendFileSync(gone, Buffer.from([0])); else if (mode === "truncated") fs.truncateSync(gone, 1000); else if (mode === "touched") { const t = new Date(); fs.utimesSync(gone, t, new Date(t.getTime() + 5000)); } else fs.writeFileSync(gone, fs.readFileSync(process.env.HOME + "/pr83/samples/small.png"));
  const out = await p.eval(`(async () => {
    H.mark("file ${mode} on disk; Send #1"); H.send();
    await H.until(() => (!H.sendBtn().disabled && H.field().value === "look at these") || H.tiles().length === 0, 15000); await H.sleep(300);
    H.mark("after Send #1: posts " + H.posts.length + " toasts " + JSON.stringify(H.toasts) + " reason " + JSON.stringify(H.reasons()) + " tiles " + JSON.stringify(H.tiles()) + " field " + JSON.stringify(H.field().value));
    H.send();
    await H.until(() => H.posts.length >= 1 || H.toasts.length > 1, 8000); await H.sleep(900);
    H.mark("after Send #2: posts " + JSON.stringify(H.posts.map((q) => q.images)) + " toasts " + JSON.stringify(H.toasts) + " tiles " + JSON.stringify(H.tiles()));
    const r = { log: [...H.log], errors: [...H.errors] }; await H.clearTray(); return r; })()`);
  console.log(`--- ${label}: file ${mode} between attach and Send ---`); console.log(out.log.join("\n")); if (out.errors.length) console.log("ERRORS", out.errors);
}
await p.close();
