// Runs in the audio thread: the microphone's samples become 16 kHz mono s16le, in blocks of about
// 100 ms, posted with the block's loudness. The file ships as it is, because the page's policy
// allows no inline or blob script.
const RATE = 16000;
const BLOCK = 1600;

class Capture extends AudioWorkletProcessor {
  constructor() {
    super();
    this.step = sampleRate / RATE;
    this.phase = 0;
    this.sum = 0;
    this.count = 0;
    this.out = new Int16Array(BLOCK);
    this.n = 0;
    this.peak = 0;
  }

  process(inputs) {
    const channel = inputs[0] && inputs[0][0];
    if (!channel) return true;
    for (let i = 0; i < channel.length; i++) {
      this.sum += channel[i];
      this.count++;
      this.phase++;
      if (this.phase < this.step) continue;
      this.phase -= this.step;
      const v = Math.max(-1, Math.min(1, this.sum / this.count));
      this.sum = 0;
      this.count = 0;
      this.peak = Math.max(this.peak, Math.abs(v));
      this.out[this.n++] = v < 0 ? v * 0x8000 : v * 0x7fff;
      if (this.n === BLOCK) {
        this.port.postMessage({ pcm: this.out.buffer, level: this.peak }, [this.out.buffer]);
        this.out = new Int16Array(BLOCK);
        this.n = 0;
        this.peak = 0;
      }
    }
    return true;
  }
}

registerProcessor('houston-capture', Capture);
