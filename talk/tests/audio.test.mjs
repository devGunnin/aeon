import { test } from "node:test";
import assert from "node:assert/strict";
import { detector, phrases, likelyReads, AudioCall } from "../web/audio.mjs";

test("ignore isolated clicks and quiet leakage, interrupt on sustained speech", () => {
  const starts = [], recordings = [];
  let ticket;
  const hear = detector(value => starts.push(value), pcm => recordings.push(pcm), () => ticket);
  function frames(count, level, playing = true) {
    for (let n = 0; n < count; n++) hear({ samples: new Int16Array(640), level }, playing);
  }
  frames(1, .2);
  frames(30, .009);
  frames(3, .08);
  assert.equal(starts.length, 0);
  ticket = "finished"; // the last phrase ended part way through the attack
  frames(1, .08, false);
  assert.deepEqual(starts, [undefined]);
  frames(14, 0, false);
  assert.equal(recordings.length, 0);
  frames(1, 0, false);
  assert.equal(recordings[0].length, 35 * 640);
  frames(3, .1, false);
  frames(40, 0, false);
  assert.deepEqual(starts, [undefined, "finished"]);
  assert.equal(recordings.length, 2);
});

test("only a question that names a list reads it ahead", () => {
  const tools = text => likelyReads(text).map(read => read.tool);
  assert.deepEqual(tools("What is waiting in my inbox?"), ["inbox"]);
  assert.deepEqual(tools("What's running, and what did the orchestrator say?"), ["status", "chat"]);
  for (const text of ["Approve.", "Send it to the orchestrator.",
    "Tell the orchestrator that my inbox is overloaded.", "Don't read my inbox.",
    "What did they say?", "Tell me without reading the inbox."]) assert.deepEqual(tools(text), []);
});

test("confirmation recordings exclude the lead-in from before the readback ended", () => {
  const starts = [], recordings = [];
  let ticket;
  const hear = detector(value => starts.push(value), pcm => recordings.push(pcm), () => ticket);
  const frames = (count, level, sample, playing) => {
    for (let n = 0; n < count; n++) hear({ samples: new Int16Array(640).fill(sample), level }, playing);
  };
  frames(10, .008, 123, true);
  ticket = "finished";
  frames(3, .1, 456, false);
  frames(40, 0, 0, false);
  assert.deepEqual(starts, ["finished"]);
  assert.equal(recordings.length, 1);
  assert.ok(!recordings[0].includes(123));
});

test("readback chunks preserve exact text and UTF-8 characters", () => {
  for (const text of ["Change. Remove red.\nAdd blue. Say approve to confirm.",
    "On the other hand, " + "a".repeat(408) + "!", "a".repeat(179) + "🌱".repeat(200)]) {
    const chunks = phrases(text);
    assert.ok(chunks.length > 1);
    assert.equal(chunks.map(c => Buffer.from(c).toString()).join(""), text);
  }
});

test("barge-in stops audio and discards the prefetched phrase", async () => {
  const call = new AudioCall();
  const controller = new AbortController();
  let started = 0, stopped = 0;
  call.context = {
    state: "running",
    decodeAudioData: async bytes => bytes,
    createBufferSource: () => ({
      connect() {},
      start() { started++; },
      stop() { stopped++; this.onended(); },
    }),
  };
  await assert.rejects(call.say("First. Second.", async s => s, controller.signal,
    () => queueMicrotask(() => controller.abort())), { name: "AbortError" });
  assert.equal(started, 1);
  assert.equal(stopped, 1);
});

import { Intake, unfinished } from "../web/audio.mjs";

