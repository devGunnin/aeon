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
  assert.deepEqual(tools("What's running, and what did the orchestrator say?"), ["agents", "chat"]);
  for (const text of ["Approve.", "Send it to the orchestrator.",
    "Tell the orchestrator that my inbox is overloaded.", "Don't read my inbox.",
    "What did they say?", "Tell me without reading the inbox."]) assert.deepEqual(tools(text), []);
  assert.deepEqual(likelyReads("What are the options on card two?"), [{ tool: "card", id: 2, aloud: true }]);
  assert.deepEqual(tools("Is anything blocked on me?"), ["inbox", "status"]);
  assert.deepEqual(tools("What did the orchestrator say?"), ["chat"]);
  assert.deepEqual(tools("Okay, merge it."), ["inbox"]);
});

test("a question about a page of Aeon reads that page, and catching up reads one overview", () => {
  const tools = text => likelyReads(text).map(read => read.tool);
  for (const text of ["Catch me up.", "What did I miss while I was away?", "How much has all this cost?"]) {
    assert.deepEqual(tools(text), ["brief"], text);
  }
  assert.deepEqual(tools("How much usage is left this week?"), ["usage"]);
  assert.ok(!tools("How much work is left?").includes("usage"));
  assert.deepEqual(tools("What are the agents working on?"), ["agents"]);
  assert.deepEqual(tools("What directives are set?"), ["directives"]);
  assert.deepEqual(tools("What does Aeon remember about releases?"), ["memory"]);
  assert.deepEqual(tools("Are there any screenshots?"), ["assets"]);
  assert.deepEqual(tools("How many agents can run at once?"), ["settings"]);
  assert.deepEqual(tools("Is the queue stuck?"), ["items", "status"]);
  assert.deepEqual(likelyReads("Which files did item 4 change?"), [{ tool: "item", id: 4, changes: true }]);
  assert.deepEqual(likelyReads("Show me the latest steps on item 3."), [{ tool: "item", id: 3, log: true }]);
  assert.deepEqual(likelyReads("Are there screenshots for item 5?"), [{ tool: "item", id: 5 }, { tool: "assets", id: 5 }]);
  // An instruction is never read ahead, whatever page it names.
  for (const text of ["Tell the orchestrator to clear the memory.", "Don't change the settings."]) {
    assert.deepEqual(tools(text), [], text);
  }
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
  assert.deepEqual(likelyReads("Read card 42."), [{ tool: "card", id: 42, aloud: true, summary: true }]);
});

test("noise, a failed save and a long backlog cost none of the words around them", async () => {
  const stops = [], hold = Promise.withResolvers();
  const missing = new Int16Array(64000);
  const lane = new Intake(async (_, n) => {
    if (n.cancel) return stops.push(n);
    if (n === missing) throw Error("offline");
    if (n === 5) await hold.promise;
    return { id: n, text: n === 2 ? "" : "part " + n };
  }, 1);
  await lane.enqueue(1);
  await lane.enqueue(2);
  await Promise.allSettled([lane.enqueue(missing), lane.enqueue(4)]);
  assert.deepEqual(lane.parts.map(part => part.id), [1, 4]);
  // The failed save is reported, so the rest is not taken for the whole request.
  assert.equal(lane.observations()[0].missing.after_parts, 1);
  const backlog = Array.from({ length: 12 }, (_, i) => lane.enqueue(5 + i));
  hold.resolve();
  await Promise.all(backlog);
  assert.deepEqual(lane.parts.map(part => part.id), [1, 4, ...backlog.keys().map(i => 5 + i)]);
  assert.equal(stops.length, 0);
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

test("late or dropped audio keeps ordinary speech, confirmations fail closed", () => {
  let ticket = null, gaps = 0, stopped = 0, now = 0, sequence = 0;
  const skipped = [];
  const heard = [];
  const call = new AudioCall(() => {}, pcm => heard.push(pcm), () => {}, () => stopped++,
    () => ticket, confirming => {
      if (confirming) { ticket = null; gaps++; }
      else skipped.push(sequence);
    });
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
  assert.deepEqual(skipped, []);
  assert.equal(gaps, 0);
  assert.equal(stopped, 0);
  // Frames dropped while idle and in the middle of a phrase.
  sequence++;
  feed(1, 0);
  feed(6, .08);
  sequence += 3;
  feed(6, .08);
  feed(15, 0);
  assert.equal(heard.length, 7);
  assert.equal(skipped.length, 2);
  assert.equal(heard[6].length, (1 + 12 + 15) * 640);
  assert.equal(gaps, 0);
  assert.equal(stopped, 0);
  ticket = "armed";
  now += 600;
  feed(1, 0);
  assert.equal(stopped, 0);
  assert.equal(gaps, 1);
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
    if (id.cancel) throw Error("offline");
    if (id === 2) throw Error("missed");
    return { id, text: id === 4 ? "read the queue" : "send this" };
  }, 1);
  await lane.enqueue(1);
  await assert.rejects(lane.enqueue(2));
  const queued = lane.enqueue(3);
  lane.discard();
  await Promise.all([queued, lane.enqueue(4)]);
  assert.deepEqual(lane.parts, [{ id: 4, text: "read the queue" }]);
  assert.deepEqual(lane.observations(), []);
});

