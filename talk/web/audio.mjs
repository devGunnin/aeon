// 40 ms frames. Ordinary speech can use a rolling lead-in. An answer must keep
// *everything* since playback, even a quiet "do not" seconds before onset.
export function detector(onStart, onEnd, confirmation = () => null, ready = () => {}) {
  let frames = [], loud = 0, quiet = 0, active = false, ticket;
  let floor = .003, steady = false, quietLead = true, peak = 0, hum = 0;
  const levels = [];
  function flush(reason) {
    const pcm = new Int16Array(frames.length * 640);
    frames.forEach((frame, index) => pcm.set(frame, index * 640));
    frames = [];
    active = reason === "chunk";
    quiet = loud = hum = 0;
    ticket = null;
    peak = 0;
    onEnd(pcm, reason);
  }
  // Even an abrupt, sustained rise (a fan starting) must eventually
  // count as background. Follow the quietest part of the last two seconds.
  const background = level => {
    levels.push(level);
    if (levels.length > 50) levels.shift();
    if (levels.length === 50) {
      floor = Math.min(...levels);
      // A constant hum leaves room for a softer voice. Keep that calibration
      // through the utterance. Fluctuating fans need a wider noise margin.
      if (!active && !loud) steady = floor >= .008 && levels.filter(v => v <= floor * 1.1).length >= 40;
    }
    return floor;
  };
  const hear = ({ samples, level }, playing) => {
    background(level);
    if (!active && !loud) {
      const next = confirmation();
      if (next !== ticket) { frames = []; quietLead = true; }
      ticket = next;
    }
    frames.push(samples);
    if (ticket && frames.length <= 4) {
      quietLead &&= level < .013;
      if (frames.length === 4 && quietLead) ready();
    }
    if (!active) {
      if (!ticket && frames.length > 20) frames.shift();
      const onset = ticket ? Math.max(.013, floor * 1.8) : Math.max(.009, floor * (steady ? 1.8 : 3));
      if (level > (playing ? Math.max(.028, floor * 3) : onset)) loud++;
      else loud = 0;
      // Allow 20 s to start, including an onset straddling the deadline.
      if (ticket && frames.length >= 500 && !loud) {
        onStart(ticket);
        return flush("timeout");
      }
      peak = loud ? Math.max(peak, level) : 0;
      if (loud < (playing ? 4 : 3)) return;
      active = true;
      onStart(ticket);
    }
    peak = Math.max(peak, level);
    // A long answer can raise the adaptive noise floor above speech.
    // During confirmation only real quiet counts toward the server’s tail.
    const silent = level <= Math.max(.008, floor * (ticket || (steady && frames.length < 50) ? 1.35 : 2)) && (!ticket || level < .013);
    quiet = silent ? quiet + 1 : 0;
    // A noisy endpoint is never a quiet tail. The worklet measures before
    // PCM conversion, which can round borderline noise below the server limit.
    hum = ticket && level < Math.min(.03, peak * .4) ? hum + 1 : 0;
    const noisy = hum >= 50 && levels.slice(-40).filter(v => v >= .013).length >= 15;
    if (noisy) flush("noisy");
    else if (quiet >= (ticket ? 40 : 15)) flush("quiet");
    else if (ticket && frames.length >= 750) flush("timeout");
    else if (frames.length >= 2250) flush("chunk"); // never treat a size limit as an endpoint
  };
  hear.background = background;
  hear.discard = () => {
    frames = [];
    quiet = loud = peak = hum = 0;
    active = false;
    ticket = null;
  };
  hear.finish = (reason = "finish") => {
    if (!active || ticket) return false;
    flush(reason);
    return true;
  };
  hear.recording = () => active;
  hear.confirming = () => !!(ticket || confirmation());
  return hear;
}

export function unfinished(text) {
  // Only a clear hesitation earns a longer wait.
  return /(?:^|[\s,])(um+|uh+|er+)[.,…]*$/i.test(text.trim());
}

