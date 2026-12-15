import fs from "node:fs";
import { open } from "./cdp.mjs";
const port = process.argv[2] || 7433;
const lib = fs.readFileSync(new URL("./lib.js", import.meta.url), "utf8");
const p = await open(`http://127.0.0.1:${port}/`);
await p.eval(lib);
await p.eval(`(async()=>{ T.good = await T.ok('good.png', 300, 200); T.second = await T.ok('second.png', 300, 200);
  const c=document.createElement('canvas'); c.width=11000; c.height=11000; T.mp = await new Promise(r=>c.toBlob(r,'image/png')); })()`);
console.log("121MP png bytes", await p.eval("T.mp.size"));
const cases = {
  "type (pdf)": `[T.pdf('notes.pdf')]`,
  "size (21 MB)": `[T.huge('big.png')]`,
  "damaged": `[T.bad('cut.png')]`,
  "121 MP (worker)": `[new File([T.mp],'pano.png',{type:'image/png'})]`,
  "9 images (count)": `await Promise.all(Array.from({length:9},(_,i)=>T.ok('n'+i+'.png',60,60)))`,
  "folder-like unreadable": `[(()=>{const f=new File(['x'],'dir'); return f})()]`,
};
const clean = `document.querySelectorAll('.attachments li').forEach(l=>{l.inert=false;l.querySelector('button').click()}); document.querySelector('.refusals button')?.click(); T.field().value=''; T.field().dispatchEvent(new Event('input'));`;
for (const [label, expr] of Object.entries(cases)) for (const mode of ["no second attach", "second attach in flight"]) {
  await p.eval(clean); await p.sleep(500); await p.eval("T.reset()");
  await p.eval(`(async()=>{ const fs=${expr}; T.field().value='msg'; T.field().dispatchEvent(new Event('input')); T.drop([T.good, ...fs]); await T.sleep(2); T.send(); ${mode.startsWith("second") ? "await T.sleep(15); T.drop([T.second]);" : ""} })()`);
  await p.sleep(label.startsWith("121") ? 9000 : 3500);
  const s = await p.eval("T.snap()");
  console.log(label.padEnd(26), mode.padEnd(24), "posts:", JSON.stringify(s.posts.map(x => x.images)), "| reason:", JSON.stringify(s.refusal.slice(0, 110)), "| field:", s.field, "| tray:", JSON.stringify(s.tray), s.toasts, s.errors);
}
await p.close();
