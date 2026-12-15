// A browser that only writes PNG: shrink.js is patched in flight so convertToBlob ignores the WebP request.
import fs from "node:fs";
import { open } from "./cdp.mjs";
const [port, label] = process.argv.slice(2);
const lib = fs.readFileSync(process.env.HOME + "/pr83/scripts/page-lib.js", "utf8");
const p = await open("about:blank");
let patchedOnce = 0;
await p.send("Fetch.enable", { patterns: [{ urlPattern: "*shrink.js", requestStage: "Response" }] });
p.on("Fetch.requestPaused", async ({ requestId }) => {
  const { body, base64Encoded } = await p.send("Fetch.getResponseBody", { requestId });
  const text = base64Encoded ? Buffer.from(body, "base64").toString() : body;
  const patched = "const c = OffscreenCanvas.prototype.convertToBlob; OffscreenCanvas.prototype.convertToBlob = function () { return c.call(this); };\n" + text;
  patchedOnce++;
  await p.send("Fetch.fulfillRequest", { requestId, responseCode: 200, responseHeaders: [{ name: "content-type", value: "text/javascript" }, { name: "cache-control", value: "no-store" }], body: Buffer.from(patched).toString("base64") });
});
await p.send("Page.navigate", { url: `http://127.0.0.1:${port}/#/chat` });
await p.eval(`new Promise(r=>{const t=setInterval(()=>{if(document.querySelector('textarea.composer-field')){clearInterval(t);r()}},100)})`);
await p.eval(lib);
for (const [w, h] of [[8192, 480], [1280, 1280]]) {
  const out = await p.eval(`(async () => {
    H.reset(); const c = document.createElement("canvas"); c.width = ${w}; c.height = ${h}; const x = c.getContext("2d");
    const d = x.createImageData(${w}, ${h}); for (let a = 0; a < d.data.length; a += 65536) crypto.getRandomValues(d.data.subarray(a, a + 65536)); for (let i = 3; i < d.data.length; i += 4) d.data[i] = 255; x.putImageData(d, 0, 0);
    const file = new File([await new Promise((r) => c.toBlob(r, "image/png"))], "noise-${w}x${h}.png", { type: "image/png" });
    H.drop([file]); H.type("noise"); const ready = await H.until(() => H.tiles().length === 1 && !H.tiles()[0].includes("preparing") || H.reasons(), 40000);
    const pre = { tiles: H.tiles(), reason: H.reasons() };
    H.send(); await H.until(() => H.posts.length === 1, 20000); await H.sleep(2500);
    return { source: file.size, pre, posts: H.posts, toasts: [...H.toasts], reason: H.reasons(), errors: [...H.errors] }; })()`);
  console.log(`--- ${label}: PNG-only browser (shrink.js patched ${patchedOnce}x), ${w}×${h} noise, source ${(out.source / 1e6).toFixed(1)} MB ---`);
  console.log("before Send:", JSON.stringify(out.pre), "\npreview bytes in the POST:", JSON.stringify(out.posts.map((q) => q.previews)), "| toasts:", JSON.stringify(out.toasts), "| reason:", JSON.stringify(out.reason), out.errors.length ? out.errors : "");
  await p.eval(`H.clearTray()`);
}
await p.close();
