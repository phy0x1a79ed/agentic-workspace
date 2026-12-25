import { Live } from './live';
import type {
  Accounts, CommentEntry, ConvPage, EventAnswer, EventEntry, Exhibit, FileText, Fleet, FolderList, Gallery, History, Job, Join, Kept, LivePush, Me, ModelsAnswer, NewComment, NodeStatus,
  Platform, SeatRow, Selected, Session, Settings, Tree, WorkList, WorkOutput,
} from './types';

export class ApiError extends Error {
  constructor(public status: number, public code: string, public detail: string) {
    super(`${code}: ${detail}`);
  }
}

/** What went wrong, in words. `otherwise` is for a failure that is not the server's. */
export const problem = (e: unknown, otherwise = e instanceof Error ? e.message : 'That did not work'): string => (e instanceof ApiError ? e.detail || e.code : otherwise);

const qs = (o: Record<string, string | number | undefined>): URLSearchParams =>
  new URLSearchParams(Object.entries(o).filter((e): e is [string, string | number] => e[1] !== undefined).map(([k, v]) => [k, String(v)]));

export interface ReadOpts { before?: string; after?: string; limit?: number }
export interface Draft { text: string; version: number }
export interface Sent { submitted: boolean; confirmed: boolean; feedback?: boolean; draft_version?: number }
export interface StartArgs { node: string; platform: Platform; model: string; effort: string; text?: string; dictated?: boolean; parent?: Selected }

/** Every request of docs/harness-chat/API.md, typed. */
export class Api {
  private live: Live;
  private pushListeners = new Set<(push: LivePush) => void>();

  constructor() {
    this.live = new Live((push) => this.dispatch(push), () => void this.me().catch(() => {}));
  }

  startLive(): void { this.live.start(); }
  watch(node: string, id: string, after: string): void { this.live.watch(node, id, after); }
  unwatch(): void { this.live.unwatch(); }

  onPush(fn: (push: LivePush) => void): () => void {
    this.pushListeners.add(fn);
    return () => this.pushListeners.delete(fn);
  }

  me(): Promise<Me> {
    return this.request('GET', '/api/me');
  }

  /** Also clears the databases and caches of the page, which can hold what a chat showed. */
  async signOut(): Promise<void> {
    await this.request('POST', '/api/signout', {});
    try {
      for (const { name } of await indexedDB.databases()) indexedDB.deleteDatabase(name!);
      for (const name of await caches.keys()) await caches.delete(name);
    } catch (e) { console.error(e); }
    location.replace('/signed-out');
  }

  sessions(): Promise<{ sessions: Session[]; nodes: NodeStatus[] }> {
    return this.request('GET', '/api/sessions');
  }

  /** The machine that holds a session's chat. */
  where(id: string): Promise<{ node: string }> { return this.request('GET', `/api/where/${encodeURIComponent(id)}`); }
  tree(days = 30): Promise<Tree> {
    return this.request('GET', `/api/tree?days=${days}`);
  }

  /** What one edge of the tree holds. */
  join(from: string, to: string, kind: string): Promise<Join> { return this.request('GET', `/api/join?${qs({ from, to, kind })}`); }

  models(node: string): Promise<ModelsAnswer> {
    return this.request('GET', `/api/models?node=${encodeURIComponent(node)}`);
  }

  read(node: string, id: string, opts: ReadOpts = {}): Promise<ConvPage> {
    return this.request('GET', `${this.sessionPath(node, id)}/read?${qs({ ...opts })}`);
  }

  draft(node: string, id: string): Promise<Draft> {
    return this.request('GET', `${this.sessionPath(node, id)}/draft`);
  }

  saveDraft(node: string, id: string, draft: Draft): Promise<Draft> {
    return this.request('POST', `${this.sessionPath(node, id)}/draft`, draft, true);
  }

  send(node: string, id: string, text: string, draft_version?: number, dictated?: boolean): Promise<Sent> {
    return this.request('POST', `${this.sessionPath(node, id)}/send`, { text, draft_version, dictated });
  }

  interrupt(node: string, id: string): Promise<{ interrupted: boolean }> {
    return this.request('POST', `${this.sessionPath(node, id)}/interrupt`, {});
  }

  takeBack(node: string, id: string): Promise<{ texts: string[] }> {
    return this.request('POST', `${this.sessionPath(node, id)}/take_back`, {});
  }

  retire(node: string, id: string): Promise<unknown> {
    return this.request('POST', `${this.sessionPath(node, id)}/retire`, {});
  }

  rename(node: string, id: string, name: string): Promise<unknown> { return this.request('POST', `${this.sessionPath(node, id)}/rename`, { name }); }

