import fs from "node:fs";
import { open } from "./cdp.mjs";
const lib = fs.readFileSync(new URL("./lib.js", import.meta.url), "utf8");
const mode0 = process.argv[2];
const p = await open(`http://127.0.0.1:7433/`);
await p.eval(lib);
const b64 = await p.eval(`(async()=>{ const b=await T.ok('x',600,400); const u=new Uint8Array(await b.arrayBuffer()); let s=''; for(let i=0;i<u.length;i+=8192) s+=String.fromCharCode(...u.subarray(i,i+8192)); return btoa(s); })()`);
const attach = async (path) => {
  const { root } = await p.send("DOM.getDocument", {});
  const { nodeId } = await p.send("DOM.querySelector", { nodeId: root.nodeId, selector: "input[type=file]" });
  await p.send("DOM.setFileInputFiles", { files: [path], nodeId });
  for (let i = 0; i < 40; i++) { if ((await p.eval(`T.tray().length`)) > 0) break; await p.sleep(250); } await p.sleep(1500);
};
for (const mode of [mode0]) {
  const path = "/home/mengsig/scratch/r83/files/photo.png";
  fs.writeFileSync(path, Buffer.from(b64, "base64"));
  await p.eval("T.reset(); document.querySelectorAll('.attachments li').forEach(l=>{l.inert=false;l.querySelector('button').click()})"); await p.sleep(400);
  await attach(path);
  console.log(mode, "attached:", JSON.stringify(await p.eval("T.tray()")));
  if (mode === "deleted") fs.unlinkSync(path);
  if (mode === "modified") { await new Promise(r => setTimeout(r, 50)); fs.appendFileSync(path, Buffer.from([0])); }
  await p.eval(`T.field().value='go'; T.field().dispatchEvent(new Event('input')); T.send()`); await p.sleep(2500);
  const s = JSON.parse(await p.eval("JSON.stringify(T.snap())"));
  console.log(mode, "=>", JSON.stringify({ posts: s.posts.length, toasts: s.toasts, tray: s.tray, field: s.field, refusal: s.refusal, errors: s.errors }));
  // second try
  await p.eval("T.reset(); T.send()"); await p.sleep(2000);
  const s2 = JSON.parse(await p.eval("JSON.stringify(T.snap())"));
  console.log(mode, "retry =>", JSON.stringify({ posts: s2.posts.length, toasts: s2.toasts, tray: s2.tray, field: s2.field }));
}
await p.close();
