import fs from "node:fs";
const [port, route, bytes] = process.argv.slice(2);
const base = `http://127.0.0.1:${port}`;
// Lines of 80 characters of ordinary words, so layout is realistic and not one unbroken token.
const line = "the quick brown fox jumps over the lazy dog and keeps running until night falls\r\n";
const text = line.repeat(Math.ceil(bytes / line.length)).slice(0, bytes);
let r;
if (route === "images") { const f = new FormData(); f.append("text", text); f.append("image", new Blob([fs.readFileSync(process.env.HOME + "/pr83/samples/small.png")], { type: "image/png" }), "small.png"); r = await fetch(`${base}/api/chat/images`, { method: "POST", body: f }); }
else r = await fetch(`${base}/api/chat`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ text }) });
console.log("post", route, bytes, "->", r.status, (await r.text()).slice(0, 90).replace(/\s+/g, " "));
