// Minimal CDP driver: one page per call to open().
import fs from "node:fs";
export async function open(url, { w = 1440, h = 960, scheme = "light", reduced = false, base = "http://127.0.0.1:9333" } = {}) {
  const t = await (await fetch(`${base}/json/new?about:blank`, { method: "PUT" })).json();
  const ws = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0; const pend = new Map(); const events = [];
  ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pend.has(d.id)) { const { res, rej } = pend.get(d.id); pend.delete(d.id); d.error ? rej(new Error(JSON.stringify(d.error))) : res(d.result); } else events.push(d); };
  const send = (method, params = {}) => new Promise((res, rej) => { const i = ++id; pend.set(i, { res, rej }); ws.send(JSON.stringify({ id: i, method, params })); });
  await send("Page.enable"); await send("Runtime.enable");
  await send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: w < 600 });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }, { name: "prefers-reduced-motion", value: reduced ? "reduce" : "no-preference" }] });
  await send("Page.navigate", { url });
  for (let i = 0; i < 40; i++) { const ok = await send("Runtime.evaluate", { expression: "!!document.querySelector(\"textarea.composer-field\")", returnByValue: true }); if (ok.result.value) break; await new Promise((r) => setTimeout(r, 250)); }
  const page = {
    send, events,
    async eval(expr) {
      const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true, timeout: 120000 });
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || JSON.stringify(r.exceptionDetails));
      return r.result.value;
    },
    async shot(path) { const r = await send("Page.captureScreenshot", { format: "png" }); fs.writeFileSync(path, Buffer.from(r.data, "base64")); },
    sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
    async close() { ws.close(); await fetch(`${base}/json/close/${t.id}`); },
  };
  return page;
}
