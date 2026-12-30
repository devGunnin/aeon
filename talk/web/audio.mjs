// 40 ms frames from the audio thread. Keep a short lead-in for soft consonants,
// require sustained energy for barge-in, and follow the room's noise floor.
export function detector(onStart, onEnd, confirmation = () => null) {
  let frames = [];
  let active = false;
  let loud = 0;
  let quiet = 0;
  let floor = .003;
  let ticket, frameTicket;
  const hear = ({ samples, level }, playing) => {
    if (!active && !loud) {
      const current = confirmation();
      // A confirmation recording must not include lead-in from the readback itself.
      if (current !== frameTicket) frames = [];
      frameTicket = current;
    }
    frames.push(samples);
    if (!active) {
      if (frames.length > 10) frames.shift();
      if (level > Math.max(playing ? .028 : .013, floor * 3)) {
        if (!loud) ticket = frameTicket;
        loud++;
      } else {
        loud = 0;
        floor += (Math.min(.02, level) - floor) * .06;
      }
      if (loud < (playing ? 4 : 3)) return;
      active = true;
      onStart(ticket);
    }
    quiet = level > Math.max(.008, floor * 2) ? 0 : quiet + 1;
    if (quiet < 15 && frames.length < 2999) return;
    const pcm = new Int16Array(frames.length * 640);
    frames.forEach((frame, index) => pcm.set(frame, index * 640));
    frames = [];
    active = false;
    quiet = loud = 0;
    onEnd(pcm);
  };
  return hear;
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
    if (phrase.length < 24 && !/[\p{L}\p{N}]/u.test(phrase) && result.length) result[result.length - 1] += phrase;
    else result.push(phrase);
  }
  return result;
}

// Reads worth having before the model is asked, by what the Captain said. A wrong guess costs
// milliseconds. A right one saves a whole model turn.
export function likelyReads(text) {
  // Only prefetch for a direct read request. A handoff can name the same lists,
  // and a negative instruction must not cause the data to be fetched.
  if (!/^(what|which|how many|show|read|list|tell me)\b/i.test(text.trim()) ||
      /\b(not|never|don't|dont|without|except)\b/i.test(text)) return [];
  return [
    [/\b(inbox|cards|waiting (for|on) me|need(s)? me)\b/i, "inbox"],
    [/\b(status|running|going on|progress|busy|working on)\b/i, "status"],
    [/\borchestrator (say|said|answer|answered|reply|replied)\b|\brepl(y|ies) from (the )?orchestrator\b/i, "chat"],
    [/\b(queue|queued)\b/i, "items"],
  ].filter(([pattern]) => pattern.test(text)).map(([, tool]) => ({ tool })).slice(0, 2);
}

export class AudioCall {
  constructor(onStart, onEnd, level, lost, confirmation) {
    this.hear = detector(onStart, onEnd, confirmation);
    this.level = level;
    this.lost = lost;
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
    stream.getAudioTracks()[0].onended = () => this.lost("Microphone disconnected. Tap the mic to reconnect.");
    await this.context.audioWorklet.addModule("/worklet.js");
    signal.throwIfAborted();
    const processor = new AudioWorkletNode(this.context, "talk", {
      numberOfOutputs: 0, channelCount: 1, channelCountMode: "explicit",
    });
    processor.onprocessorerror = () => this.lost("Audio stopped. Tap the mic to reconnect.");
    processor.port.onmessage = ({ data }) => {
      if (!this.ready || signal.aborted) return;
      this.level(data.level);
      this.hear(data, !!this.source);
    };
    this.context.createMediaStreamSource(stream).connect(processor);
  }

  async say(text, fetchWave, signal, playing) {
    const parts = phrases(text);
    // At most one phrase ahead. Decode concurrently with playback and stop on barge-in.
    const load = part => fetchWave(part).then(bytes => this.context.decodeAudioData(bytes))
      .then(buffer => ({ buffer }), error => ({ error }));
    let next = load(parts[0]);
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
      source.start();
      playing(parts[part]);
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