test("continuations queue behind dialogue creation and delayed middle recognition", async () => {
  const saved = [], calls = [];
  const hold = Promise.withResolvers();
  const lane = new Intake(async (path, pcm, signal) => {
    calls.push(path);
    if (path === "dialogues") return { id: 7 };
    if (pcm === 2) await hold.promise;
    signal.throwIfAborted();
    saved.push(pcm);
    return { id: pcm, text: "part " + pcm };
  });
  const all = [1, 2, 3].map(n => lane.enqueue(n));
  await new Promise(setImmediate);
  assert.deepEqual(saved, [1]);
  hold.resolve();
  await Promise.all(all);
  assert.deepEqual(saved, [1, 2, 3]);
  assert.equal(new Set(calls).size, 4);
  assert.ok(calls.slice(1).every(path => path.startsWith("hear?dialogue=7&segment=")));
  assert.deepEqual(lane.parts.map(p => p.id), saved);
  assert.ok(unfinished("Maybe in spring, though, um."));
  assert.ok(!unfinished("Send that."));
  assert.deepEqual(likelyReads("Read card 42."), [{ tool: "card", id: 42 }]);
});

test("an empty or failed segment leaves a gap even if the next save succeeds", async () => {
  const lane = new Intake(async (_, n) => {
    if (n === 2) throw Error("offline");
    return { id: n, text: n === 1 ? "" : "send" };
  }, 1);
  await lane.enqueue(1);
  assert.equal(lane.gap, true);
  lane.gap = false;
  await Promise.allSettled([lane.enqueue(2), lane.enqueue(3)]);
  assert.equal(lane.gap, true);
  assert.equal(lane.parts.at(-1).text, "send");
});

test("steady noise settles, a soft voice above the floor survives, finish drains", () => {
  const recordings = [];
  const hear = detector(() => {}, (pcm, why) => recordings.push([pcm.length, why]));
  const feed = (count, level) => {
    for (let i = 0; i < count; i++) hear({ samples: new Int16Array(640), level }, false);
  };
  feed(100, .015);
  assert.equal(recordings.length, 1);
  feed(8, .028);
  feed(16, .022);
  assert.ok(hear.finish());
  assert.deepEqual(recordings[1], [41 * 640, "finish"]);
  for (let i = 0; i < 230; i++) { feed(9, .1); feed(1, .005); }
  feed(15, 0);
  assert.equal(recordings[2][1], "chunk");
});

test("a quiet refusal and late correction stay in the same confirmation", () => {
  const recordings = [];
  const hear = detector(() => {}, pcm => recordings.push(pcm), () => "review");
  const feed = (count, level, n) => {
    for (let i = 0; i < count; i++) hear({ samples: new Int16Array(640).fill(n), level }, false);
  };
  feed(80, .004, 0);
  feed(14, .010, 11);
  feed(25, .08, 22);
  assert.ok(hear.confirming());
  assert.ok(!hear.finish());
  feed(25, .004, 0);
  feed(15, .08, 33);
  feed(40, .004, 0);
  assert.equal(recordings.length, 1);
  assert.ok([11, 22, 33].every(v => recordings[0].includes(v)));
});

test("complete choices and sentence endings go through to the model", () => {
  for (const text of ["Go with option A.", "Choose I.", "That's the one to start with.",
    "That's what I was referring to.", "Which one were you thinking of?", "Go ahead then."]) {
    assert.equal(unfinished(text), false, text);
  }
});

test("late consecutive audio survives, gaps require repair, confirmations fail closed", () => {
  let ticket = null, gaps = 0, stopped = 0, now = 0, sequence = 0;
  const heard = [];
  const call = new AudioCall(() => {}, pcm => heard.push(pcm), () => {}, () => stopped++,
    () => ticket, decision => { if (decision) ticket = null; gaps++; });
  const feed = (count, level) => {
    for (let i = 0; i < count; i++) {
      call.receive({ sequence: sequence++, samples: new Int16Array(640), level }, now += 40);
    }
  };
  for (let i = 0; i < 6; i++) {
    feed(6, .08);
    now += 1700;
    feed(15, 0);
  }
  assert.equal(heard.length, 6);
  assert.equal(gaps, 0);
  assert.equal(stopped, 0);
  sequence++;
  feed(1, 0);
  assert.equal(gaps, 1);
  assert.equal(stopped, 0);
  ticket = "armed";
  now += 600;
  feed(1, 0);
  assert.equal(stopped, 0);
  assert.equal(gaps, 2);
  assert.equal(ticket, null);
  assert.equal(call.hear.confirming(), false);
});