// A cough, a breath or a bump often comes back as one of these sounds, once or twice.
// Alone it is neither a request nor an answer. "Mm-hmm" and "uh-huh" are a yes and stay
// words. So does a lone "A" right after Talk asked something, where it can be an option.
export function wordless(text, asked) {
  const sound = /^[^\p{L}\p{N}]*(?:(a+h*|u+h*|u+m+|e+[rh]+|h+m+|m+|o+h+|h+[au]+h*)(?:[^\p{L}\p{N}-]+\1)?[^\p{L}\p{N}]*)?$/iu.exec(text);
  return !!sound && !(asked && /^a$/i.test(sound[1] ?? ""));
}

// One lane per conversation. Its parts are the open request: the words the next
// question will carry. Talk shows the model nothing else that is still unanswered,
// so a stop only has to forget them. Only the Captain stops a request. Noise, a
// dropped frame, a failed save or leaving the page never costs the words already heard.
// Saves still on their way, by the request they were heard for.
const landing = new WeakMap();

export class Intake {
  constructor(api, dialogue) {
    this.api = api;
    this.dialogue = dialogue;
    this.tail = Promise.resolve();
    this.depth = 0;
    this.speech = 0;
    this.parts = [];
  }

  // Retyping can repair a single failed message, never a separate gap in the audio.
  miss(reason, typed) {
    if (!this.missing || (this.lost && !typed)) {
      this.missing = { after_parts: this.parts.length, reason };
      this.lost = typed;
    } else if (this.lost !== typed) this.lost = undefined;
  }

  told(say) {
    this.notice = { after_turn: this.parts.at(-1)?.id, said: say };
  }

  observations() {
    return this.missing || this.notice ? [{ tool: "app", missing: this.missing, notice: this.notice }] : [];
  }

  get saving() {
    return landing.get(this.parts) ?? 0;
  }

  // Words are waiting for an answer, or may still arrive.
  get open() {
    return this.parts.length > 0 || this.saving > 0;
  }

  // Retry only saves, conversation creation and stops. Reuse the segment.
  // `parts` is the request the save was made for, which may be gone before it starts.
  async upload(name, body, signal, owner, parts = this.parts) {
    for (let attempt = 0; ; attempt++) {
      try { return await this.api(name, body, signal, owner); }
      catch (err) {
        if (err.name !== "NetworkError" || attempt === 5) throw err;
        if (attempt) await new Promise(resolve => setTimeout(resolve, 2000));
        // Typed words end a read-back. A replaced save must not end a newer one.
        if (name === "type" && parts !== this.parts) throw err;
      }
    }
  }

  // Saves already queued still belong in the library. They find a new array
  // when they land, so they join neither this request nor the next.
  discard() {
    // Nothing waits for this. It only withdraws a reply saved just before the stop.
    const turns = this.parts.map(part => part.id);
    if (turns.length) this.upload("dialogues", { cancel: { dialogue: this.dialogue, turns } }).catch(() => {});
    // A replacement need not wait for an old typed save. Keep dialogue
    // creation and audio uploads in order.
    if (this.dialogue && !this.speech) this.tail = Promise.resolve();
    this.parts = [];
    this.focus = null;
    this.missing = this.notice = this.lost = undefined;
  }