  start(args: StartArgs): Promise<{ node: string; session_id: string; name: string }> {
    return this.request('POST', '/api/start', args);
  }

  // Seats, by name.
  seats(): Promise<{ seats: SeatRow[]; secretary: string; error: string | null }> { return this.request('GET', '/api/seats'); }
  /** A line for a seat with no conversation to send it through yet. */
  seatSend(seat: string, text: string, dictated?: boolean): Promise<Sent> { return this.request('POST', '/api/seats/send', { seat, text, dictated }); }
  renameSeat(seat: string, title: string): Promise<unknown> { return this.request('POST', '/api/seats/rename', { seat, title }); }

  // Events and background work.
  events(closed = 50): Promise<{ entries: EventEntry[] }> {
    return this.request('GET', `/api/events?closed=${closed}`);
  }

  event(id: string): Promise<EventEntry> {
    return this.request('GET', `/api/event/${encodeURIComponent(id)}`);
  }

  answerEvent(id: string, answer: EventAnswer): Promise<EventEntry> {
    return this.request('POST', `/api/event/${encodeURIComponent(id)}/answer`, answer);
  }

  dismissEvent(id: string): Promise<EventEntry> {
    return this.request('POST', `/api/event/${encodeURIComponent(id)}/dismiss`, {});
  }

  /** An approval was decided in alcor's frame: ask for the list again at once. */
  refreshEvents(): Promise<unknown> {
    return this.request('POST', '/api/events/refresh', {});
  }

  plan(node: string, id: string): Promise<{ plan_mode: boolean; entry: EventEntry | null }> {
    return this.request('GET', `${this.sessionPath(node, id)}/plan`);
  }

  planMode(node: string, id: string, on: boolean): Promise<{ plan_mode: boolean }> {
    return this.request('POST', `${this.sessionPath(node, id)}/plan_mode`, { on });
  }

  work(node: string, id: string): Promise<WorkList> {
    return this.request('GET', `${this.sessionPath(node, id)}/work`);
  }

  /** A subagent's conversation. With `after` and `wait_s` it waits for news. */
  readWork(node: string, id: string, work: string, opts: ReadOpts & { wait_s?: number } = {}): Promise<ConvPage> {
    return this.request('GET', `${this.sessionPath(node, id)}/work/${encodeURIComponent(work)}/read?${qs({ ...opts })}`);
  }

  workOutput(node: string, id: string, work: string, after?: string, wait_s?: number): Promise<WorkOutput> {
    const q = new URLSearchParams();
    if (after) q.set('after', after);
    if (wait_s) q.set('wait_s', String(wait_s));
    return this.request('GET', `${this.sessionPath(node, id)}/work/${encodeURIComponent(work)}/output?${q}`);
  }

  stopWork(node: string, id: string, work: string): Promise<{ stopped: boolean }> {
    return this.request('POST', `${this.sessionPath(node, id)}/work/${encodeURIComponent(work)}/stop`, {});
  }

  // Exhibits.
  gallery(node: string, id: string): Promise<Gallery> { return this.request('GET', `${this.sessionPath(node, id)}/exhibits`); }
  /** One exhibit by its id or its place, of any project. */
  exhibit(node: string, id: string, ref: string): Promise<Exhibit> { return this.request('GET', `${this.sessionPath(node, id)}/exhibits/one/${encodeURIComponent(ref)}`); }
  pageState(node: string, id: string, exhibit: string): Promise<{ project: string; values: Record<string, unknown> }> { return this.request('GET', `${this.sessionPath(node, id)}/exhibits/state/${exhibit}`); }
  space(node: string, id: string, exhibit: string): Promise<Kept[]> { return this.request('GET', `${this.sessionPath(node, id)}/exhibits/space/${exhibit}`); }
  setSpace(node: string, id: string, exhibit: string, space: Kept[]): Promise<unknown> { return this.request('POST', `${this.sessionPath(node, id)}/exhibits/space/${exhibit}`, space); }
  setPageState(node: string, id: string, exhibit: string, from: string, set: Record<string, unknown>): Promise<unknown> { return this.request('POST', `${this.sessionPath(node, id)}/exhibits/state/${exhibit}`, { from, set }); }
  seenExhibit(node: string, id: string, exhibit: string, version: number): Promise<unknown> {
    return this.request('POST', `${this.sessionPath(node, id)}/exhibits/seen`, { id: exhibit, version });
  }

  comments(): Promise<{ comments: CommentEntry[] }> { return this.request('GET', '/api/comments'); }
  /** `waits` says that Houston holds the comment until the session's plan is answered. */
  addComment(c: NewComment): Promise<CommentEntry & { waits: boolean }> { return this.request('POST', '/api/comments', c); }
  answerComment(id: string, answer: { good: true } | { text: string }): Promise<CommentEntry> { return this.request('POST', `/api/comments/${encodeURIComponent(id)}`, answer); }

