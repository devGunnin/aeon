// Finding 1: Ctrl+V with a picture on the clipboard while the image viewer (modal dialog) is open.
import fs from "node:fs";
import { open, sleep } from "./cdp.mjs";
const [port, label] = process.argv.slice(2);
const base = `http://127.0.0.1:${port}`;
const form = new FormData();
form.append("text", "viewer paste test");
form.append("image", new Blob([fs.readFileSync(process.env.HOME + "/pr83/samples/small.png")], { type: "image/png" }), "small.png");
const r = await fetch(`${base}/api/chat/images`, { method: "POST", body: form });
console.log("seed message", r.status);
const p = await open(base + "/#/chat", { grant: true });
await p.eval(`new Promise(r=>{const t=setInterval(()=>{if(document.querySelector('button.shot img[data-loaded=yes]')){clearInterval(t);r()}},100)})`);
const tray = () => p.eval(`document.querySelectorAll('.attachments li').length`);
async function ctrlV() {
  await p.eval(`(async()=>{ const c=document.createElement('canvas');c.width=40;c.height=30;c.getContext('2d').fillRect(0,0,40,30); const b=await new Promise(r=>c.toBlob(r,'image/png')); window.focus(); await navigator.clipboard.write([new ClipboardItem({'image/png':b})]); })()`);
  for (const type of ["keyDown", "keyUp"]) await p.send("Input.dispatchKeyEvent", { type, key: "v", code: "KeyV", windowsVirtualKeyCode: 86, modifiers: 2, ...(type === "keyDown" ? { commands: ["paste"] } : {}) });
  await sleep(1200);
}
console.log(label, "tray before", await tray());
await p.eval(`document.querySelector('button.shot').click()`);
await sleep(500);
console.log("viewer open (:modal):", await p.eval(`!!document.querySelector('dialog:modal')`), "active:", await p.eval(`document.activeElement.tagName+'.'+document.activeElement.className`));
await ctrlV();
console.log(label, "Ctrl+V with viewer open -> tiles in composer:", await tray());
await p.shot(`${process.env.HOME}/pr83/out/paste-${label}.png`);
await p.eval(`document.querySelector('dialog.viewer button[aria-label=Close]').click()`);
await sleep(600);
console.log("viewer gone:", await p.eval(`!document.querySelector('dialog.viewer')`));
await p.eval(`document.querySelectorAll('.attachments li button').forEach(b=>b.click())`); await sleep(500);
console.log(label, "tray cleared", await tray());
await ctrlV();
console.log(label, "Ctrl+V after closing viewer -> tiles:", await tray());
await p.close();
