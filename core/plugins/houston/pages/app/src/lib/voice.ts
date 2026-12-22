/** The wire of `/api/voice` (docs/harness-chat/API.md § The voice WebSocket). */
type Answer =
  | { t: 'ready' }
  | { t: 'partial'; text: string }
  | { t: 'final'; text: string }
  | { t: 'error'; code: string; detail: string };

export interface VoiceEvents {
  /** Dictation listens. */
  ready(): void;
  /** The whole text so far. */
  partial(text: string): void;
  /** The tidied text. The recording is over. */
  final(text: string): void;
  /** The recording is over with no text. */
  fail(message: string, code: string): void;
  /** The loudness of the last 100 ms, 0 to 1. */
  level(level: number): void;
}

/** After the stop, how long the final text may take. */
const FINISH_MS = 15_000;
/** Sent before the socket opens or the dictation listens. The server keeps 10 s. */
const KEEP_FRAMES = 100;

export function errorMessage(code: string, detail = ''): string {
  switch (code) {
    case 'signed_out': return "The dictation's sign-in has ended. Use the keyboard's dictation instead.";
    case 'busy': return 'Another recording is running. Try again in a moment.';
    case 'too_long': return 'A recording is at most 10 minutes.';
    case 'silent': return 'No speech was heard.';
    case 'mic': return detail || 'The microphone is not available.';
    default: return detail ? `Dictation failed: ${detail}` : 'Dictation failed.';
  }
}

/** One recording: the microphone to Houston's voice socket, and the words back. */
export class Recording {
  private ws!: WebSocket;
  private ctx: AudioContext | null = null;
  private stream: MediaStream | null = null;
  private frames: ArrayBuffer[] = [];
  private done = false;
  private finishing: ReturnType<typeof setTimeout> | undefined;

  private constructor(private ev: VoiceEvents) {}

  /** The socket opens once the microphone runs, so the dictation is not held while the browser asks. */
  private open(): void {
    const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
    this.ws = new WebSocket(`${scheme}://${location.host}/api/voice`);
    this.ws.binaryType = 'arraybuffer';
    this.ws.onopen = () => this.flush();
    this.ws.onmessage = (e) => this.receive(e.data);
    this.ws.onclose = () => this.end(errorMessage('failed', 'the connection closed'), 'failed');
  }

  /** Open the socket and the microphone. A refused microphone fails here. */
  static async start(ev: VoiceEvents): Promise<Recording> {
    const r = new Recording(ev);
    try {
      r.stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
      r.ctx = new AudioContext();
      await r.ctx.audioWorklet.addModule(new URL('voice-worklet.js', document.baseURI).href);
      const node = new AudioWorkletNode(r.ctx, 'houston-capture', { numberOfOutputs: 0 });
      node.port.onmessage = (m: MessageEvent<{ pcm: ArrayBuffer; level: number }>) => {
        r.ev.level(m.data.level);
        r.send(m.data.pcm);
      };
      r.ctx.createMediaStreamSource(r.stream).connect(node);
    } catch (e) {
      r.release();
      const denied = e instanceof DOMException && (e.name === 'NotAllowedError' || e.name === 'SecurityError');
      throw new Error(errorMessage('mic', denied ? 'The microphone is blocked for this page.' : 'The microphone is not available.'));
    }
    r.open();
    return r;
  }

  private send(pcm: ArrayBuffer): void {
    if (this.done) return;
    if (this.ws.readyState === WebSocket.OPEN) this.ws.send(pcm);
    else {
      this.frames.push(pcm);
      if (this.frames.length > KEEP_FRAMES) this.frames.shift();
    }
  }

  private flush(): void {
    for (const f of this.frames.splice(0)) this.ws.send(f);
  }

  private receive(data: unknown): void {
    let a: Answer;
    try { a = JSON.parse(String(data)); } catch { return; }
    if (a.t === 'ready') this.ev.ready();
    else if (a.t === 'partial') this.ev.partial(a.text);
    else if (a.t === 'final') this.end(null, '', a.text);
    else if (a.t === 'error') this.end(errorMessage(a.code, a.detail), a.code);
  }

  /** Stop recording and wait for the final text. */
  stop(): void {
    if (this.done) return;
    this.release();
    if (this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify({ op: 'stop' }));
      this.finishing = setTimeout(() => this.end(errorMessage('failed', 'it took too long'), 'failed'), FINISH_MS);
    } else {
      this.ws.addEventListener('open', () => {
        this.ws.send(JSON.stringify({ op: 'stop' }));
        this.finishing = setTimeout(() => this.end(errorMessage('failed', 'it took too long'), 'failed'), FINISH_MS);
      });
    }
  }

  /** Throw the recording away. */
  cancel(): void {
    if (this.done) return;
    this.done = true;
    this.release();
    if (this.ws.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify({ op: 'cancel' }));
    this.ws.onclose = null;
    this.ws.close();
  }

  private release(): void {
    this.stream?.getTracks().forEach((t) => t.stop());
    void this.ctx?.close();
    this.stream = null;
    this.ctx = null;
  }

  private end(error: string | null, code: string, text = ''): void {
    if (this.done) return;
    this.done = true;
    clearTimeout(this.finishing);
    this.release();
    this.ws.onclose = null;
    this.ws.close();
    if (error === null) this.ev.final(text);
    else this.ev.fail(error, code);
  }
}
