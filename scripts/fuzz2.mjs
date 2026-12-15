import fs from "node:fs";
import { open } from "./cdp.mjs";
const port = process.argv[2] || 7431, seeds = +process.argv[3] || 40, start = +process.argv[4] || 1;
const lib = fs.readFileSync(new URL("./lib.js", import.meta.url), "utf8");
const p = await open(`http://127.0.0.1:${port}/`);
await p.eval(lib);
await p.eval(`(async()=>{ T.big = await T.ok('big.png', 9000, 7000); })()`);
const res = await p.eval(`(async () => {
  const out = []; const process_all = ${process.env.ALL ? "true" : "false"};
  let seed = 1; const rnd = () => (seed = (seed * 1664525 + 1013904223) % 4294967296) / 4294967296;
  const pick = (a) => a[Math.floor(rnd() * a.length)];
  for (let s = ${start}; s < ${start} + ${seeds}; s++) {
    seed = s * 7919; T.reset(); T.hold = rnd() < .5 ? 0 : 200;
    document.querySelectorAll('.attachments li').forEach((l) => { l.inert = false; l.querySelector('button').click(); });
    await T.sleep(400); T.field().value = ''; T.field().dispatchEvent(new Event('input')); document.querySelector('.refusals button')?.click();
    T.posts.length = 0;
    const log = []; let n = 0; const oks = new Map(), bads = new Map(), removed = new Set(); const presses = [];
    const seen = (nm, before) => T.refusalLog2.some((r) => r.text.includes(nm) && r.t < before);
    T.refusalLog2 = []; const ra = document.querySelector('.refusals div[role=alert]');
    const mo = new MutationObserver(() => { if (ra.textContent) T.refusalLog2.push({ t: performance.now(), text: ra.textContent }); });
    mo.observe(ra, { childList: true, subtree: true, characterData: true });
    const nops = 4 + Math.floor(rnd() * 7);
    for (let i = 0; i < nops; i++) {
      const op = pick(['attach', 'attach', 'big', 'badattach', 'badattach', 'pdf', 'send', 'send', 'text', 'remove', 'dismiss', 'huge']);
      const wait = pick([0, 0, 3, 20, 80, 200, 500]);
      try {
        if (op === 'attach') { const k = 1 + Math.floor(rnd() * 3); const fs = []; for (let j = 0; j < k; j++) { const nm = 'ok' + (++n) + '.png'; oks.set(nm, performance.now()); fs.push(await T.ok(nm, pick([100, 2000]), pick([100, 1500]))); } T.drop(fs); log.push('attach' + k); }
        if (op === 'big') { const nm = 'big' + (++n) + '.png'; oks.set(nm, performance.now()); T.drop([new File([T.big], nm, { type: 'image/png' })]); log.push('big'); }
        if (op === 'badattach') { const nm = 'bad' + (++n) + '.png'; bads.set(nm, performance.now()); T.drop([T.bad(nm)]); log.push('bad:' + nm); }
        if (op === 'pdf') { T.drop([T.pdf('doc' + (++n) + '.pdf')]); log.push('pdf'); }
        if (op === 'huge') { T.drop([T.huge('huge' + (++n) + '.png')]); log.push('huge'); }
        if (op === 'text') { T.field().value = pick(['hi', '', 'a b']); T.field().dispatchEvent(new Event('input')); log.push('text=' + T.field().value); }
        if (op === 'send') { presses.push({ t: performance.now(), text: T.field().value.trim(), pending: T.posts.length }); T.send(); log.push('send'); }
        if (op === 'remove') { const b = document.querySelector('.attachments li:not([inert]) button'); if (b) { removed.add(b.closest('li').title); b.click(); log.push('remove ' + b.closest('li').title); } }
        if (op === 'dismiss') { document.querySelector('.refusals button')?.click(); log.push('dismiss'); }
      } catch (e) { log.push('THROW ' + e.message); }
      await T.sleep(wait);
    }
    await T.sleep(6000);
    mo.disconnect();
    const snap = T.snap();
    const why = [];
    if (snap.errors.length) why.push('errors');
    if (snap.toasts.length) why.push('toasts');
    for (const q of snap.posts) { if (q.images.length === 0) why.push('empty post'); if (q.images.some((x) => !x.startsWith('ok') && !x.startsWith('big'))) why.push('post with non-ok ' + q.images); }
    // data loss: every ok attached ends up posted, in tray, or removed
    const posted = new Set(snap.posts.flatMap((q) => q.images));
    const tray = new Set(snap.tray.map((x) => x.replace('(inert)', '')));
    for (const nm of oks.keys()) if (!posted.has(nm) && !tray.has(nm) && !removed.has(nm)) why.push('lost ok ' + nm);
    // a bad file never silently vanishes: its reason was shown at some point after attach
    for (const [nm] of bads) if (!T.refusalLog2.some((r) => r.text.includes(nm))) why.push('bad never reasoned ' + nm);
    // held-vs-sent: any POST whose press came after a bad attach whose reason hadn't been seen before the press
    for (const [i, q] of snap.posts.entries()) {
      const press = presses.filter((x) => x.t <= q.t).pop(); if (!press) continue;
      for (const [nm, at] of bads) if (at < press.t && !seen(nm, press.t) && !T.refusalLog2.some((r) => r.text.includes(nm) && r.t < q.t)) why.push('sent past unseen bad ' + nm);
      for (const [nm, at] of bads) if (at < press.t && !seen(nm, press.t)) why.push('sent although bad ' + nm + ' unseen at press');
    }
    if (why.length || process_all) out.push({ seed: s, why: [...new Set(why)], log, posts: snap.posts.map((q) => q.images), tray: snap.tray, toasts: snap.toasts, errors: snap.errors });
  }
  return out;
})()`);
console.log(JSON.stringify(res, null, 1).slice(0, 8000));
console.log("violations:", res.length, "of", seeds);
await p.close();
