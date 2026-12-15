import fs from "node:fs";
import { open } from "./cdp.mjs";
const port = process.argv[2] || 7433;
const lib = fs.readFileSync(new URL("./lib.js", import.meta.url), "utf8");
const p = await open(`http://127.0.0.1:${port}/`);
await p.eval(lib);
await p.eval(`(async()=>{ T.big = await T.ok('c.png', 9000, 7000); T.small = await T.ok('a.png', 200,150); })()`);
for (const gap of [100, 250, 400, 800, 1500]) {
  const r = await p.eval(`(async()=>{
    document.querySelectorAll('.attachments li').forEach(l=>{l.inert=false;l.querySelector('button').click()}); document.querySelector('.refusals button')?.click(); T.reset();
    await T.sleep(600);
    const ev = []; const t0 = performance.now(); const at = (n) => ev.push([n, Math.round(performance.now() - t0)]);
    const ra = document.querySelector('.refusals'); const mo = new MutationObserver(() => at(ra.hidden ? 'refusal hidden' : 'refusal visible')); mo.observe(ra, { attributes: true, attributeFilter: ['hidden'] });
    const tr = document.querySelector('.attachments'); const mo2 = new MutationObserver(() => { const n = tr.querySelectorAll('li[inert]').length; at('inert tiles=' + n); }); mo2.observe(tr, { attributes: true, subtree: true, attributeFilter: ['inert'] });
    T.drop([T.small, T.bad('bad.png'), T.big]); await T.sleep(5); at('send'); T.send(); await T.sleep(${gap}); at('second attach'); T.drop([await T.ok('d.png')]);
    await T.sleep(4000); mo.disconnect(); mo2.disconnect();
    return { events: ev, finalRefusal: T.refusalText().slice(0, 40), posts: T.posts.length };
  })()`);
  console.log(`gap=${gap}`, JSON.stringify(r));
}
await p.close();
