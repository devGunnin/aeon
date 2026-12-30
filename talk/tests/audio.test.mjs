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
  assert.equal(recordings[0].length, 25 * 640);
  frames(3, .1, false);
  frames(20, 0, false);
  assert.deepEqual(starts, [undefined, "finished"]);
  assert.equal(recordings.length, 2);
});

test("only a question that names a list reads it ahead", () => {
  const tools = text => likelyReads(text).map(read => read.tool);
  assert.deepEqual(tools("What is waiting in my inbox?"), ["inbox"]);
  assert.deepEqual(tools("What's running, and what did the orchestrator say?"), ["status", "chat"]);
  for (const text of ["Approve.", "Send it to the orchestrator.", "Read card 42.",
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
  frames(15, 0, 0, false);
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
