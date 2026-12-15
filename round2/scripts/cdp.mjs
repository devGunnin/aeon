// Own minimal CDP driver.
import fs from "node:fs";
export const PORT = process.env.CDP_PORT || 9444;
export async function open(url, { w = 1440, h = 960, scheme = "light", reduced = false, grant = false } = {}) {
  const t = await (await fetch(`http://127.0.0.1:${PORT}/json/new?about:blank`, { method: "PUT" })).json();
  const ws = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0; const pend = new Map(); const events = []; const handlers = new Map();
  ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pend.has(d.id)) { const { res, rej } = pend.get(d.id); pend.delete(d.id); d.error ? rej(new Error(JSON.stringify(d.error))) : res(d.result); } else { events.push(d); for (const f of (handlers.get(d.method) || [])) f(d.params); } };
  const send = (method, params = {}) => new Promise((res, rej) => { const i = ++id; pend.set(i, { res, rej }); ws.send(JSON.stringify({ id: i, method, params })); });
  await send("Page.enable"); await send("Runtime.enable"); await send("DOM.enable");
  await send("Emulation.setFocusEmulationEnabled", { enabled: true }); await send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: w < 600 });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }, { name: "prefers-reduced-motion", value: reduced ? "reduce" : "no-preference" }] });
  if (grant) await send("Browser.grantPermissions", { permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"], origin: new URL(url).origin }).catch((e) => console.error("grant", e.message));
  await send("Page.navigate", { url });
  for (let i = 0; i < 60; i++) { const ok = await send("Runtime.evaluate", { expression: "!!document.querySelector('textarea.composer-field')", returnByValue: true }); if (ok.result.value) break; await new Promise((r) => setTimeout(r, 250)); }
  return {
    send, events, id: t.id, on(m, f) { handlers.set(m, [...(handlers.get(m) || []), f]); },
    async eval(expr) {
      const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true, timeout: 180000 });
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || JSON.stringify(r.exceptionDetails));
      return r.result.value;
    },
    async shot(path, clip) { const r = await send("Page.captureScreenshot", { format: "png", ...(clip ? { clip: { ...clip, scale: 1 } } : {}) }); fs.writeFileSync(path, Buffer.from(r.data, "base64")); },
    sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
    async close() { ws.close(); await fetch(`http://127.0.0.1:${PORT}/json/close/${t.id}`); },
  };
}
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
