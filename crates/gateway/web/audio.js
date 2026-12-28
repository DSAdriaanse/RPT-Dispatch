// The browser's half of the audio: the microphone down to 8 kHz, and what the
// gateway sends up to the device's rate, with a little held back for jitter.

class Capture extends AudioWorkletProcessor {
  constructor() {
    super();
    this.sum = 0;
    this.count = 0;
    this.acc = 0;
    this.out = new Int16Array(160);
    this.filled = 0;
  }

  process(inputs) {
    const input = inputs[0][0];
    if (!input) return true;
    for (const s of input) {
      this.sum += s;
      this.count += 1;
      this.acc += 8000;
      if (this.acc < sampleRate) continue;
      this.acc -= sampleRate;
      const v = Math.max(-1, Math.min(1, this.sum / this.count));
      this.out[this.filled++] = Math.round(v * 32767);
      this.sum = this.count = 0;
      if (this.filled === 160) {
        this.port.postMessage(this.out.slice());
        this.filled = 0;
      }
    }
    return true;
  }
}

class Playback extends AudioWorkletProcessor {
  constructor() {
    super();
    this.queue = [];
    this.at = 0;
    this.playing = false;
    this.waited = 0;
    this.last = 0;
    this.next = 0;
    this.phase = 1;
    this.port.onmessage = (e) => {
      for (const s of e.data) this.queue.push(s / 32768);
      // No more than half a second behind.
      if (this.queue.length - this.at > 4000) this.at = this.queue.length - 4000;
    };
  }

  pull() {
    const queued = this.queue.length - this.at;
    if (!this.playing) {
      if (queued > 0) this.waited += 1;
      // 60 ms in hand, or waited that long for a short sound.
      if (queued < 480 && this.waited < 480) return 0;
      this.playing = true;
      this.waited = 0;
    }
    if (queued <= 0) {
      this.playing = false;
      this.queue = [];
      this.at = 0;
      return 0;
    }
    const s = this.queue[this.at++];
    if (this.at > 8000) {
      this.queue.splice(0, this.at);
      this.at = 0;
    }
    return s;
  }

  process(_, outputs) {
    const channels = outputs[0];
    const step = 8000 / sampleRate;
    for (let i = 0; i < channels[0].length; i++) {
      this.phase += step;
      if (this.phase >= 1) {
        this.phase -= 1;
        this.last = this.next;
        this.next = this.pull();
      }
      const v = this.last + (this.next - this.last) * this.phase;
      for (const c of channels) c[i] = v;
    }
    return true;
  }
}

registerProcessor('capture', Capture);
registerProcessor('playback', Playback);
