import { spawn, execFileSync } from "node:child_process";
import { writeFileSync, rmSync, mkdirSync } from "node:fs";
const U = "/tmp/r78/ui", bin = process.argv[2], tag = process.argv[3];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const set = (f, v) => writeFileSync(`${U}/${f}`, String(v));
rmSync(`${U}/home`, { recursive: true, force: true }); rmSync(`${U}/prof`, { recursive: true, force: true }); mkdirSync(`${U}/home`);
const port = 18471;
const env = { ...process.env, PATH: `${U}/bin:/usr/bin:/bin`, HOME: process.env.HOME };
for (const k of Object.keys(env)) if (/^(TAU|AEON)_/.test(k)) delete env[k];
set("delay", 3); set("claude-state", "claude.ai");
const daemon = spawn(bin, ["--home", `${U}/home`, "serve", "--port", port, "--tau", `${U}/bin/tau`], { env, stdio: "inherit" });
const chrome = spawn("chromium", ["--headless", "--disable-gpu", "--remote-debugging-port=18472", `--user-data-dir=${U}/prof`, "--window-size=1280,900", "about:blank"], { stdio: "ignore", env: { ...env, DBUS_SESSION_BUS_ADDRESS: "unix:path=/dev/null" } });
let ws, id = 0; const wait = new Map(), puts = [], gets = []; let failEngines = false;
try {
  for (let i = 0; i < 60 && !ws; i++) { await sleep(150); try { const l = await (await fetch("http://127.0.0.1:18472/json")).json(); ws = new WebSocket(l.find((t) => t.type === "page").webSocketDebuggerUrl); await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; }); } catch { ws = null; } }
  const send = (method, params = {}) => new Promise((r, j) => { wait.set(++id, [r, j]); ws.send(JSON.stringify({ id, method, params })); });
  ws.onmessage = ({ data }) => { const m = JSON.parse(data);
    if (m.id) { const [r, j] = wait.get(m.id); m.error ? j(new Error(m.error.message)) : r(m.result); return; }
    if (m.method === "Fetch.requestPaused") { const q = m.params.request; if (q.method === "PUT") puts.push(q.postData); if (q.url.endsWith("/api/engines")) gets.push(Date.now());
      if (failEngines && q.url.endsWith("/api/engines")) send("Fetch.failRequest", { requestId: m.params.requestId, errorReason: "ConnectionRefused" }); else send("Fetch.continueRequest", { requestId: m.params.requestId }); } };
  const js = async (e) => { const r = await send("Runtime.evaluate", { expression: e, awaitPromise: true, returnByValue: true }); if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description); return r.result.value; };
  await send("Page.enable"); await send("Fetch.enable", { patterns: [{ urlPattern: "*/api/*" }] });
  const shot = async (n) => { const c = await js(`(()=>{const a=document.querySelector('.orch-trigger').getBoundingClientRect(),b=document.querySelector('.orch-panel').getBoundingClientRect();const r=b.width?b:a;const x=Math.min(a.left,r.left)-14,y=a.top-10;return{x:Math.max(0,x),y,width:Math.max(a.right,r.right)+14-Math.max(0,x),height:Math.max(a.bottom,r.bottom)+14-y}})()`); writeFileSync(`${U}/shots/${tag}-${n}.png`, Buffer.from((await send("Page.captureScreenshot", { clip: { ...c, scale: 2 } })).data, "base64")); };
  const rows = () => js(`JSON.stringify({rows:[...document.querySelectorAll('.orch-panel [data-id]')].map(r=>[r.dataset.id,r.querySelector('.orch-row small').textContent,r.querySelector('.orch-reason')?.textContent].filter(Boolean).join(' | ')),problem:document.querySelector('.orch-problem').hidden?null:document.querySelector('.orch-problem').textContent,note:[...document.querySelectorAll('.orch-note p')].map(p=>p.textContent),trigger:document.querySelector('.orch-trigger').getAttribute('aria-label'),h:Math.round(document.querySelector('.orch-panel').getBoundingClientRect().height)})`);
  const click = (s) => js(`document.querySelector(${JSON.stringify(s)}).click()`);
  const load = async (theme) => { await send("Page.navigate", { url: `http://127.0.0.1:${port}/?theme=${theme}` }); for (let i = 0; i < 80; i++) { await sleep(50); if (await js(`!!document.querySelector('.orch-trigger')?.getAttribute('aria-label')`).catch(() => 0)) return; } throw new Error("no trigger"); };
  for (let i = 0; i < 60; i++) { try { await fetch(`http://127.0.0.1:${port}/api/settings`); break; } catch { await sleep(100); } }
  for (const theme of ["light", "dark"]) {
    if (theme === "dark") await sleep(10500);
    set("delay", 3); await load(theme); await click(".orch-trigger"); await sleep(350);
    console.log(tag, theme, "pending", await rows()); await shot(`${theme}-1-pending`);
    const before = puts.length; await click('.orch-panel [data-id=codex]'); await sleep(250);
    console.log(tag, theme, "click while pending", await rows(), "PUTs", puts.slice(before)); await shot(`${theme}-2-click-while-pending`);
    if (puts.length > before) { await js(`fetch('/api/settings',{method:'PUT',headers:{'content-type':'application/json'},body:'{"orchestrator_engine":"claude-code","orchestrator_model":"opus","orchestrator_effort":"high"}'}).then(r=>r.status)`); }
    await sleep(3600); console.log(tag, theme, "settled", await rows()); await shot(`${theme}-3-settled`);
  }
  // Re-check after the login is lost: what does the panel say meanwhile?
  await click(".orch-trigger"); await sleep(10500); set("claude-state", "out"); await click(".orch-trigger"); await sleep(1200);
  console.log(tag, "re-check under way, login already lost", await rows()); await shot("dark-4-recheck-stale");
  await sleep(3000); console.log(tag, "re-check done", await rows()); await shot("dark-5-recheck-done");
  // Check fails, then switch engine
  set("claude-state", "claude.ai"); await sleep(10000); failEngines = true; set("delay", 0); await load("light"); await click(".orch-trigger"); await sleep(600);
  console.log(tag, "check failed", await rows()); await shot("light-6-check-failed");
  await js(`localStorage.removeItem('aeon.orchestrator.last')`); const n = puts.length; await click('.orch-panel [data-id=codex]'); await sleep(500);
  console.log(tag, "switch after failed check", "PUT", puts.slice(n), await rows()); await shot("light-7-switch-after-failed");
  // OAuth-token login: the status must not read Ready
  failEngines = false; set("delay", 0); set("claude-state", "oauth_token"); await sleep(10500);
  for (const theme of ["light", "dark"]) { await load(theme); await click(".orch-trigger"); await sleep(900);
    console.log(tag, theme, "oauth_token login", await rows()); await shot(`${theme}-8-oauth-token`);
    await click(".orch-trigger"); await sleep(10500); }
  console.log(tag, "engine GETs", gets.length);
} finally { daemon.kill(); chrome.kill("SIGKILL"); await sleep(400); }
process.exit(0);
