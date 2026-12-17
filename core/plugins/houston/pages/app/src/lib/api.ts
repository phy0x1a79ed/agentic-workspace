import { Live } from './live';
import type { Space } from './space';
import type {
  ConvPage, EventAnswer, Fleet, MachinesAnswer, EventEntry, HarnessRow, Lock, LivePush, Me, Session, NodeStatus, Platform, Tree, WorkList, WorkOutput,
} from './types';

export class ApiError extends Error {
  constructor(public status: number, public code: string, public detail: string) {
    super(`${code}: ${detail}`);
  }
}

export interface ModelsAnswer { harnesses: HarnessRow[]; nodes: string[] }
export interface ReadOpts { before?: string; after?: string; limit?: number }
export interface StartArgs { node: string; platform: Platform; model: string; effort: string }

/** Every request of docs/harness-chat/API.md, typed. */
export class Api {
  private live: Live;
  private pushListeners = new Set<(push: LivePush) => void>();
  private unlocking: Promise<void> | null = null;

  constructor(private space: Space) {
    this.live = new Live((push) => this.dispatch(push), () => void this.me().catch(() => {}));
  }

  startLive(): void { this.live.start(); }
  watch(node: string, id: string, after: string): void { this.live.watch(node, id, after); }
  unwatch(): void { this.live.unwatch(); }

  onPush(fn: (push: LivePush) => void): () => void {
    this.pushListeners.add(fn);
    return () => this.pushListeners.delete(fn);
  }

  async me(): Promise<Me> {
    const me = await this.request<Me>('GET', '/api/me');
    this.space.set('lock', me.lock);
    return me;
  }

  async unlock(grant: string): Promise<Lock> {
    return this.setLock(await this.request<{ lock: Lock }>('POST', '/api/unlock', { grant }));
  }

  async lock(): Promise<Lock> {
    return this.setLock(await this.request<{ lock: Lock }>('POST', '/api/lock', {}));
  }

  sessions(): Promise<{ sessions: Session[]; nodes: NodeStatus[] }> {
    return this.request('GET', '/api/sessions');
  }

  tree(days = 30): Promise<Tree> {
    return this.request('GET', `/api/tree?days=${days}`);
  }

  async models(node: string): Promise<ModelsAnswer> {
    const r = await this.request<{ harnesses?: HarnessRow[]; nodes?: (string | { node: string })[] }>(
      'GET', `/api/models?node=${encodeURIComponent(node)}`);
    return { harnesses: r.harnesses ?? [], nodes: (r.nodes ?? []).map((n) => (typeof n === 'string' ? n : n.node)) };
  }

