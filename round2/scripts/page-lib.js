(() => {
  if (window.H) return;
  const H = window.H = { log: [], posts: [], toasts: [], errors: [], t0: 0 };
  const now = () => Math.round(performance.now() - H.t0);
  H.now = now;
  H.mark = (what) => H.log.push(`${String(now()).padStart(6)} ms  ${what}`);
  window.addEventListener("unhandledrejection", (e) => H.errors.push("rejection: " + (e.reason?.message || e.reason)));
  window.addEventListener("error", (e) => H.errors.push("error: " + e.message));
  const real = window.fetch;
  H.delay = 0; H.fail = null;
  window.fetch = async (url, opts) => {
    if (String(url).includes("/api/chat/images") && opts?.method === "POST") {
      const f = opts.body;
      H.posts.push({ t: now(), text: f.get("text")?.length > 100 ? `[${f.get("text").length} chars]` : f.get("text"), images: f.getAll("image").map((i) => i.name), previews: f.getAll("preview").map((p) => p.size) });
      H.mark(`POST ${f.getAll("image").length} images`);
      if (H.delay) await new Promise((r) => setTimeout(r, H.delay));
      if (H.fail) { const how = H.fail; H.fail = null; if (how === "network") throw new TypeError("Failed to fetch"); }
    }
    return real(url, opts);
  };
  const toasts = document.getElementById("toasts");
  if (toasts) new MutationObserver((ms) => { for (const m of ms) for (const n of m.addedNodes) if (n.classList?.contains("toast")) { H.toasts.push(n.textContent); H.mark("TOAST " + n.textContent.slice(0, 120)); } }).observe(toasts, { childList: true });
  const refusals = () => document.querySelector(".refusals");
  const watch = () => { const r = refusals(); if (!r) return setTimeout(watch, 100);
    new MutationObserver(() => H.mark(r.hidden ? "reason box HIDDEN" : `reason box shown: ${r.textContent.slice(0, 90)}`)).observe(r, { childList: true, subtree: true, attributes: true, attributeFilter: ["hidden"] }); };
  watch();
  H.photo = async (name, w = 4000, h = 3000) => { const c = document.createElement("canvas"); c.width = w; c.height = h; const x = c.getContext("2d");
    for (let i = 0; i < 60; i++) { x.fillStyle = `hsl(${(i * 47) % 360} 70% 50%)`; x.fillRect(Math.random() * w, Math.random() * h, w / 4, h / 4); }
    return new File([await new Promise((r) => c.toBlob(r, "image/jpeg", 0.9))], name, { type: "image/jpeg" }); };
  H.png = async (name, w = 200, h = 150) => { const c = document.createElement("canvas"); c.width = w; c.height = h; const x = c.getContext("2d");
    for (let i = 0; i < 40; i++) { x.fillStyle = `hsl(${(i * 47 + w) % 360} 70% 50%)`; x.fillRect(Math.random() * w, Math.random() * h, w / 4, h / 4); }
    return new File([await new Promise((r) => c.toBlob(r, "image/png"))], name, { type: "image/png" }); };
  H.bad = (name) => new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10, ...Array(300).fill(7)])], name, { type: "image/png" });
  H.drop = (files) => { const dt = new DataTransfer(); files.forEach((f) => dt.items.add(f));
    document.querySelector(".conversation").dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true })); };
  H.field = () => document.querySelector("textarea.composer-field");
  H.form = () => document.querySelector("form.composer");
  H.sendBtn = () => document.querySelector("form.composer button.send");
  H.type = (v) => { const f = H.field(); f.value = v; f.dispatchEvent(new Event("input", { bubbles: true })); };
  H.send = () => H.form().requestSubmit();
  H.tiles = () => [...document.querySelectorAll(".attachments li")].map((l) => l.title + (l.inert ? "(inert)" : "") + (l.querySelector("canvas") ? "" : "(preparing)"));
  H.reasons = () => { const r = refusals(); return r.hidden ? "" : r.textContent; };
  H.until = async (fn, ms = 30000) => { const t = performance.now(); while (performance.now() - t < ms) { if (await fn()) return true; await new Promise((r) => setTimeout(r, 5)); } return false; };
  H.sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  H.reset = () => { H.log.length = 0; H.posts.length = 0; H.toasts.length = 0; H.errors.length = 0; H.t0 = performance.now(); };
  H.clearTray = async () => { H.field().value = ""; document.querySelectorAll(".attachments li:not([inert]) button").forEach((b) => b.click()); document.querySelector(".refusals button")?.click(); await H.sleep(400); };
})();
