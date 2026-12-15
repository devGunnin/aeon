import fs from "node:fs";
import { open } from "./cdp.mjs";
const port = process.argv[2] || 7431;
const lib = fs.readFileSync(new URL("./lib.js", import.meta.url), "utf8");
const p = await open(`http://127.0.0.1:${port}/`);
await p.eval(lib);
await p.eval(`(async()=>{ T.big = await T.ok('c.png', 9000, 7000); T.small = await T.ok('a.png', 200,150); console.log(T.big.size) })()`);
for (const gap of [10, 40, 80, 150, 300, 600]) {
  await p.eval("T.reset()");
  await p.eval(`(async()=>{ T.drop([T.small, T.bad('bad.png'), T.big]); await T.sleep(5); T.send(); await T.sleep(${gap}); T.drop([await T.ok('d.png')]); })()`);
  for (let i=0;i<120;i++){ await p.sleep(500); if (await p.eval(`T.posts.length>0 || (T.refusalText() && !T.tray().some(x=>x.includes('inert')))`)) break; } await p.sleep(500);
  const s = await p.eval("T.snap()");
  console.log(`gap=${gap}`, JSON.stringify({ posts: s.posts.map(x=>x.images), refusal: s.refusal.slice(0,60), log: s.tray, toasts: s.toasts, errors: s.errors }));
  await p.eval(`document.querySelectorAll('.attachments li button').forEach(b=>{b.closest('li').inert=false;b.click()}); T.field().value=''; document.querySelector('.refusals button')?.click()`);
  for (let i=0;i<120;i++){ if (await p.eval(`!T.form().querySelector('.send') || T.tray().every(x=>!x.includes('inert'))`)) break; await p.sleep(500);} await p.sleep(500);
}
await p.close();
