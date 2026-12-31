// Runs on the browser's audio thread while dictation listens: converts the microphone's rate
// to the 16 kHz Parakeet takes, and hands the sound over in 40 ms blocks with how loud each is.
const RATE = 16_000;
const BLOCK = 640;

class Down extends AudioWorkletProcessor {
  sequence = 0;
  block = new Int16Array(BLOCK);
  filled = 0;
  energy = 0;
  // One sample out is the mean of those in since the last: `sampleRate / RATE` of them.
  sum = 0;
  count = 0;
  due = 0;

  process([input]) {
    const channel = input[0];
    if (!channel) {
      this.sequence++;
      return true;
    }
    for (const sample of channel) {
      this.sum += sample;
      this.count += 1;
      this.due += RATE / sampleRate;
      if (this.due < 1) continue;
      // Call-mode headsets can supply 8 kHz. Repeat samples to keep time.
      while (this.due >= 1) {
        this.due -= 1;
        this.give(this.sum / this.count);
      }
      this.sum = this.count = 0;
    }
    return true;
  }

  give(sample) {
    this.energy += sample * sample;
    this.block[this.filled++] = Math.max(-1, Math.min(1, sample)) * 32767;
    if (this.filled < BLOCK) return;
    const level = Math.sqrt(this.energy / BLOCK);
    this.port.postMessage({ samples: this.block, level, sequence: this.sequence++ }, [this.block.buffer]);
    this.block = new Int16Array(BLOCK);
    this.filled = this.energy = 0;
  }
}

registerProcessor("talk", Down);