  // Systems.
  history(after?: number): Promise<History> { return this.request('GET', `/api/history?${qs({ after })}`); }
  accounts(): Promise<Accounts> { return this.request('GET', '/api/accounts'); }
  setDefault(node: string, platform: Platform, model: string, effort?: string): Promise<unknown> {
    return this.request('POST', '/api/accounts/default', { node, platform, model, effort });
  }
  jobs(): Promise<{ jobs: Job[] }> { return this.request('GET', '/api/jobs'); }
  settings(): Promise<Settings> { return this.request('GET', '/api/settings'); }
  saveSettings(s: Partial<Settings> & { version: number }): Promise<Settings> { return this.request('POST', '/api/settings', s); }

  fleet(): Promise<Fleet> {
    return this.request('GET', '/api/fleet');
  }

  /** Alcor's origin, which frames its own passkey pages. */
  async approverOrigin(): Promise<string> {
    return (await this.me()).approver_origin;
  }

  // Files and the terminal: one block.
  private filesPath(node: string, verb: string, query: Record<string, string> = {}): string {
    return `/api/files/${encodeURIComponent(node)}/${verb}?${new URLSearchParams(query)}`;
  }

  fileList(node: string, path: string): Promise<FolderList> { return this.request('GET', this.filesPath(node, 'list', { path })); }
  fileText(node: string, path: string): Promise<FileText> { return this.request('GET', this.filesPath(node, 'text', { path })); }
  fileUpload(node: string, dir: string, file: Blob, name: string): Promise<{ path: string }> {
    return this.request('POST', this.filesPath(node, 'upload', { dir, name }), file);
  }

  /** Where a file's bytes are served: an image shows inline, anything else downloads. */
  rawUrl(node: string, path: string, download = false, version: number | null = null): string {
    return this.filesPath(node, 'raw', { path, ...(download && { download: '1' }), ...(version !== null && { v: String(version) }) });
  }

  /** An HTML or SVG file as a page that runs in an origin of its own. The version makes the browser read a changed file again. */
  sealedUrl(node: string, path: string, version: number | null = null): string {
    return this.filesPath(node, 'sealed', version === null ? { path } : { path, v: String(version) });
  }

  /** The status the server gives a file's raw route, read from the headers alone. */
  async rawStatus(node: string, path: string): Promise<number> {
    const stop = new AbortController();
    try {
      const res = await fetch(this.rawUrl(node, path), { credentials: 'same-origin', signal: stop.signal });
      stop.abort();
      return res.status;
    } catch {
      return 0;
    }
  }

  /** The terminal's WebSocket. */
  /** Whether the shell of a terminal runs. With `end` it is ended. */
  shell({ node, project, scope }: { node: string; project?: string; scope?: string }, end = false): Promise<{ running: boolean }> {
    const path = `/api/term/${encodeURIComponent(node)}/shell?${qs({ project, scope })}`;
    return end ? this.request('POST', path, {}) : this.request('GET', path);
  }

  termUrl(at: { node: string; project?: string; scope?: string; cwd?: string }, cols: number, rows: number): string {
    const { node, project, scope, cwd } = at;
    const q = qs({ project, scope, cwd, cols, rows });
    return `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/term/${encodeURIComponent(node)}?${q}`;
  }

  private sessionPath(node: string, id: string): string {
    return `/api/session/${encodeURIComponent(node)}/${encodeURIComponent(id)}`;
  }

  private dispatch(push: LivePush): void {
    for (const fn of this.pushListeners) fn(push);
  }

  private async request<T>(method: string, path: string, body?: unknown, keepalive = false): Promise<T> {
    const payload = body === undefined ? undefined : body instanceof Blob ? body : JSON.stringify(body);
    let res: Response;
    try {
      res = await fetch(path, {
        method,
        credentials: 'same-origin',
        headers: body === undefined ? undefined : { 'Content-Type': body instanceof Blob ? 'application/octet-stream' : 'application/json' },
        body: payload,
        keepalive: keepalive && typeof payload === 'string' && new Blob([payload]).size < 64 * 1024,
      });
    } catch (e) {
      throw new ApiError(0, 'network', 'No connection to Houston');
    }
    const text = await res.text();
    let data: Record<string, unknown> = {};
    try { data = text ? JSON.parse(text) : {}; } catch { data = { detail: 'Houston does not answer. It may be restarting.' }; }
    if (res.status === 401) location.replace('/signed-out');
    if (!res.ok) throw new ApiError(res.status, String(data.error ?? res.statusText), String(data.detail ?? ''));
    return data as T;
  }
}
