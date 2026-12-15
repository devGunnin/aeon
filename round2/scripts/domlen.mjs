import { open, sleep } from "./cdp.mjs";
const p = await open(`http://127.0.0.1:${process.argv[2]}/#/chat`); await sleep(1500);
console.log("longest text node/element in transcript:", await p.eval(`Math.max(0,...[...document.querySelectorAll('.conversation *')].map(e=>e.children.length?0:e.textContent.length))`));
await p.close();
