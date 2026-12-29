// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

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

// The same windowed-sinc low-pass as the desktop app. Drawing straight lines
// between 8 kHz samples leaves images above 4 kHz, which sound harsh.
const TAPS = 32;
const CUTOFF = 0.45; // just under half of 8 kHz, as a fraction of it
const PHASES = 256;
const FILTER = Array.from({ length: PHASES }, (_, p) => {
  const taps = Float32Array.from({ length: TAPS }, (__, i) => {
    const x = i - (TAPS / 2 - 1) - p / PHASES;
    const t = 2 * Math.PI * CUTOFF * x;
    const sinc = Math.abs(x) < 1e-9 ? 1 : Math.sin(t) / t;
    return sinc * (0.54 + 0.46 * Math.cos((2 * Math.PI * x) / TAPS));
  });
  const weight = taps.reduce((a, b) => a + b, 0);
  return taps.map((v) => v / weight);
});

class Playback extends AudioWorkletProcessor {
  constructor() {
    super();
    this.queue = [];
    this.at = 0;
    this.playing = false;
    this.waited = 0;
    this.history = new Float32Array(TAPS);
    this.acc = 0;
    // Samples held back before playing. It grows each time the sound runs dry.
    this.target = 960; // 120 ms
    this.idle = 0;
    this.reset();
    this.port.onmessage = (e) => {
      if (this.heard) {
        this.gap = Math.max(this.gap, currentTime - this.arrived);
        // It ran dry and more of the same sound turned up: too little in hand.
        if (this.ranDry) {
          this.dry += 1;
          this.target = Math.min(this.target + 320, 3200);
        }
      }
      this.heard += e.data.length;
      this.arrived = currentTime;
      this.ranDry = false;
      for (const s of e.data) this.queue.push(s / 32768);
      // No more than 0.8 s behind.
      if (this.queue.length - this.at > 6400) this.at = this.queue.length - 6400;
    };
  }

  // The figures for one stretch of received sound.
  reset() {
    this.heard = 0;
    this.gap = 0;
    this.dry = 0;
    this.arrived = 0;
    this.ranDry = false;
  }

  pull() {
    const queued = this.queue.length - this.at;
    if (!this.playing) {
      if (queued > 0) this.waited += 1;
      else if (this.heard && (this.idle += 1) >= 8000) {
        // A second of nothing: that sound is over.
        this.port.postMessage({
          seconds: this.heard / 8000,
          wait: Math.round(this.gap * 1000),
          dry: this.dry,
          buffer: this.target / 8,
          rate: sampleRate,
        });
        this.reset();
      }
      // Enough in hand, or waited that long for a short sound.
      if (queued < this.target && this.waited < this.target) return 0;
      this.playing = true;
      this.waited = 0;
    }
    if (queued <= 0) {
      this.playing = false;
      this.ranDry = true;
      this.idle = 0;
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
    for (let i = 0; i < channels[0].length; i++) {
      this.acc += 8000;
      while (this.acc >= sampleRate) {
        this.acc -= sampleRate;
        this.history.copyWithin(0, 1);
        this.history[TAPS - 1] = this.pull();
      }
      const taps = FILTER[Math.floor((this.acc / sampleRate) * PHASES)];
      let v = 0;
      for (let k = 0; k < TAPS; k++) v += this.history[k] * taps[k];
      for (const c of channels) c[i] = v;
    }
    return true;
  }
}

registerProcessor('capture', Capture);
registerProcessor('playback', Playback);
