import { test } from "node:test";
import assert from "node:assert/strict";
import { comparison, excerpt, sources } from "../web/sources.mjs";

test("parallel reads keep separate sources and a late result cannot replace the next turn", () => {
  let shown;
  const first = new AbortController();
  const read = sources(first.signal, list => { shown = list; });
  const a = {tool:"item", id:2}, b = {tool:"assets", id:2};
  read(b);
  read(a);
  read(b);
  assert.deepEqual(shown, [b, a]);
  first.abort();
  const next = sources(new AbortController().signal, list => { shown = list; });
  next({tool:"card", id:3, revision:6});
  read({tool:"usage"});
  assert.deepEqual(shown, [{tool:"card", id:3, revision:6}]);
});

test("measured values retain units, zero usage is valid and absent comparisons stay absent", () => {
  assert.deepEqual(comparison({before:10, after:2, unit:"s"}), [
    {label:"Before", value:"10 s", percent:100}, {label:"After", value:"2 s", percent:20},
  ]);
  assert.deepEqual(comparison({before:null, after:0}), [{label:"Value", value:"0", percent:null}]);
  assert.equal(excerpt({sections:[{meters:[{label:"Weekly", used:0}]}]}), "Weekly · 0% used");
  assert.equal(excerpt({sections:[{stats:[]},{text:"From the report"}]}), "From the report");
});

test("the report cover belongs to the same item and turn", () => {
  let shown;
  const read = sources(new AbortController().signal, list => { shown = list; });
  const image = {item:84, path:"route.png"};
  read({tool:"item", id:84});
  read({tool:"item", id:85});
  read({tool:"assets", id:84, sections:[{rows:[{image}]}]});
  assert.equal(shown[0].tool, "assets");
  assert.deepEqual(shown[1].cover, image);
  assert.equal(shown[2].cover, undefined);
});
