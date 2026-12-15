import fs from "node:fs";
import { open } from "./cdp.mjs";
const port = process.argv[2], tag = process.argv[3];
const lib = fs.readFileSync(new URL("./lib.js", import.meta.url), "utf8");
for (const [w, h, scheme] of [[1440, 960, "light"], [390, 844, "dark"]]) {
  const p = await open(`http://127.0.0.1:${port}/`, { w, h, scheme });
  await p.eval(lib);
  // A damaged image between two photos; a fourth is attached 80 ms after send, while the large photo is still prepared.
  await p.eval(`(async()=>{ T.big = await T.ok('photo-b.png', 9000, 7000); T.drop([await T.ok('photo-a.png',1200,800), T.bad('damaged.png'), T.big]); await T.sleep(5); T.field().value='Both of these'; T.field().dispatchEvent(new Event('input')); T.send(); await T.sleep(80); T.drop([await T.ok('photo-c.png',640,480)]); })()`);
  await p.sleep(9000);
  await p.shot(`/home/mengsig/scratch/r83/ev/race-${tag}-${w}-${scheme}.png`);
  console.log(tag, w, scheme, JSON.stringify(await p.eval("T.snap()")).slice(0, 330));
  await p.close();
}
