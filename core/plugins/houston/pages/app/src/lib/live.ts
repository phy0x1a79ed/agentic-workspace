import type { LivePush } from './types';

const HIDDEN_LIMIT_MS = 60_000;
const BACKOFF_MS = [500, 1000, 2000, 4000, 8000, 15000, 30000];

interface Watch { node: string; id: string; after: string }

/**
 * The one WebSocket to `/api/live`. It reconnects with backoff, at once when the page comes back
 * or the network returns, and sends the current watch again with the last `end` it saw.
 * A page hidden for over a minute lets go of the connection until it is shown again.
 */
export class Live {
  private ws: WebSocket | null = null;
  private attempt = 0;
  private retry: ReturnType<typeof setTimeout> | undefined;
  private hiddenTimer: ReturnType<typeof setTimeout> | undefined;
  private watching: Watch | null = null;
  private asleep = false;

  constructor(private onPush: (push: LivePush) => void, private checkSignIn: () => void) {
    document.addEventListener('visibilitychange', () => this.visibility());
    window.addEventListener('online', () => this.connectNow());
    window.addEventListener('pageshow', () => this.connectNow());
  }

  start(): void {
    if (document.hidden) this.asleep = true;
    else this.connect();
  }

  watch(node: string, id: string, after: string): void {
    this.watching = { node, id, after };
    this.sendWatch();
  }

  unwatch(): void {
    this.watching = null;
    this.send({ op: 'unwatch' });
  }

  private visibility(): void {
    clearTimeout(this.hiddenTimer);
    if (document.hidden) {
      this.hiddenTimer = setTimeout(() => this.sleep(), HIDDEN_LIMIT_MS);
    } else {
      this.connectNow();
    }
  }

  private sleep(): void {
    this.asleep = true;
    clearTimeout(this.retry);
    this.ws?.close();
  }

  private connectNow(): void {
    this.asleep = false;
    if (this.ws && this.ws.readyState <= WebSocket.OPEN) return;
    this.attempt = 0;
    clearTimeout(this.retry);
    this.connect();
  }

  private connect(): void {
    const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
    const ws = new WebSocket(`${scheme}://${location.host}/api/live`);
    this.ws = ws;
    let opened = false;
    ws.onopen = () => {
      opened = true;
      this.attempt = 0;
      this.sendWatch();
    };
    ws.onmessage = (e) => this.receive(e.data);
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      if (!opened) this.checkSignIn();
      if (this.asleep) return;
      const wait = BACKOFF_MS[Math.min(this.attempt++, BACKOFF_MS.length - 1)];
      this.retry = setTimeout(() => this.connect(), wait * (0.8 + Math.random() * 0.4));
    };
  }

  private receive(data: unknown): void {
    let push: LivePush;
    try { push = JSON.parse(String(data)); } catch { return; }
    const w = this.watching;
    if (push.t === 'conv' && w && push.node === w.node && push.id === w.id) w.after = push.end;
    this.onPush(push);
  }

  private sendWatch(): void {
    const w = this.watching;
    if (w) this.send({ op: 'watch', node: w.node, id: w.id, after: w.after });
  }

  private send(msg: object): void {
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(msg));
  }
}
