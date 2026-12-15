// Time the main thread when the chat opens. Long tasks (>50 ms) recorded from before any script runs.
import { open } from "./cdp.mjs";
const [port, label] = process.argv.slice(2);
const t = await (await fetch(`http://127.0.0.1:9444/json/new?about:blank`, { method: "PUT" })).json();
const p0 = await open(`http://127.0.0.1:${port}/#/chat`); // warm: not measured
await p0.close();
const q = await open("about:blank");
await q.send("Page.addScriptToEvaluateOnNewDocument", { source: `window.__lt=[];new PerformanceObserver(l=>{for(const e of l.getEntries())window.__lt.push([Math.round(e.startTime),Math.round(e.duration)])}).observe({type:"longtask",buffered:true});` });
const t0 = Date.now();
await q.send("Page.navigate", { url: `http://127.0.0.1:${port}/#/chat` });
// poll through the protocol until the page answers again
let visible = null;
for (let i = 0; i < 600; i++) {
  const r = await q.send("Runtime.evaluate", { expression: "document.querySelectorAll('.message, [class*=bubble]').length + ':' + !!document.querySelector('textarea.composer-field')", returnByValue: true }).catch(() => null);
  if (r?.result?.value?.endsWith("true") && visible === null) visible = Date.now() - t0;
  if (visible !== null && Date.now() - t0 > visible + 1500) break;
  await new Promise((r) => setTimeout(r, 100));
}
const lt = await q.eval("window.__lt");
console.log(label, "field present after", visible, "ms; long tasks [start,duration] ms:", JSON.stringify(lt), "total", lt.reduce((a, b) => a + b[1], 0), "ms");
await q.close();
