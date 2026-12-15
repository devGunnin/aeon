import fs from "node:fs";
import { open } from "./cdp.mjs";
const lib = fs.readFileSync(new URL("./lib.js", import.meta.url), "utf8");
const p = await open(`http://127.0.0.1:7433/`);
await p.eval(lib);
const clean = `document.querySelectorAll('.attachments li').forEach(l=>{l.inert=false;l.querySelector('button').click()}); document.querySelector('.refusals button')?.click(); T.field().value=''; T.field().dispatchEvent(new Event('input')); T.hold=0;`;
// S3: second attach is bad and arrives while the first message waits on a large image
await p.eval("T.reset()");
await p.eval(`(async()=>{ T.big = await T.ok('big.png', 9000, 7000); T.field().value='first'; T.field().dispatchEvent(new Event('input')); T.drop([T.big]); await T.sleep(5); T.send(); await T.sleep(30); T.drop([T.bad('late-bad.png')]); })()`);
await p.sleep(9000);
console.log("S3 bad second attach while first waits:", JSON.stringify(await p.eval("T.snap()")));
await p.eval(clean); await p.sleep(500);
// 8 images in flight, 9th attached while the POST is in flight
await p.eval("T.reset(); T.hold = 3000");
await p.eval(`(async()=>{ T.drop(await Promise.all(Array.from({length:8},(_,i)=>T.ok('e'+i+'.png',60,60)))); await T.sleep(1500); T.field().value='eight'; T.field().dispatchEvent(new Event('input')); T.send(); await T.sleep(500); T.drop([await T.ok('ninth.png',60,60)]); })()`);
await p.sleep(5000);
console.log("S4 ninth image while eight are in flight:", JSON.stringify(await p.eval("T.snap()")));
await p.close();