test("a stop only forgets the open request, whether or not Talk hears of it", async () => {
  const stops = [], hold = Promise.withResolvers();
  const lane = new Intake(async (path, body) => {
    if (body.cancel) { stops.push(body.cancel); throw Error("offline"); }
    if (body === 2 || body.text) await hold.promise;
    return { id: body.text ? 3 : body, text: body.text ?? "words" };
  }, 1);
  await lane.enqueue(1);
  const late = [lane.enqueue(2), lane.enqueue("typed words")];
  await new Promise(setImmediate);
  lane.discard();
  // Saves still on their way have no turn to name. They simply never join a request.
  assert.deepEqual(stops, [{ dialogue: 1, turns: [1] }]);
  hold.resolve();
  await Promise.all(late);
  lane.discard();
  assert.equal(stops.length, 1);
  await lane.enqueue(4);
  assert.deepEqual(lane.parts, [{ id: 4, text: "words" }]);
});

test("typed words wait their turn behind speech and join the same request", async () => {
  const calls = [];
  const lane = new Intake(async (path, body) => {
    calls.push(path.split("&")[0]);
    return path === "type" ? { id: 2, text: body.text } : { id: body, text: "spoken" };
  }, 5);
  const typed = lane.enqueue("Read the queue");
  assert.equal(lane.depth, 1);
  await Promise.all([typed, lane.enqueue(3)]);
  assert.deepEqual(calls, ["type", "hear?dialogue=5"]);
  assert.deepEqual(lane.parts, [{ id: 2, text: "Read the queue", typed: true }, { id: 3, text: "spoken" }]);
  // A noise adds nothing after typed or spoken words and takes nothing away.
  const noisy = new Intake(async (path, body) => ({ id: 1, text: body.text ?? "" }), 5);
  await noisy.enqueue("Read the queue");
  await noisy.enqueue(2);
  noisy.parts.push({ id: 3, text: "and then" });
  await noisy.enqueue(4);
  assert.deepEqual(noisy.parts.map(part => part.text), ["Read the queue", "and then"]);
});

test("only an open typed save retries, with its original segment and session", async () => {
  for (const stopped of [false, true]) {
    const calls = [];
    const lane = new Intake(async (path, body, signal, owner) => {
      calls.push([body.segment, owner]);
      if (calls.length === 1) {
        if (stopped) lane.discard();
        throw new DOMException("offline", "NetworkError");
      }
      return { id: 1, text: body.text };
    }, 1);
    const save = lane.enqueue("Hello", "session");
    if (stopped) await assert.rejects(save);
    else await save;
    assert.equal(calls.length, stopped ? 1 : 2);
    assert.deepEqual(calls.at(-1), [calls[0][0], "session"]);
    assert.equal(lane.parts.length, stopped ? 0 : 1);
  }
});