  read(node: string, id: string, opts: ReadOpts = {}): Promise<ConvPage> {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(opts)) if (v !== undefined) q.set(k, String(v));
    return this.request('GET', `${this.sessionPath(node, id)}/read?${q}`);
  }

  send(node: string, id: string, text: string): Promise<{ submitted: boolean; confirmed: boolean }> {
    return this.request('POST', `${this.sessionPath(node, id)}/send`, { text }, true);
  }

  interrupt(node: string, id: string): Promise<{ interrupted: boolean }> {
    return this.request('POST', `${this.sessionPath(node, id)}/interrupt`, {}, true);
  }

  start(args: StartArgs): Promise<{ node: string; session_id: string; name: string }> {
    return this.request('POST', '/api/start', args, true);
  }

  // Events and background work.
  events(closed = 50): Promise<{ entries: EventEntry[] }> {
    return this.request('GET', `/api/events?closed=${closed}`);
  }

  event(id: string): Promise<EventEntry> {
    return this.request('GET', `/api/event/${encodeURIComponent(id)}`);
  }

  answerEvent(id: string, answer: EventAnswer): Promise<EventEntry> {
    return this.request('POST', `/api/event/${encodeURIComponent(id)}/answer`, answer, true);
  }

  dismissEvent(id: string): Promise<EventEntry> {
    return this.request('POST', `/api/event/${encodeURIComponent(id)}/dismiss`, {}, true);
  }

  /** An approval was decided in alcor's frame: ask for the list again at once. Needs no lock. */
  refreshEvents(): Promise<unknown> {
    return this.request('POST', '/api/events/refresh', {});
  }

  work(node: string, id: string): Promise<WorkList> {
    return this.request('GET', `${this.sessionPath(node, id)}/work`);
  }

  /** A subagent's conversation. With `after` and `wait_s` it waits for news. */
  readWork(node: string, id: string, work: string, opts: ReadOpts & { wait_s?: number } = {}): Promise<ConvPage> {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(opts)) if (v !== undefined) q.set(k, String(v));
    return this.request('GET', `${this.sessionPath(node, id)}/work/${encodeURIComponent(work)}/read?${q}`);
  }

  workOutput(node: string, id: string, work: string, after?: string, wait_s?: number): Promise<WorkOutput> {
    const q = new URLSearchParams();
    if (after) q.set('after', after);
    if (wait_s) q.set('wait_s', String(wait_s));
    return this.request('GET', `${this.sessionPath(node, id)}/work/${encodeURIComponent(work)}/output?${q}`);
  }

  stopWork(node: string, id: string, work: string): Promise<{ stopped: boolean }> {
    return this.request('POST', `${this.sessionPath(node, id)}/work/${encodeURIComponent(work)}/stop`, {}, true);
  }

  // Machines.
  /** With a node, its samples after `after`, held until it sends one. Without, every node's held samples. */
  machines(node?: string, after?: number): Promise<MachinesAnswer> {
    const q = new URLSearchParams();
    if (node) q.set('node', node);
    if (after) q.set('after', String(after));
    return this.request('GET', `/api/machines?${q}`);
  }

  fleet(): Promise<Fleet> {
    return this.request('GET', '/api/fleet');
  }

  /** Alcor's origin, which frames its own passkey pages. */
  async approverOrigin(): Promise<string> {
    return new URL((await this.me()).unlock_url, location.href).origin;
  }

  private sessionPath(node: string, id: string): string {
    return `/api/session/${encodeURIComponent(node)}/${encodeURIComponent(id)}`;
  }

  private setLock(r: { lock: Lock }): Lock {
    this.space.set('lock', r.lock);
    return r.lock;
  }

  private dispatch(push: LivePush): void {
    if (push.t === 'lock') this.space.set('lock', { open: push.open, until: push.until });
    for (const fn of this.pushListeners) fn(push);
  }

  /** Ask the dialog for the tap, once for all calls that wait on it. */
  private askUnlock(): Promise<void> {
    this.unlocking ??= this.space.post('unlock').finally(() => { this.unlocking = null; });
    return this.unlocking;
  }

  private async request<T>(method: string, path: string, body?: unknown, act = false, retried = false): Promise<T> {
    let res: Response;
    try {
      res = await fetch(path, {
        method,
        credentials: 'same-origin',
        headers: body === undefined ? undefined : { 'Content-Type': 'application/json' },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
    } catch (e) {
      throw new ApiError(0, 'network', e instanceof Error ? e.message : 'request failed');
    }
    const text = await res.text();
    let data: Record<string, unknown> = {};
    try { data = text ? JSON.parse(text) : {}; } catch { /* a non-JSON error page */ }
    if (res.status === 401) return this.signIn(String(data.url ?? ''));
    if (res.status === 423 && act && !retried) {
      await this.askUnlock();
      if (!this.space.get('lock')?.open) throw new ApiError(423, 'locked', 'Not unlocked');
      return this.request<T>(method, path, body, act, true);
    }
    if (!res.ok) throw new ApiError(res.status, String(data.error ?? res.statusText), String(data.detail ?? text.slice(0, 200)));
    return data as T;
  }

  /** Send the whole page to sign in, then back to this path. The promise never settles. */
  private signIn(url: string): Promise<never> {
    const target = new URL(url || '/', location.href);
    if (!target.searchParams.has('next')) target.searchParams.set('next', location.href);
    location.href = target.href;
    return new Promise(() => {});
  }
}