  // Speech as PCM, or typed words as a string.
  enqueue(input, lease, reason) {
    const parts = this.parts;
    landing.set(parts, this.saving + 1);
    this.depth++;
    const segment = crypto.randomUUID();
    const typed = typeof input === "string";
    if (!typed) this.speech++;
    const job = this.tail.then(async () => {
      this.dialogue ??= (await this.upload("dialogues", "new")).id;
      const heard = typed ? await this.upload("type", { dialogue: this.dialogue, text: input, segment }, undefined, lease ?? null, parts) :
        await this.upload("hear?dialogue=" + this.dialogue + "&segment=" + segment, input, AbortSignal.timeout(60000), lease);
      // The library keeps a cough that came back as "Uh". The request does not.
      if (parts === this.parts && heard.text && (typed || !wordless(heard.text, this.asked))) parts.push(typed ? { ...heard, typed } : heard);
      // Only an open draft can have a missing middle or a cut-off ending. Don't
      // carry an isolated noise forward to the next, unrelated request.
      if (parts === this.parts && parts.length && !typed) {
        if (reason === "pause") this.miss("The microphone paused mid-phrase.");
        else if (!heard.text && input.length > 2 * 16000) this.miss("Several seconds of audio yielded no words.");
      }
      // Typed words that failed went back into the box. Sending them again closes their gap.
      if (parts === this.parts && typed && input === this.lost) this.missing = this.lost = undefined;
      return heard;
    }).finally(() => {
      landing.set(parts, landing.get(parts) - 1);
      this.depth--;
      if (!typed) this.speech--;
    });
    this.tail = job.catch(() => {
      if (parts !== this.parts) return;
      if (typed) this.miss("A typed message could not be saved.", input);
      else this.miss("About " + Math.ceil(input.length / 16000) + " seconds of speech could not be saved.");
    });
    return job;
  }
}

// A phrase is synthesized while the one before it plays, at about a third of the
// time it takes to say. One much longer than its predecessor leaves silence.
const room = before => before === undefined ? 180 : Math.min(180, Math.max(60, 2.5 * before.length));

