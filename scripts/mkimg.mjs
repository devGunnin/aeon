import fs from "node:fs";
import { open } from "./cdp.mjs";
const p = await open("http://127.0.0.1:7433/");
const words = ["orchid","magnet","pelican","quartz","lantern","walrus","ember","cobalt","thimble","saffron","glacier","bramble","cipher","velvet","anvil","tundra"];
const out = {};
for (const [name, w, h, noise, q] of [["small", 900, 500, 0, .9], ["mid", 1400, 900, 60, .92], ["large", 2400, 1600, 1500, .95]]) {
  const pick = Array.from({ length: 3 }, () => words[Math.floor(Math.random() * words.length)]).join(" ");
  const code = Array.from({ length: 6 }, () => "0123456789ABCDEF"[Math.floor(Math.random() * 16)]).join("");
  const b64 = await p.eval(`(async()=>{ const c=document.createElement('canvas'); c.width=${w}; c.height=${h}; const x=c.getContext('2d'); x.fillStyle='#fff'; x.fillRect(0,0,${w},${h});
    for(let i=0;i<${noise};i++){x.fillStyle='hsl('+(Math.random()*360)+' 60% 70%)'; x.fillRect(Math.random()*${w},Math.random()*${h},Math.random()*90,Math.random()*90)}
    x.fillStyle='#000'; x.font='bold ${Math.round(h / 9)}px sans-serif'; x.fillText(${JSON.stringify(pick)}, 40, ${Math.round(h / 3)}); x.fillText(${JSON.stringify(code)}, 40, ${Math.round(h * 0.7)});
    const b=await new Promise(r=>c.toBlob(r,'image/jpeg',${q})); const u=new Uint8Array(await b.arrayBuffer()); let s=''; for(let i=0;i<u.length;i+=8192) s+=String.fromCharCode(...u.subarray(i,i+8192)); return btoa(s); })()`);
  fs.writeFileSync(`/home/mengsig/scratch/r83/cc/${name}.jpg`, Buffer.from(b64, "base64"));
  out[name] = { pick, code };
}
fs.writeFileSync("/home/mengsig/scratch/r83/cc/truth.json", JSON.stringify(out));
await p.close();
