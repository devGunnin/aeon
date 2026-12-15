import fs from "node:fs";
import { open } from "./cdp.mjs";
const port = process.argv[2] || 7433;
const lib = fs.readFileSync(new URL("./lib.js", import.meta.url), "utf8");
const p = await open(`http://127.0.0.1:${port}/`);
await p.eval(lib);
await p.eval(`window.LT=[]; new PerformanceObserver(l=>l.getEntries().forEach(e=>LT.push(Math.round(e.duration)))).observe({entryTypes:['longtask']})`);
const cases = {
  "ok image, 5 KB name": `new File([await T.ok('x')], 'A'.repeat(5000)+'.png', {type:'image/png'})`,
  "ok image, 400 KB name": `new File([await T.ok('x')], 'A'.repeat(400000)+'.png', {type:'image/png'})`,
  "pdf, 400 KB name": `new File(['%PDF'], 'B'.repeat(400000)+'.pdf')`,
  "pdf, 400 KB name with spaces": `new File(['%PDF'], 'word '.repeat(80000)+'.pdf')`,
  "ok image, 3 MB name": `new File([await T.ok('x')], 'C'.repeat(3000000)+'.png', {type:'image/png'})`,
  "3 pdfs, 400 KB names each": `[0,1,2].map(i=>new File(['%PDF'], String(i).repeat(400000)+'.pdf'))`,
};
for (const [label, expr] of Object.entries(cases)) {
  await p.eval(`document.querySelectorAll('.attachments li button').forEach(b=>b.click()); document.querySelector('.refusals button')?.click(); T.reset(); LT.length=0`);
  await p.sleep(500);
  const r = await p.eval(`(async()=>{ const f=await (async()=>${expr})(); const fs=[].concat(f); const t=performance.now(); T.drop(fs);
    await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))); const t1=performance.now(); await T.sleep(1500);
    const rf=document.querySelector('.refusals'); const sh=document.documentElement; 
    return {dropToFrameMs: Math.round(t1-t), refusalChars: rf.hidden?0:rf.textContent.length, trayTitle: document.querySelector('.attachments li')?.title.length||0, hScroll: sh.scrollWidth>sh.clientWidth, refusalBox: rf.hidden?null:[Math.round(rf.getBoundingClientRect().width), Math.round(rf.getBoundingClientRect().height)] } })()`);
  const lt = await p.eval(`LT.slice()`);
  console.log(label.padEnd(32), JSON.stringify(r), "longtasks(ms):", JSON.stringify(lt));
  if (label.startsWith("pdf, 400 KB name with")) await p.shot("/home/mengsig/scratch/r83/s/longname.png");
}
await p.close();