test("a short stop aborts the echo window and cannot become the next command", async () => {
  const call = new AudioCall();
  const controller = new AbortController();
  const waiting = call.quiet(controller.signal);
  for (let i = 0; i < 41; i++) call.onQuietFrame();
  controller.abort();
  await assert.rejects(waiting, { name: "AbortError" });
  const drain = call.drain(new AbortController().signal);
  for (let i = 0; i < 5; i++) call.guard(.08);
  for (let i = 0; i < 12; i++) call.guard(0);
  await drain;
  assert.equal(call.guard, null);
});

test("discard separates a repeat from saved, failed and still queued fragments", async () => {
  const lane = new Intake(async (_, id) => {
    if (id === 2) throw Error("missed");
    return { id, text: id === 4 ? "read the queue" : "send this" };
  }, 1);
  await lane.enqueue(1);
  await assert.rejects(lane.enqueue(2));
  assert.ok(lane.gap);
  const queued = lane.enqueue(3);
  lane.discard();
  await Promise.all([queued, lane.enqueue(4)]);
  assert.deepEqual(lane.missed, [1, 3]);
  assert.deepEqual(lane.parts, [{ id: 4, text: "read the queue" }]);
  assert.equal(lane.gap, false);
});

test("broken confirmation drains its tail and accepts a fresh hands-free turn", async () => {
  for (const stage of ["waiting", "capturing", "echo"]) {
    let ticket = "armed", sequence = 0, now = 0, drained;
    const starts = [], recordings = [];
    const controller = new AbortController();
    const call = new AudioCall(key => { starts.push(key); ticket = null; },
      pcm => recordings.push(pcm), () => {}, assert.fail, () => ticket, broken => {
        assert.ok(broken);
        ticket = null;
        controller.abort();
        drained = call.drain(new AbortController().signal);
      });
    function feed(count, level, sample = 0) {
      for (let i = 0; i < count; i++) {
        call.receive({ sequence: sequence++, samples: new Int16Array(640).fill(sample), level }, now += 40);
      }
    }
    feed(5, 0);
    if (stage === "capturing") feed(8, .1, 1);
    if (stage === "echo") {
      ticket = null;
      call.hear.discard();
      call.guard = assert.fail;
      call.quiet(controller.signal).catch(() => {});
    }
    if (stage === "waiting") now += 700;
    else sequence++;
    // Speech dips between syllables, so it never counts as background.
    for (let i = 0; i < 12; i++) { feed(7, .1, 1); feed(2, .02, 1); }
    assert.ok(call.guard);
    feed(12, 0);
    assert.ok(drained);
    await drained;
    assert.equal(call.onQuietFrame ?? null, null);
    assert.equal(call.hear.recording(), false);
    assert.equal(recordings.length, 0);
    feed(6, .1, 2);
    feed(15, 0);
    assert.equal(starts.at(-1), null);
    assert.equal(recordings.length, 1);
    assert.ok(!recordings[0].includes(1));
  }
});

test("steady noise after a broken confirmation still lets the Captain answer", async () => {
  let sequence = 0, now = 0;
  const recordings = [];
  const call = new AudioCall(() => {}, (_, reason) => recordings.push(reason), () => {}, assert.fail, () => null);
  const feed = (count, level) => {
    for (let i = 0; i < count; i++) {
      call.receive({ sequence: sequence++, samples: new Int16Array(640), level }, now += 40);
    }
  };
  feed(50, .002);
  const drain = call.drain(new AbortController().signal);
  feed(75, .02);
  await drain;
  assert.equal(call.guard, null);
  feed(50, .02);
  assert.equal(recordings.length, 0);
  feed(10, .1);
  feed(15, .02);
  assert.deepEqual(recordings, ["quiet"]);
});