test("typed words survive a short outage unless they are replaced meanwhile", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  for (const replaced of [false, true]) {
    let calls = 0;
    const lane = new Intake(async (path, body) => {
      if (++calls < 4) throw new DOMException("offline", "NetworkError");
      return { id: 1, text: body.text };
    }, 1);
    const save = lane.enqueue("Hello").then(() => true, () => false);
    for (let i = 0; i < 6; i++) {
      await new Promise(setImmediate);
      if (replaced && calls === 2) lane.discard();
      t.mock.timers.tick(2000);
    }
    assert.equal(await save, !replaced);
    assert.equal(calls, replaced ? 2 : 4);
    assert.equal(lane.parts.length, replaced ? 0 : 1);
  }
});

test("words stopped before their conversation exists are not retried", async () => {
  const calls = [];
  const lane = new Intake(async path => {
    calls.push(path);
    if (calls.length === 1) lane.discard();
    if (calls.length === 2) return { id: 1 };
    throw new DOMException("offline", "NetworkError");
  });
  await assert.rejects(lane.enqueue("Hello"));
  assert.deepEqual(calls, ["dialogues", "dialogues", "type"]);
});

test("a failed first save and the page's explanation reach the next question together", async () => {
  for (const first of ["A correction", new Int16Array(48000)]) {
    const lane = new Intake(async (name, body) => {
      if (name === "dialogues") return { id: 1 };
      if (body === first || body.text === first) throw Error("offline");
      return { id: 4, text: "Send that." };
    });
    await Promise.all([assert.rejects(lane.enqueue(first)), lane.enqueue(new Int16Array(8000))]);
    lane.told("I couldn’t reach Talk.");
    const [app] = lane.observations();
    assert.equal(app.missing.after_parts, 0);
    assert.match(app.missing.reason, typeof first === "string" ? /typed/ : /3 seconds/);
    assert.equal(app.notice.after_turn, 4);
    assert.equal(app.notice.said, "I couldn’t reach Talk.");
    assert.equal(lane.parts[0].text, "Send that.");
  }
});

test("noise while typing, a replacement, and speech after a failed save", async () => {
  const save = Promise.withResolvers();
  const lane = new Intake(async (path, body) => {
    if (path === "type") {
      if (body.text === "first") await save.promise;
      if (body.text === "lost") throw Error("offline");
      return { id: 1, text: body.text };
    }
    return { id: 2, text: body };
  }, 1);
  const first = lane.enqueue("first");
  const noise = lane.enqueue("");
  save.resolve();
  await Promise.all([first, noise]);
  assert.deepEqual(lane.parts.map(part => part.text), ["first"]);

  lane.discard();
  const failed = lane.enqueue("lost");
  await Promise.all([assert.rejects(failed), lane.enqueue(1)]);
  assert.equal(lane.observations()[0].missing.after_parts, 0);
  assert.deepEqual(lane.parts.map(part => part.text), [1]);
  lane.discard();
  await lane.enqueue("fresh");
  assert.deepEqual(lane.parts.map(part => part.text), ["fresh"]);
});

