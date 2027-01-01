"use strict";
// Model-free endpointer for local 16 kHz PCM. A short speech-like RMS
// burst starts recording; sustained quiet only ends a take after onset.
// This is not a semantic voice detector. The hard wall-clock deadline in
// the caller also covers devices that do not produce samples.
class VoiceSilenceDetector {
  constructor(silenceMs = 2000) {
    this.silenceMs = Math.min(5000, Math.max(750, Number(silenceMs) || 2000));
    this.totalMs = 0;
    this.quietMs = 0;
    this.speech = false;
  }
  push(samples, sampleRate = 16000) {
    if (!samples.length || sampleRate <= 0) {
      return {speech: this.speech, stop: false, noSpeech: false};
    }
    let energy = 0;
    for (const value of samples) energy += value * value;
    const ms = samples.length * 1000 / sampleRate;
    this.totalMs += ms;
    // Finite RMS threshold (~-38 dBFS); background noise can fool it.
    if (Math.sqrt(energy / samples.length) >= 0.012) {
      this.speech = true;
      this.quietMs = 0;
    } else if (this.speech) {
      this.quietMs += ms;
    }
    return {
      speech: this.speech,
      stop: this.speech && this.quietMs >= this.silenceMs,
      noSpeech: !this.speech && this.totalMs >= 10000,
    };
  }
}
