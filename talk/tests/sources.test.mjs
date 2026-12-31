import { test } from "node:test";
import assert from "node:assert/strict";
import { comparison, covers, excerpt, sources, tightest } from "../web/sources.mjs";
import { likelyReads } from "../web/audio.mjs";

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

test("a list names itself and never quotes a row the answer may not be about", () => {
  const rows = [{title:"Merge the export?"}, {title:"Sign people out?"}];
  assert.equal(excerpt({title:"Waiting on you", receipt:"2 open cards", sections:[{rows}]}), "2 open cards");
  assert.equal(excerpt({receipt:"1 open cards", sections:[{rows:[{title:"Merge?", meta:"api"}]}]}), "Merge? · api");
  assert.equal(excerpt({title:"Settings", receipt:"Settings",
    sections:[{rows:[{title:"Calm mode"}]}, {rows:[{title:"api"}]}]}), "Calm mode, api");
  assert.equal(excerpt({title:"Aeon now", receipt:"Overview",
    sections:[{stats:[{label:"Waiting on you", value:2}]}, {rows}]}), "2 waiting on you");
  assert.equal(excerpt({receipt:"0 open cards", sections:[{rows:[]}]}), "0 open cards");
});

test("a single card topic points to its Inbox row until a full card read arrives", () => {
  const rows = [{card:1, lead:"Card 1", title:"Garden lighting"}, {card:2, lead:"Card 2", title:"Garden watering"}];
  const inbox = {tool:"inbox", title:"Waiting on you", total:2, sections:[{rows}]};
  let shown;
  const ask = text => sources(new AbortController().signal, list => { shown = list; }, text);
  const read = ask("What are my options on the watering card?");
  read(inbox);
  assert.equal(shown[0].title, "Card 2");
  assert.equal(shown[0].link, "inbox/2");
  assert.equal(excerpt(shown[0]), "Garden watering");
  const full = {tool:"card", id:2, revision:4};
  read(full);
  assert.deepEqual(shown, [full, inbox]);
  for (const question of ["Read the garden card", "List cards", "Compare the lighting and watering card"]) {
    ask(question)(inbox);
    assert.deepEqual(shown, [inbox]);
  }
  ask("Read the watering card")({...inbox, total:5});
  assert.equal(shown[0].title, inbox.title);
});

test("usage shows the limit reached first, not the one listed first", () => {
  const view = {sections:[{meters:[{label:"5 hours", used:34}, {label:"Weekly", used:71, tone:"warn"}, {label:"Codex", used:9}]}]};
  assert.equal(tightest(view).label, "Weekly");
  assert.equal(tightest(view).tone, "warn");
  assert.equal(excerpt(view), "Weekly · 71% used");
  assert.equal(tightest({sections:[{meters:[]}, {text:"Signed out"}]}), undefined);
});

test("a comparison leads with both sides, anything else with one picture", () => {
  const before = {lead:"Before", image:{}}, after = {lead:"After", image:{}}, file = {lead:"File", image:{}};
  assert.deepEqual(covers([{text:"Why"}, {rows:[before, after]}, {rows:[file]}]), [before, after]);
  assert.deepEqual(covers([{rows:[file, file]}]), [file]);
  assert.deepEqual(covers([{rows:[{lead:"Before"}, after]}]), [after]);
  assert.deepEqual(covers([{text:"Why"}]), []);
});

test("remembering a past conversation does not read Aeon's memory", () => {
  const tools = text => likelyReads(text).map(read => read.tool);
  for (const text of ["Do you remember what I said about sprites last week?",
    "Aeon, do you remember our talk about icons?"]) assert.deepEqual(tools(text), [], text);
  for (const text of ["What does Aeon remember about releases?", "What did I ask Aeon to remember?",
    "What is in the memory?"]) assert.deepEqual(tools(text), ["memory"], text);
});
