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
  hear.finish = () => {
    if (!active || ticket) return false;
    flush("finish");
    return true;
  };
  hear.recording = () => active;
  hear.confirming = () => !!(ticket || confirmation());
  return hear;
}

export function unfinished(text) {
  // Only a clear hesitation should bypass the model. Even "A" can be an option.
  return /(?:^|[\s,])(um+|uh+|er+)[.,…]*$/i.test(text.trim());
}

// One lane per conversation. Speech can interrupt a reply but cannot cancel
// the first dialogue creation, reorder saves or hide an earlier failure.
export class Intake {
  constructor(api, dialogue, cancellations = new Map()) {
    this.api = api;
    this.dialogue = dialogue;
    this.tail = Promise.resolve();
    this.depth = 0;
    this.parts = [];
    this.uploading = null;
    this.cancellations = cancellations;
  }

  // Saves already queued still belong in the library. Keep them out of
  // both the next request and interrupted-send recovery in recent history.
  discard(typed) {
    this.cancel(this.parts, this.uploading ? [this.uploading] : [], typed);
    this.parts = [];
    this.focus = null;
    this.gap = false;
  }

  get missed() {
    return this.cancellations.get(this.dialogue)?.turns ?? [];
  }

  get stoppedSegments() {
    return this.cancellations.get(this.dialogue)?.segments ?? [];
  }

  // Talk stores this for later pages and conversations. Nothing waits for it,
  // because the next request repeats any unacknowledged stops.
  cancel(parts, segments = [], typed) {
    if (typed?.part && !parts.includes(typed.part)) parts = [...parts, typed.part];
    if (typed && !typed.part) {
      segments.push(typed.segment);
      typed.saved?.then(part => this.cancel([part]), () => {});
    }
    if (!this.dialogue || !(parts.length || segments.length)) return;
    const turns = parts.map(part => part.id);
    this.cancellations.set(this.dialogue, {
      turns: [...this.missed, ...turns].slice(-60),
      segments: [...this.stoppedSegments, ...segments].slice(-60),
    });
    this.api("dialogues", { cancel: { dialogue: this.dialogue, turns, segments } }).then(() => {
      const pending = this.missed.filter(id => !turns.includes(id));
      const unsaved = this.stoppedSegments.filter(id => !segments.includes(id));
      if (pending.length || unsaved.length) this.cancellations.set(this.dialogue, {turns:pending, segments:unsaved});
      else this.cancellations.delete(this.dialogue);
    }).catch(() => {});
  }

  enqueue(pcm, reason, lease) {
    // Always transcribe, even a soft "stop". Only an empty, isolated
    // automatic endpoint can be noise. Never bridge a gap between words.
    const isolated = reason === "quiet" && !this.depth && !this.parts.length;
    if (this.depth >= 8) {
      this.gap = true;
      return Promise.reject(Error("Speech is backing up. Please repeat the last part."));
    }
    const parts = this.parts;
    this.depth++;
    const id = crypto.randomUUID();
    const job = this.tail.then(async () => {
      this.dialogue ??= (await this.api("dialogues", "new")).id;
      // A tap during creation or while queued couldn't name this upload yet.
      this.uploading = id;
      if (parts !== this.parts) this.cancel([], [id]);
      const url = "hear?dialogue=" + this.dialogue + "&segment=" + id;
      const heard = await this.api(url, pcm, AbortSignal.timeout(60000), lease);
      if (parts !== this.parts) {
        if (heard.text) this.cancel([heard]);
      } else if (heard.text) parts.push(heard);
      else if (!isolated || this.depth > 1) this.gap = true;
      return heard;
    }).finally(() => { this.depth--; this.uploading = null; });
    this.tail = job.catch(() => { if (parts === this.parts) this.gap = true; });
    return job;
  }
}

// Keep the full wording in order, including punctuation, across synthesis calls.
export function phrases(text) {
  const result = [];
  while (text.length) {
    let end = text.slice(0, 180).search(/[.!?][”"']?\s/);
    if (!result.length && (end === -1 || end > 70)) {
      const pause = text.slice(12, 70).search(/[,;:]\s/);
      if (pause >= 0) end = pause + 12;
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
    const fits = result.length > 1 && previous.length + phrase.length <= 100;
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
  constructor(onStart, onEnd, level, lost, confirmation, skipped = () => {}, ready) {
    this.hear = detector(onStart, onEnd, confirmation, ready);
    this.level = level;
    this.lost = lost;
    this.skipped = skipped;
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
    // A busy page can deliver an entire run of frames late. Keep them if
    // consecutive. A decision additionally requires timely audio.
    const skipped = this.sequence !== undefined && data.sequence !== this.sequence + 1;
    const broken = (this.guard || this.hear.confirming()) && (skipped || now - this.last > 500);
    this.sequence = data.sequence;
    this.last = now;
    if (broken) {
      this.hear.discard();
      return this.skipped(true);
    }
    if (skipped) this.skipped(false);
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

  async say(text, fetchWave, signal, playing) {
    const parts = phrases(text);
    // At most one phrase ahead. Decode concurrently with playback and stop on barge-in.
    const load = part => fetchWave(part).then(bytes => this.context.decodeAudioData(bytes))
      .then(buffer => ({ buffer }), error => ({ error }));
    let next = load(parts[0]);
    let offset = 0;
    for (const part of parts.keys()) {
      const { buffer, error } = await next;
      signal.throwIfAborted();
      if (error) throw error;
      if (this.context.state !== "running") throw Error("Audio paused. Tap the mic to reconnect.");
      const source = this.context.createBufferSource();
      source.buffer = buffer;
      source.connect(this.context.destination);
      this.source = source;
      const stop = () => source.stop();
      signal.addEventListener("abort", stop, { once: true });
      const done = new Promise(resolve => { source.onended = resolve; });
      this.started = this.context.currentTime;
      source.start();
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
