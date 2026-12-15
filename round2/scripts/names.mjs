import fs from "node:fs";
import { open } from "./cdp.mjs";
const [port, label] = process.argv.slice(2);
const lib = fs.readFileSync(process.env.HOME + "/pr83/scripts/page-lib.js", "utf8");
const p = await open("about:blank");
await p.send("Page.addScriptToEvaluateOnNewDocument", { source: `window.__lt=[];new PerformanceObserver(l=>{for(const e of l.getEntries())window.__lt.push(Math.round(e.duration))}).observe({type:"longtask",buffered:true});` });
await p.send("Page.navigate", { url: `http://127.0.0.1:${port}/#/chat` });
await p.eval(`new Promise(r=>{const t=setInterval(()=>{if(document.querySelector('textarea.composer-field')){clearInterval(t);r()}},100)})`);
await p.eval(lib);
const geo = `(() => { const r = document.querySelector(".refusals"), f = document.querySelector("textarea.composer-field"); const rb = r.getBoundingClientRect(), fb = f.getBoundingClientRect();
  return { reasonHeightPx: Math.round(rb.height), textChars: r.textContent.length, fieldInViewport: fb.top >= 0 && fb.bottom <= innerHeight, docHeight: document.documentElement.scrollHeight }; })()`;
for (const [name, n] of [["1 refused PDF, 400,000-char name", 1], ["3 refused PDFs, 400,000-char names", 3]]) {
  const out = await p.eval(`(async () => { H.reset(); window.__lt.length = 0; const long = "n".repeat(400000) + ".pdf";
    H.drop(Array.from({ length: ${n} }, () => new File(["%PDF-1.7"], long))); await H.until(() => H.reasons()); await H.sleep(800);
    const g = ${geo}; g.longTasksMs = [...window.__lt]; g.text = H.reasons().slice(0, 140) + " ... " + H.reasons().slice(-60); document.querySelector(".refusals button").click(); await H.sleep(300); return g; })()`);
  console.log(`${label} | ${name}:`, JSON.stringify(out));
}
await p.shot(`${process.env.HOME}/pr83/out/longname-${label}.png`).catch(() => {});
const out2 = await p.eval(`(async () => { H.reset(); window.__lt.length = 0; const long = "m".repeat(400000) + ".png";
  H.drop([new File([new Uint8Array([0x89,0x50,0x4e,0x47,13,10,26,10,...Array(300).fill(7)])], long, { type: "image/png" })]); await H.until(() => H.reasons()); await H.sleep(800);
  const g = ${geo}; g.longTasksMs = [...window.__lt]; document.querySelector(".refusals button").click(); await H.sleep(300); return g; })()`);
console.log(`${label} | damaged image, 400,000-char name:`, JSON.stringify(out2));
// Untrusted strings as text only: names with markup, and what the page does with them.
const hostile = ['<img src=x onerror="window.__xss=1">.pdf', '"><svg onload="window.__xss=2">.pdf', "<script>window.__xss=3</script>.txt", "a‮gnp.exe.pdf", "x`${window.__xss=4}`.pdf"];
const out3 = await p.eval(`(async () => { H.reset(); window.__xss = undefined; const hostile = ${JSON.stringify(hostile)};
  H.drop(hostile.map((n) => new File(["%PDF-1.7"], n))); await H.until(() => H.reasons()); await H.sleep(500);
  const box = document.querySelector(".refusals"); const kids = box.querySelectorAll("*:not(p):not(div):not(button):not(svg):not(path):not(use):not(g)");
  const r = { text: H.reasons().slice(0, 300), extraElements: [...kids].map((e) => e.tagName), imgs: box.querySelectorAll("img,script,iframe").length, xss: window.__xss ?? null };
  // an accepted picture with a hostile name: tray tile, then the transcript after sending
  const png = await H.png('<img src=x onerror="window.__xss=5">.png'); H.drop([png]); H.type("hostile name"); await H.until(() => H.tiles().length === 1 && !H.tiles()[0].includes("preparing"), 20000);
  r.tile = { title: document.querySelector(".attachments li").title, aria: document.querySelector(".attachments li button").getAttribute("aria-label"), html: document.querySelector(".attachments li").innerHTML.slice(0, 160).replace(/<canvas[^>]*>/, "<canvas>") };
  H.send(); await H.until(() => H.posts.length === 1, 10000); await H.sleep(2500);
  r.sent = { imgsWithOnerror: document.querySelectorAll("[onerror],[onload]").length, alt: [...document.querySelectorAll(".conversation img")].map((i) => i.alt).slice(-1), shotAria: [...document.querySelectorAll("button.shot")].map((b) => b.getAttribute("aria-label")).slice(-1), xss: window.__xss ?? null };
  return r; })()`);
console.log(`${label} | hostile names:`, JSON.stringify(out3, null, 1));
await p.close();