// Keep the full wording in order, including punctuation, across synthesis calls.
export function phrases(text) {
  const result = [];
  while (text.length) {
    let end = text.slice(0, 180).search(/[.!?][”"']?\s/);
    if (!result.length && (end === -1 || end > 70)) {
      const pause = text.slice(12, 70).search(/[,;:]\s/);
      if (pause >= 0) end = pause + 12;
    }
    const limit = room(result.at(-1));
    if (result.length && (end === -1 ? text.length : end) > limit) {
      const pause = Math.max(...[", ", "; ", ": "].map(mark => text.lastIndexOf(mark, limit)));
      if (pause > 12) end = pause;
    }
    if (end > 0) {
      end += 1;
      if (/[”"']/.test(text[end])) end++;
    } else if (text.length > 180) {
      end = text.lastIndexOf(" ", 180);
      if (end < 60) end = 180;
    } else end = text.length;
    if (/[\uD800-\uDBFF]/.test(text[end - 1])) end--;
    const phrase = text.slice(0, end);
    text = text.slice(end);
    // Leave the first phrase short. Group adjacent fragments such as
    // "Choice. Merge." without changing any bytes of a ticketed review.
    const previous = result.at(-1);
    const punctuation = phrase.length < 24 && !/[\p{L}\p{N}]/u.test(phrase);
    const fits = result.length > 1 && previous.length + phrase.length <= Math.min(100, room(result.at(-2)));
    if (previous && (punctuation || fits)) result[result.length - 1] += phrase;
    else result.push(phrase);
  }
  return result;
}

// Reads worth having before the model is asked, by what the Captain said. A wrong guess costs
// milliseconds. A right one saves a whole model turn.
const NUMBERS = { one: 1, two: 2, three: 3, four: 4, five: 5, six: 6, seven: 7, eight: 8, nine: 9, ten: 10 };
// An item named by its title's words ("the icons item") is found among the titles the page
// already shows. Only one clear match counts; anything else is left to the model.
const PLAIN = new Set(("item work worker task agent this that with from into what when have does about " +
  "last thing first week mode sign page make made some more them then their also over once back side").split(" "));
function titleWords(text) {
  return (text.toLowerCase().match(/[a-z0-9]{4,}/g) ?? [])
    .map(word => word.replace(/s$/, "")).filter(word => !PLAIN.has(word));
}

function namedItem(said, items = []) {
  if (!items.length || /\b(retry|rerun|restart|stop|cancel|pause|resume|queue|reprioriti[sz]e|cards?|inbox|merge)\b/i.test(said)) return;
  const explicit = /\b(items?|work(?:er)?|task|job)\b/i.test(said);
  if (!explicit && /\b(usage|subscription|limits?|agents?|directives?|remember|memory|settings)\b/i.test(said)) return;
  return titleMatch(said, items, explicit ? 1 : 2);
}

export function titleMatch(said, items, minimum) {
  // Discard words shared by two titles. A question about two different
  // items, or a single generic word without an item reference, is ambiguous.
  const asked = new Set(titleWords(said));
  const owners = new Map();
  for (const item of items) {
    for (const word of new Set(titleWords(item.title))) {
      if (asked.has(word)) owners.set(word, owners.has(word) ? null : item);
    }
  }
  const hits = [...owners.values()].filter(Boolean);
  if (hits.length >= minimum && hits.every(item => item === hits[0])) return hits[0];
}

function itemReads(said, id) {
  const item = { tool: "item", id };
  if (/\b(files?|change[ds]?|diff|touch(ed|es)?)\b/i.test(said)) item.changes = true;
  if (/\b(log|steps?|last thing|latest|doing now|stuck|quiet)\b/i.test(said)) item.log = true;
  if (/\b(screenshots?|recordings?|videos?|assets?|evidence)\b/i.test(said)) return [item, { tool: "assets", id }];
  return [item];
}
export function likelyReads(text, focus, items) {
  const said = text.trim().replaceAll("’", "'");
  if (/\b(no|not|never|dont|without|except)\b|n't\b|["“”]/i.test(said) ||
      /\b(send|forward|relay|message|remind|pass (it|this|that) on)\b/i.test(said) ||
      /\b(tell(?! me\b)|ask|let)\b.*\b(orchestrator|agent|worker)\b/i.test(said)) return [];
  const numbered = /\b(card|item) (?:number )?#?(\d+|one|two|three|four|five|six|seven|eight|nine|ten)\b/i.exec(said);
  if (numbered) {
    const id = NUMBERS[numbered[2].toLowerCase()] || +numbered[2];
    if (!Number.isSafeInteger(id) || id < 1) return [];
    if (numbered[1].toLowerCase() === "item") return itemReads(said, id);
    const card = { tool: "card", id };
    if (/\b(change[ds]?|diff|lands?|risks?|risky|explain|how)\b/i.test(said)) card.evidence = true;
    // Only a whole request to read one card or its options can skip thinking.
    const form = said.replace(numbered[0], "CARD");
    if (/^(?:please )?(?:(?:read|list)(?: out| me)? (?:the )?(?:(?:options|choices) (?:on|for) )?(?:inbox )?CARD|what are (?:the |my )?(?:options|choices) (?:on|for) CARD)[.!?]?$/i.test(form)) {
      card.aloud = true;
      if (!/\b(options|choices)\b/i.test(form)) card.summary = true;
    }
    return [card];
  }
  if (focus && /^(?:yes[, ]+)?(?:repeat|read (?:it|the options) again|what are (?:my|the) options)[.!?]?$/i.test(said)) {
    return [{ tool: "card", id: focus.id, aloud: true }];
  }
  if (focus && /^(?:(?:answer|go) with |choose |pick |take )?(?:the )?(?:first|second|third|fourth|fifth|sixth|seventh)(?: option| one| choice)?[.!]?$/i.test(said)) {
    // An interrupted list needs a fresh read, never a guessed position.
    return [{ tool: "card", id: focus.id, aloud: !focus.complete }];
  }
  // The title's own words ("audit log export") say nothing about what is being asked.
  const named = namedItem(said, items);
  if (named) {
    const title = named.title.toLowerCase().match(/[a-z0-9]+/g);
    return itemReads(said.replace(/[a-z0-9]+/gi, word => title.includes(word.toLowerCase()) ? "" : word), named.id);
  }
  // The overview already holds the queue, the cards and the latest reply.
  if (/\b(catch me up|bring me up to (speed|date)|brief me|what did i miss|what have i missed|while i was (away|gone|out|asleep)|since (we|i) last (spoke|talked)|what'?s new|overview|how much (has|have|did) .{0,30}\bcost|\bspent\b|everything)\b/i.test(said)) {
    return [{ tool: "brief" }];
  }
  const pages = [];
  for (const [pattern, tool] of [
    [/\b(usage|subscription|quota|rate limit(ed)?|limits? (left|reset)|how much (claude|codex|agy) .{0,12}left)\b/i, "usage"],
    [/\b(agents?|workers?)\b.{0,40}\b(doing|working|busy|up to|running|stuck|quiet)\b|\bwho(?:'s| is) working\b|\bwhich model\b|\bwhat(?:'s| is) running\b|\brunning (?:right )?now\b/i, "agents"],
    [/\bdirectives?\b/i, "directives"],
    [/\b(memory|memories)\b|\baeon (\w+ )?remember(s|ed)?\b/i, "memory"],
    [/\b(screenshots?|recordings?|videos?|assets?|evidence|attachments?)\b/i, "assets"],
    [/\b(settings?|repos|repositories|calm mode|how many agents|agents? (can|may) run)\b/i, "settings"],
  ]) if (pattern.test(said)) pages.push({ tool });
  // The agents list names what is running, so it replaces the bare counts.
  const reads = pages, working = pages.some(page => page.tool === "agents");
  for (const [pattern, tool] of [
    [/\b(inbox|cards?|waiting (for|on) me|needs? me|(blocked|stuck) on me|decisions?|merge|options?)\b/i, "inbox"],
    [/\b(queue|queued|blocking|holding up|waiting on me)\b/i, "items"],
    [/\b(status|running|going on|progress|busy|working on|happened|fail(ed|ing|ure)?|blocked|stuck|stands|summary|work going|finished|done)\b/i, "status"],
    [/\borchestrator\b.{0,40}\b(say|said|says|answer|answered|reply|replied)\b|\brepl(y|ies) from (the )?orchestrator\b/i, "chat"],
  ]) if (pattern.test(said) && !(tool === "status" && working)) reads.push({ tool });
  return reads.slice(0, 2);
}

export class AudioCall {
  constructor(onStart, onEnd, level, lost, confirmation, broken = () => {}, ready) {
    this.hear = detector(onStart, onEnd, confirmation, ready);
    this.level = level;
    this.lost = lost;
    this.broken = broken;
  }

  async open(signal) {
    if (!navigator.mediaDevices?.getUserMedia) {
      throw Error("Open the private HTTPS link or use the host’s loopback address.");
    }
    this.context = new AudioContext();
    signal.addEventListener("abort", () => this.close(), { once: true });
    this.context.onstatechange = () => {
      if (this.ready && this.context.state !== "running") this.lost("Audio paused. Tap the mic to resume.");
    };
    await this.context.resume();
    signal.throwIfAborted();
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
      video: false,
    });
    if (signal.aborted) {
      stream.getTracks().forEach(track => track.stop());
      return;
    }
    this.stream = stream;
    stream.getAudioTracks()[0].onmute = () => this.lost("Microphone muted. Check activity before retrying.");
    stream.getAudioTracks()[0].onended = () => this.lost("Microphone disconnected. Tap the mic to reconnect.");
    await this.context.audioWorklet.addModule("/worklet.js");
    signal.throwIfAborted();
    const processor = new AudioWorkletNode(this.context, "talk", {
      numberOfOutputs: 0, channelCount: 1, channelCountMode: "explicit",
    });
    processor.onprocessorerror = () => this.lost("Audio stopped. Tap the mic to reconnect.");
    const watchdog = setInterval(() => {
      if (!this.ready) return;
      this.last ??= performance.now();
      if (performance.now() - this.last > 5000) this.lost("Audio stopped. Check activity before retrying.");
    }, 500);
    signal.addEventListener("abort", () => clearInterval(watchdog), { once: true });
    processor.port.onmessage = ({ data }) => {
      if (signal.aborted) return;
      if (this.ready) this.receive(data, performance.now());
      else if (data.level > .013) this.early = true;
    };
    this.context.createMediaStreamSource(stream).connect(processor);
  }

  receive(data, now) {
    // A busy page can deliver frames late or drop some. Ordinary speech keeps
    // what arrived. Only a decision requires complete and timely audio.
    const skipped = this.sequence !== undefined && data.sequence !== this.sequence + 1;
    const broken = (this.guard || this.hear.confirming()) && (skipped || now - this.last > 500);
    this.sequence = data.sequence;
    this.last = now;
    if (broken) {
      this.hear.discard();
      return this.broken(true);
    }
    // Include a gap in the rolling lead-in, even if it erased the first word.
    if (skipped) this.gapUntil = data.sequence + 20;
    if (data.sequence < this.gapUntil && this.hear.recording()) {
      this.gapUntil = undefined;
      this.broken(false);
    }
    this.level(data.level);
    if (this.guard) {
      this.guard(data.level);
      this.onQuietFrame?.();
    } else this.hear(data, !!this.source);
  }

  drain(signal) {
    let quiet = 0, frames = 0;
    return new Promise((resolve, reject) => {
      const abort = () => { this.guard = null; reject(signal.reason); };
      signal.addEventListener("abort", abort, { once: true });
      this.guard = level => {
        // Prompt even over sustained noise, but don't feed a long tail of
        // a cancelled answer into the ordinary speech detector. Steady noise
        // must become background, or the microphone would never reopen.
        quiet = level < Math.max(.013, this.hear.background(level) * 1.35) ? quiet + 1 : 0;
        if (++frames === 75) resolve();
        if (quiet < 12) return;
        this.guard = null;
        signal.removeEventListener("abort", abort);
        resolve();
      };
    });
  }

  // The finger on the button is the answer. Only speech should stop a hold,
  // not the sound of that finger landing or steady noise in the room.
  whileHeld(stop) {
    let loud = 0;
    this.guard = level => {
      loud = level > Math.max(.013, this.hear.background(level) * 1.8) ? loud + 1 : 0;
      if (loud === 3) stop();
    };
  }

  // Count actual microphone frames, never a timer on a suspended page.
  quiet(signal) {
    return new Promise((resolve, reject) => {
      let count = 0;
      const abort = () => { this.onQuietFrame = null; reject(signal.reason); };
      signal.addEventListener("abort", abort, { once: true });
      this.onQuietFrame = () => {
        if (++count < 42) return;
        signal.removeEventListener("abort", abort);
        this.onQuietFrame = null;
        resolve();
      };
    });
  }

  // `resume` continues an answer a sound cut off. When that sound held no words, the cut
  // phrase goes on from where it stopped, less a moment, with no second synthesis.
  async say(text, fetchWave, signal, playing, resume) {
    const cut = resume && this.cut && text.startsWith(this.cut.part) ? this.cut : null;
    this.cut = null;
    const parts = cut ? [cut.part, ...phrases(text.slice(cut.part.length))] : phrases(text);
    // At most one phrase ahead. Decode concurrently with playback and stop on barge-in.
    const load = part => fetchWave(part).then(bytes => this.context.decodeAudioData(bytes))
      .then(buffer => ({ buffer }), error => ({ error }));
    let next = cut ? Promise.resolve(cut) : load(parts[0]);
    let offset = 0;
    for (const part of parts.keys()) {
      const { buffer, error, at = 0 } = await next;
      signal.throwIfAborted();
      if (error) throw error;
      if (this.context.state !== "running") throw Error("Audio paused. Tap the mic to reconnect.");
      const source = this.context.createBufferSource();
      source.buffer = buffer;
      source.connect(this.context.destination);
      this.source = source;
      const started = this.context.currentTime - at;
      const stop = () => {
        source.stop();
        this.cut = { part: parts[part], buffer, at: Math.max(0, this.context.currentTime - started - .3) };
      };
      signal.addEventListener("abort", stop, { once: true });
      const done = new Promise(resolve => { source.onended = resolve; });
      this.started = started;
      source.start(0, at);
      playing(parts[part], offset);
      offset += parts[part].length;
      if (part + 1 < parts.length) next = load(parts[part + 1]);
      await done;
      signal.removeEventListener("abort", stop);
      if (this.source === source) this.source = null;
      signal.throwIfAborted();
    }
  }

  close() {
    this.ready = false;
    this.stream?.getTracks().forEach(track => track.stop());
    this.context?.close().catch(() => {});
  }
}
