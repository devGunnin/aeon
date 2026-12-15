(() => {
  if (window.T) return;
  const T = window.T = { posts: [], toasts: [], errors: [], refusalLog: [] };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  T.sleep = sleep;
  window.addEventListener("unhandledrejection", (e) => T.errors.push("rejection: " + (e.reason?.message || e.reason)));
  window.addEventListener("error", (e) => T.errors.push("error: " + e.message));
  const of = window.fetch;
  T.hold = 0; // ms to delay the POST
  window.fetch = async (url, opts) => {
    if (String(url).includes("/api/chat/images") && opts?.method === "POST") {
      const f = opts.body; const imgs = f.getAll("image"); const pv = f.getAll("preview");
      T.posts.push({ t: performance.now(), text: f.get("text"), images: imgs.map((i) => i.name), previews: pv.map((p) => p.size) });
      if (T.hold) await sleep(T.hold);
    }
    return of(url, opts);
  };
  new MutationObserver((ms) => { for (const m of ms) for (const n of m.addedNodes) if (n.classList?.contains("toast")) T.toasts.push(n.textContent); })
    .observe(document.getElementById("toasts"), { childList: true });
  const watchRefusals = () => {
    const r = document.querySelector(".refusals div[role=alert]"); if (!r) return setTimeout(watchRefusals, 100);
    new MutationObserver(() => { if (r.textContent) T.refusalLog.push(r.textContent); }).observe(r, { childList: true, subtree: true, characterData: true });
  };
  watchRefusals();
  const png = (w, h, colour = "#3a7") => new Promise((res) => { const c = document.createElement("canvas"); c.width = w; c.height = h; const x = c.getContext("2d");
    for (let i = 0; i < 40; i++) { x.fillStyle = `hsl(${(i * 47 + w) % 360} 70% 50%)`; x.fillRect(Math.random() * w, Math.random() * h, w / 4, h / 4); }
    c.toBlob(res, "image/png"); });
  T.ok = async (name, w = 200, h = 150) => new File([await png(w, h)], name, { type: "image/png" });
  T.bad = (name) => new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10, ...Array(300).fill(7)])], name, { type: "image/png" });
  T.pdf = (name) => new File(["%PDF-1.4 hi"], name, { type: "application/pdf" });
  T.huge = (name, bytes = 21e6) => { const a = new Uint8Array(bytes); a.set([0x89, 0x50, 0x4e, 0x47]); return new File([a], name, { type: "image/png" }); };
  T.drop = (files) => { const dt = new DataTransfer(); files.forEach((f) => dt.items.add(f));
    document.querySelector(".conversation").dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true })); };
  T.field = () => document.querySelector("textarea.composer-field");
  T.form = () => document.querySelector("form.composer");
  T.send = () => T.form().requestSubmit();
  T.tray = () => [...document.querySelectorAll(".attachments li")].map((l) => l.title + (l.inert ? "(inert)" : ""));
  T.refusalText = () => document.querySelector(".refusals").hidden ? "" : document.querySelector(".refusals").textContent;
  T.reset = async () => { T.posts.length = 0; T.toasts.length = 0; T.errors.length = 0; T.refusalLog.length = 0; };
  T.snap = () => ({ tray: T.tray(), refusal: T.refusalText(), field: T.field().value, posts: T.posts.map((p) => ({ text: p.text, images: p.images, pv: p.previews })), toasts: [...T.toasts], errors: [...T.errors] });
})();
