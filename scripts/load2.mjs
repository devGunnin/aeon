import { open } from "./cdp.mjs";
const p = await open(`http://127.0.0.1:7433/`);
let worst = 0, first = null; const t0 = Date.now();
for (let i = 0; i < 60; i++) { const t = Date.now(); const ok = await p.eval(`document.querySelectorAll('.said').length`); const d = Date.now() - t; worst = Math.max(worst, d); if (ok && first === null) first = Date.now() - t0; await p.sleep(250); }
console.log({ worstMainThreadBlockMs: worst, firstMessageAtMs: first });
await p.close();
