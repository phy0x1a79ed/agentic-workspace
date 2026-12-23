import { ApiError, type Api } from '../lib/api';
import type { Delivery } from './draft';
import type { ConvPage, Item, LiveText, LivePush, Queued, RunState } from '../lib/types';

const PAGE = 60;

export interface Pending { key: number; text: string; dictated: boolean; deliver: Delivery; at: number; after: string | null; status: 'sending' | 'sent' | 'feedback' | 'failed'; error?: string }

type News = Omit<ConvPage, 'start'>;

/** Whether `text` is one of the waiting messages that went in together as `said`. */
const holds = (said: string, text: string) => `\n\n${said.trim()}\n\n`.includes(`\n\n${text}\n\n`);

/** One session's conversation: the last page, older pages on request, and the live follow. */
export class Conversation {
  items = $state.raw<Item[]>([]);
  start = $state<string | null>(null);
  state = $state<RunState>('unknown');
  queued = $state.raw<Queued[]>([]);
  live = $state.raw<LiveText[]>([]);
  model = $state<string | null>(null);
  effort = $state<string | null>(null);
  context = $state<ConvPage['context']>(null);
  task = $state<string | null>(null);
  agents = $state(0);
  loaded = $state(false);
  error = $state('');
  pending = $state.raw<Pending[]>([]);

  private index = new Map<string, number>();
  private off: () => void;
  private closed = false;
  private unreached = false;
  private seq = 0;

  /** `said` is the message that started the session, shown until the transcript holds it. */
  constructor(private api: Api, readonly node: string, readonly id: string, said?: { text: string; dictated: boolean }) {
    if (said) this.pending = [{ key: ++this.seq, ...said, deliver: () => Promise.reject(new Error('Sent with the start')), at: Date.now(), after: null, status: 'sent' }];
    this.off = api.onPush((p) => this.receive(p));
    void this.open();
  }

  close(): void {
    this.closed = true;
    this.off();
    this.api.unwatch();
  }

  async open(): Promise<void> {
    try {
      const page = await this.api.read(this.node, this.id, { limit: PAGE });
      if (this.closed) return;
      this.items = [];
      this.reindex();
      this.start = page.start;
      this.merge(page);
      this.loaded = true;
      this.error = '';
      this.api.watch(this.node, this.id, page.end);
    } catch (e) {
      if (this.closed) return;
      this.unreached = e instanceof ApiError && [0, 502, 503, 504].includes(e.status);
      this.error = e instanceof ApiError ? e.detail || e.code : 'Could not read this session';
    }
  }

  /** Fetch the page before the first item. Returns how many items came in. */
  async loadOlder(): Promise<number> {
    if (!this.start) return 0;
    try {
      const page = await this.api.read(this.node, this.id, { before: this.start, limit: PAGE });
      if (this.closed) return 0;
      const fresh = page.items.filter((it) => !this.index.has(it.id));
      this.items = [...fresh, ...this.items];
      this.reindex();
      this.start = page.start;
      return fresh.length;
    } catch (e) {
      if (e instanceof ApiError && e.code === 'stale_cursor') void this.open();
      return 0;
    }
  }

  async send(text: string, dictated: boolean, deliver: Delivery): Promise<void> {
    const p: Pending = { key: ++this.seq, text, dictated, deliver, at: Date.now(), after: this.items.at(-1)?.id ?? null, status: 'sending' };
    this.pending = [...this.pending, p];
    await this.deliver(p);
  }

  /** Take the person's waiting messages out of the queue. Returns their text. */
  async takeBack(): Promise<string> {
    const { texts } = await this.api.takeBack(this.node, this.id);
    const back = texts.join('\n\n');
    this.queued = this.queued.filter((q) => q.from === 'agent' || !holds(back, q.text.trim()));
    this.pending = this.pending.filter((p) => p.status !== 'sent' || !holds(back, p.text.trim()));
    return back;
  }

  retry(key: number): Promise<void> {
    const p = this.pending.find((x) => x.key === key);
    return p ? this.deliver(p) : Promise.resolve();
  }

  dismiss(key: number): void {
    this.pending = this.pending.filter((p) => p.key !== key);
  }

  private async deliver(p: Pending): Promise<void> {
    this.setPending(p.key, { status: 'sending', error: undefined });
    try {
      const done = await p.deliver();
      this.setPending(p.key, { status: done.feedback ? 'feedback' : 'sent' });
    } catch (e) {
      this.setPending(p.key, { status: 'failed', error: e instanceof ApiError ? e.detail || e.code : 'Not sent' });
    }
  }

  private setPending(key: number, patch: Partial<Pending>): void {
    this.pending = this.pending.map((p) => (p.key === key ? { ...p, ...patch } : p));
    this.reconcile();
  }

  private receive(p: LivePush): void {
    if (p.t === 'conv' && p.node === this.node && p.id === this.id) this.merge(p);
    // The live connection is back, or a machine's list changed.
    else if (p.t === 'sessions' && this.unreached) {
      this.unreached = false;
      void this.open();
    } else if (p.t === 'stale' && p.node === this.node && p.id === this.id) void this.open();
  }

  private merge(news: News): void {
    const items = [...this.items];
    for (const it of news.items) {
      const at = this.index.get(it.id);
      if (at === undefined) {
        this.index.set(it.id, items.length);
        items.push(it);
      } else {
        items[at] = it;
      }
    }
    this.items = items;
    this.state = news.state;
    this.queued = news.queued;
    this.live = news.live.filter((l) => !this.index.has(l.id));
    this.model = news.model;
    this.effort = news.effort;
    this.context = news.context;
    this.task = news.task ?? null;
    this.agents = news.agents ?? 0;
    this.reconcile();
  }

  private reindex(): void {
    this.index = new Map(this.items.map((it, i) => [it.id, i]));
  }

  /** A sent message is no longer pending once it shows in the items after the send, or in the queue. */
  private reconcile(): void {
    if (!this.pending.length) return;
    const taken = new Set<string>();
    const queued = this.queued.filter((q) => q.from !== 'agent').map((q) => q.text.trim());
    const left = this.pending.filter((p) => {
      if (p.status === 'failed') return true;
      const text = p.text.trim();
      const from = p.after === null ? 0 : (this.index.get(p.after) ?? -1) + 1;
      for (let i = Math.max(from, 0); i < this.items.length; i++) {
        const it = this.items[i];
        const said = it.kind === 'user' ? it.from === 'person' && holds(it.text, text) : p.status === 'feedback' && it.kind === 'tool_result' && it.text.includes(text);
        if (said && !taken.has(it.id)) {
          taken.add(it.id);
          return false;
        }
      }
      const q = queued.indexOf(text);
      if (q >= 0 && p.status === 'sent') {
        queued.splice(q, 1);
        return false;
      }
      return true;
    });
    if (left.length !== this.pending.length) this.pending = left;
  }
}
