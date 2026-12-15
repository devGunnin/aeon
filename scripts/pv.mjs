import { open } from "./cdp.mjs";
const p = await open("http://127.0.0.1:7433/");
console.log(JSON.stringify(await p.eval(`(async()=>{ const out={}; for (const [w,h] of [[1280,853],[1280,1280],[8192,480],[480,8192]]) { const c=new OffscreenCanvas(w,h); const x=c.getContext('2d'); const d=x.createImageData(w,h); crypto.getRandomValues(d.data.subarray(0, 65536)); for(let i=65536;i<d.data.length;i+=65536){ crypto.getRandomValues(d.data.subarray(i, Math.min(i+65536,d.data.length))) } for(let i=3;i<d.data.length;i+=4) d.data[i]=255; x.putImageData(d,0,0);
  const webp=await c.convertToBlob({type:'image/webp',quality:.86}); const png=await c.convertToBlob({type:'image/png'}); out[w+'x'+h]={webp:webp.size,png:png.size}; } return out; })()`)));
await p.close();