test("broken confirmation drains its tail and accepts a fresh hands-free turn", async () => {
  for (const stage of ["waiting", "capturing", "echo"]) {
    let ticket = "armed", sequence = 0, now = 0, drained;
    const starts = [], recordings = [];
    const controller = new AbortController();
    const call = new AudioCall(key => { starts.push(key); ticket = null; },
      pcm => recordings.push(pcm), () => {}, assert.fail, () => ticket, () => {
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

test("noise needs no repeat, alone or between words, even when loud and long", async () => {
  let calls = 0, text = "";
  const lane = new Intake(async () => ({ id: ++calls, text }), 1);
  const clips = [];
  const hear = detector(() => {}, (pcm, reason) => clips.push([pcm, reason]));
  for (let i = 0; i < 200; i++) {
    const level = i < 50 ? .002 : i % 30 < 10 ? .026 : .006;
    hear({ samples: new Int16Array(640).fill(level * 32768), level }, false);
  }
  assert.equal(clips.length, 4);
  for (let i = 0; i < 90; i++) {
    const level = i < 58 ? .12 : 0;
    hear({ samples: new Int16Array(640).fill(level * 32768), level }, false);
  }
  assert.equal(clips.length, 5);
  assert.ok(clips.at(-1)[0].length > 2 * 16000);
  for (const clip of clips) await lane.enqueue(clip[0]);
  assert.equal(calls, 5);
  assert.ok(!lane.parts.length);
  for (text of ["Stop", "A", "No"]) {
    // Talk has just asked something, so even "A" can be the answer.
    lane.asked = true;
    await lane.enqueue(clips[0][0]);
    assert.equal(lane.parts.at(-1).text, text);
    lane.discard();
  }
  text = "Send";
  await lane.enqueue(clips[0][0]);
  text = "";
  for (const clip of clips) await lane.enqueue(clip[0]);
  text = "it";
  await lane.enqueue(clips[0][0]);
  assert.deepEqual(lane.parts.map(part => part.text), ["Send", "it"]);
});

test("confirmation waits for the quiet lead, permits late onset, never clips a timeout into approval", () => {
  const trials = [
    [500, 0, 0, "timeout"],
    [499, 100, 40, "quiet"],
    [499, 211, 40, "quiet"],
    [499, 212, 39, "timeout"],
    [2, 8, 40, "quiet"],
  ];
  for (const [lead, voice, tail, reason] of trials) {
    const recordings = [], cues = [];
    let n = 0;
    const hear = detector(() => {}, (pcm, why) => recordings.push([pcm.length / 640, why]),
      () => "armed", () => cues.push(n));
    for (const [count, level] of [[lead, 0], [voice, .1], [tail, 0]]) {
      for (let i = 0; i < count; i++) {
        n++;
        hear({ samples: new Int16Array(640), level }, false);
      }
    }
    assert.deepEqual(cues, lead >= 4 ? [4] : []);
    assert.deepEqual(recordings, [[lead + voice + tail, reason]]);
  }
});

test("varying and borderline noise cancel confirmation without a quiet endpoint", () => {
  const run = (...tail) => {
    const ends = [];
    let n = 0;
    const hear = detector(() => {}, (pcm, why) => ends.push([n, why]), () => ends.length ? null : "armed");
    for (const level of [...Array(20).fill(0), ...Array(50).fill(.1), ...tail]) {
      n++;
      hear({ samples: new Int16Array(640), level }, false);
    }
    return ends[0];
  };
  const noise = Array.from({ length: 700 }, (_, i) => [.009, .014, .02, .016, .011][i % 5]);
  assert.deepEqual(run(...noise), [120, "noisy"]);
  assert.deepEqual(run(...Array(50).fill(.013001)), [120, "noisy"]);
  // Faint words, a click or a pause between words must not cut the clip short.
  assert.deepEqual(run(...Array.from({ length: 700 }, (_, i) => i % 2 ? .006 : .012)), [750, "timeout"]);
  assert.deepEqual(run(...Array(20).fill(0), .02, ...Array(40).fill(0)), [131, "quiet"]);
  assert.deepEqual(run(...noise.slice(0, 45), ...Array(20).fill(.1), ...Array(40).fill(0)), [175, "quiet"]);
});

test("only unambiguous single-card reads request a spoken list", () => {
  const card = { tool: "card", id: 42 };
  for (const text of ["What does card 42 change?", "Explain card number 42."]) {
    assert.deepEqual(likelyReads(text), [{ ...card, evidence: true }]);
  }
  assert.deepEqual(likelyReads("What happened with item 304?"), [{ tool: "item", id: 304 }]);
  for (const text of ["Don’t read card 42", "Send this: read card 42", "Ask the agent on card 42.",
    "He said “read card 42”", "Can you tell the orchestrator about my inbox?"]) {
    assert.deepEqual(likelyReads(text), [], text);
  }
  for (const text of ["Merge card 42", "Answer card 42 with the second.", "Read card 42 and card 43."]) {
    assert.deepEqual(likelyReads(text), [card]);
  }
  for (const complete of [true, false]) {
    assert.deepEqual(likelyReads("Answer with the second option.", { id: 42, complete }),
      [{ ...card, aloud: !complete }]);
  }
  assert.deepEqual(likelyReads("Next.", { id: 42, complete: true }), []);
});

test("merge synthesis keeps the first phrase fast and groups later fragments byte for byte", () => {
  const text = "Card 42, atlas, item 317. Card title. Uploads. PR 128 into main. 3 files. 2 commits. Choice. Merge. Say confirm merge, then PR 128, then yellow silver.";
  const parts = phrases(text);
  assert.equal(parts[0], "Card 42, atlas, item 317.");
  assert.ok(parts.length <= 4);
  assert.equal(parts.join(""), text);
});

test("a phrase is short enough to be ready when the one before it ends", () => {
  const text = "Got it. The first part is settled, the second one needs a decision from you before anything moves, and the third can wait until next week. Nothing else is open.";
  const parts = phrases(text);
  assert.equal(parts.join(""), text);
  assert.equal(parts[0], "Got it.");
  for (let i = 1; i < parts.length; i++) {
    assert.ok(parts[i].length <= Math.max(60, 2.5 * parts[i - 1].length), parts[i]);
    assert.match(parts[i - 1], /[.,]$/);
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

test("a hold ignores its own tap and steady noise but stops for speech", () => {
  for (const [levels, expected] of [
    [[0, .2, .05, 0, 0], 0],
    [Array(60).fill(.02), 0],
    [[0, 0, .1, .1, .1, .1], 1],
    [[...Array(50).fill(.02), .1, .1, .1], 1],
  ]) {
    let stops = 0;
    const call = new AudioCall(() => {}, () => {}, () => {}, assert.fail, () => null);
    // The detector has already followed the room for a while.
    for (let i = 0; i < 50; i++) call.hear.background(levels[0]);
    call.whileHeld(() => stops++);
    levels.forEach((level, sequence) => call.receive({ sequence, samples: new Int16Array(640), level }, sequence * 40));
    assert.equal(stops, expected);
  }
});

test("a varying fan settles after speech and a quiet room admits soft speech", () => {
  for (const level of [0, .009, .012, .016, .022]) {
    const ends = [];
    const hear = detector(() => {}, (_, reason) => ends.push(reason));
    const samples = new Int16Array(640);
    const fan = () => {
      for (let i = 0; i < 200; ++i) hear({samples, level:level * [.8, 1.22, .92, 1.14][i % 4]});
    };
    for (let i = 0; i < 80; ++i) hear({samples, level:0});
    fan();
    assert.ok(!hear.recording());
    ends.length = 0;
    for (let i = 0; i < 22; ++i) hear({samples, level:level ? .08 : .010});
    assert.ok(hear.recording());
    fan();
    assert.deepEqual(ends, ["quiet"]);
  }
});

test("the worklet preserves duration and pitch even at headset rates", async () => {
  const { readFile } = await import("node:fs/promises");
  const { runInNewContext } = await import("node:vm");
  const js = await readFile(new URL("../web/worklet.js", import.meta.url), "utf8");
  for (const sampleRate of [8000, 16000, 44100, 48000]) {
    let processor;
    const output = [];
    runInNewContext(js, { sampleRate, AudioWorkletProcessor: class {},
      registerProcessor: (_, Worklet) => { processor = new Worklet(); } });
    processor.port = {postMessage: ({samples}) => output.push(...samples)};
    processor.process([[Float32Array.from({length:sampleRate + 1},
      (_, i) => .1 * Math.sin(2 * Math.PI * 440 * i / sampleRate))]]);
    assert.equal(output.length, 16000);
    assert.equal(output.filter((v, i) => v > 0 && (output[i - 1] ?? 0) <= 0).length, 440);
  }
});

test("an item named by its title's words is read before the model is asked", () => {
  const items = [
    { id: 1, title: "Audit log export" }, { id: 2, title: "Migrate icons to an SVG sprite" },
    { id: 3, title: "Passkey sign-in" }, { id: 5, title: "Session expiry banner" },
    { id: 6, title: "Dark mode for settings" }, { id: 9, title: "Settings page cleanup" },
  ];
  const reads = text => likelyReads(text, null, items);
  assert.deepEqual(reads("Why did the icons item fail?"), [{ tool: "item", id: 2 }]);
  // "log" belongs to the title here, not to the question.
  assert.deepEqual(reads("What did the audit log export deliver?"), [{ tool: "item", id: 1 }]);
  assert.deepEqual(reads("What was the last thing the passkey worker did?"), [{ tool: "item", id: 3, log: true }]);
  assert.deepEqual(reads("Which files did the session banner change?"), [{ tool: "item", id: 5, changes: true }]);
  assert.deepEqual(reads("What screenshots did the icons item produce?"), [{ tool: "item", id: 2 }, { tool: "assets", id: 2 }]);
  // A number still wins, and a lone ordinary word is not a name.
  assert.deepEqual(reads("Which files did item 1 change?"), [{ tool: "item", id: 1, changes: true }]);
  assert.deepEqual(reads("Turn calm mode on."), [{ tool: "settings" }]);
  assert.deepEqual(reads("How is the passkey thing going?"), []);
  // Two items, a word two titles share, a work order and a negation are left to the model.
  assert.deepEqual(reads("Are the session banner and the passkey item done?"), [{ tool: "status" }]);
  assert.deepEqual(reads("What is the settings item waiting for?"), [{ tool: "settings" }]);
  assert.deepEqual(reads("Stop the dark mode item."), []);
  assert.deepEqual(reads("Don't touch the icons item."), []);
  assert.deepEqual(likelyReads("How much usage is left?", null, [{id:1, title:"Show usage left"}]), [{tool:"usage"}]);
  assert.deepEqual(likelyReads("Yes, read it again.", {id:2}), [{tool:"card", id:2, aloud:true}]);
  // Without the overview nothing changes.
  assert.deepEqual(likelyReads("Why did the icons item fail?"), [{ tool: "status" }]);
});

import { wordless } from "../web/audio.mjs";

test("a sound that came back as a lone filler is not words", () => {
  // The recognizer has returned each of the first four for the same recorded cough.
  for (const text of ["", "Ah", "A", "Uh, uh.", "U", "Um", "Hmm.", "…", "Oh.", "Er…", "ah AH!", "Mm.", "Huh?", "Eh."]) {
    assert.ok(wordless(text), text);
  }
  assert.ok(!wordless("A.", true));
  assert.ok(wordless("Ah.", true));
  // A yes, a no, a number and any sentence stay words, in any script.
  for (const text of ["Mm-hmm.", "Mhm", "Uh-huh", "Uh-uh", "A one", "Oh no", "Привет", "Uh um", "No.", "7", "Um, send it.", "I"]) {
    assert.ok(!wordless(text), text);
  }
});

test("a cough neither opens a request, joins one, nor leaves a gap behind", async () => {
  const lane = new Intake(async (path, pcm) => ({ id: pcm.id, text: pcm.text }), 1);
  // Two seconds and more of sound with no words used to warn the next request of a gap.
  await lane.enqueue({ id: 1, text: "Uh, uh.", length: 3 * 16000 });
  await lane.enqueue({ id: 2, text: "", length: 3 * 16000 });
  assert.equal(lane.open, false);
  assert.deepEqual(lane.observations(), []);
  await lane.enqueue({ id: 3, text: "Send that to the orchestrator.", length: 16000 });
  await lane.enqueue({ id: 4, text: "Hmm.", length: 16000 });
  assert.deepEqual(lane.parts.map(part => part.id), [3]);
  assert.deepEqual(lane.observations(), []);
});

test("a long blank inside a draft keeps both sides and flags the gap, even with saves queued", async () => {
  const lane = new Intake(async (_, pcm) => pcm, 1);
  await Promise.all([
    lane.enqueue({ id: 1, text: "For the garden," }),
    lane.enqueue({ text: "", length: 3 * 16000 }),
    lane.enqueue({ id: 2, text: "send that." }),
  ]);
  assert.deepEqual(lane.parts.map(part => part.id), [1, 2]);
  assert.equal(lane.observations()[0].missing.after_parts, 1);
  lane.discard();
  assert.deepEqual(lane.observations(), []);
});

test("leaving mid-phrase keeps the words but flags the cut, unlike tapping finish", async () => {
  for (const reason of ["pause", "finish"]) {
    const lane = new Intake(async () => ({ id: 1, text: "Send the plan" }), 1);
    const hear = detector(() => {}, (pcm, why) => lane.enqueue(pcm, null, why));
    for (let i = 0; i < 10; i++) hear({ samples: new Int16Array(640), level: .1 }, false);
    assert.ok(hear.finish(reason));
    await lane.tail;
    assert.equal(lane.parts[0].text, "Send the plan");
    assert.equal(lane.observations()[0]?.missing?.after_parts, reason === "pause" ? 1 : undefined);
  }
});

test("retyping a failed save cannot repair a separate audio gap", async () => {
  let fail = true;
  const lane = new Intake(async (_, body) => {
    if (fail) throw Error("offline");
    return { id: 1, text: body.text };
  }, 1);
  await assert.rejects(lane.enqueue("Send the plan"));
  lane.miss("Audio skipped during speech.");
  fail = false;
  await lane.enqueue("Send the plan");
  assert.match(lane.observations()[0].missing.reason, /Audio skipped/);
});

test("typed words that failed and are sent again leave no gap", async () => {
  let fail = true;
  const lane = new Intake(async (path, body) => {
    if (path === "type" && fail) throw Error("offline");
    return { id: 1, text: body.text };
  }, 1);
  await assert.rejects(lane.enqueue("Read the queue"));
  await lane.tail;
  assert.equal(lane.observations()[0].missing.reason, "A typed message could not be saved.");
  fail = false;
  // Other words do not close it. The same words do.
  await lane.enqueue("and the inbox");
  assert.equal(lane.observations().length, 1);
  await lane.enqueue("Read the queue");
  assert.deepEqual(lane.observations(), []);
  assert.equal(lane.parts.length, 2);
});

test("a stop also forgets what was said about an error", async () => {
  const lane = new Intake(async (_, id) => id.cancel ? {} : { id, text: "words" }, 1);
  await lane.enqueue(1);
  lane.told("Claude couldn’t answer.");
  lane.miss("Audio skipped during speech.");
  lane.discard();
  assert.deepEqual(lane.observations(), []);
});

test("a request is open while its words are still being saved, until a stop", async () => {
  const hold = Promise.withResolvers();
  const lane = new Intake(async (_, id) => { await hold.promise; return { id, text: "words" }; }, 1);
  assert.equal(lane.open, false);
  const save = lane.enqueue(1);
  assert.equal(lane.open, true);
  assert.equal(lane.saving, 1);
  lane.discard();
  assert.equal(lane.open, false);
  const next = lane.enqueue(2);
  hold.resolve();
  await Promise.all([save, next]);
  assert.equal(lane.saving, 0);
  assert.deepEqual(lane.parts, [{ id: 2, text: "words" }]);
});

test("an answer cut by a sound goes on from where it stopped, synthesized once", async () => {
  const call = new AudioCall();
  const starts = [], fetched = [];
  let now = 10, playing;
  call.context = {
    state: "running",
    get currentTime() { return now; },
    decodeAudioData: async bytes => bytes,
    createBufferSource: () => playing = {
      connect() {},
      start(when, at) { starts.push(at); },
      stop() { this.onended(); },
    },
  };
  const wave = async part => { fetched.push(part); return part; };
  const text = "The first phrase is long. Then the second.";
  const controller = new AbortController();
  await assert.rejects(call.say(text, wave, controller.signal, () => {
    now += 2;
    queueMicrotask(() => controller.abort());
  }), { name: "AbortError" });
  assert.deepEqual(fetched, ["The first phrase is long.", " Then the second."]);
  // Two seconds in, less a moment. The rest follows as usual.
  const rest = call.say(text, wave, new AbortController().signal, () => queueMicrotask(() => playing.onended()), true);
  await rest;
  assert.deepEqual(starts, [0, 1.7, 0]);
  assert.deepEqual(fetched, ["The first phrase is long.", " Then the second.", " Then the second."]);
  // Another answer, or the same one without `resume`, starts from its beginning.
  call.cut = { part: "The first", buffer: "old", at: 1 };
  await call.say("Something else.", wave, new AbortController().signal, () => queueMicrotask(() => playing.onended()), true);
  assert.equal(starts.at(-1), 0);
  assert.equal(call.cut, null);
});
