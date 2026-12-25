import { Api, ApiError, problem } from './api';
import { Conversation } from '../chat/conversation.svelte';
import { store } from './format';
import { forecast } from './quota';
import { hashOf, parseHash, type Tab, type View } from './route';
import type { Account, EventEntry, Exhibit, Fleet, Gallery, ModelsAnswer, NodeStatus, Platform, QuotaRow, SeatRow, Selected, Session, StatePush, Work, WorkList } from './types';
import { labelOf } from '../home/seats';

/** What slides over Status: one agent's chat, a command's output, a question or plan, an exhibit by its id or place, or a file. */
export type Sub =
  | { kind: 'work'; work: Work }
  | { kind: 'entry'; id: string }
  | { kind: 'exhibit'; ref: string; part?: string | null }
  | { kind: 'file'; node: string; path: string };

export interface Choice { node: string; platform: Platform; model: string; effort: string }
/** A terminal's place: a machine, or the workspace of one session. */
export interface Shell { node: string; name: string; project?: string; scope?: string; cwd?: string }
interface Toast { text: string; undo?: () => void }

const START: Choice = { node: 'mizar', platform: 'cc', model: '', effort: '' };
/** The service whose limits a harness spends. DeepSeek spends credit instead. */
const LIMIT_OF: Partial<Record<Platform, string>> = { cc: 'claude', cx: 'chatgpt' };
const WORK_AFTER_MS = 800;
/** A change in the sessions reads the seats again at most this often. */
const SEATS_EVERY_MS = 5000;
/** A seat's last line comes with no push, so the seats are read again this often while they show. */
const LINES_EVERY_MS = 30_000;
const FACTS_EVERY_MS = 60_000;

function kept<T>(key: string, fallback: T): T {
  try { return { ...fallback, ...JSON.parse(store(key).get() ?? '{}') }; } catch { return fallback; }
}

/** Everything the page's parts share: what the server says, and what is open. */
const SLIM = store('houston.slim');
/** The group that each project's gallery last had open. */
const GROUPS = 'houston.gallery.groups';

class App {
  readonly api = new Api();

  sessions = $state.raw<Session[]>([]);
  nodes = $state.raw<NodeStatus[]>([]);
  listed = $state(false);
  /** The open exhibits of every session, and the closed ones that were asked for. */
  open = $state.raw<EventEntry[]>([]);
  private closed = $state.raw<EventEntry[]>([]);
  plan = $state.raw<EventEntry | null>(null);
  /** The names of the sessions of the tree, ended ones too. */
  titles = $state.raw(new Map<string, string>());
  fleet = $state.raw<Fleet | null>(null);
  accounts = $state.raw<Account[]>([]);
  private catalogues = $state.raw<Record<string, ModelsAnswer>>({});

  seats = $state.raw<SeatRow[]>([]);
  seatsError = $state('');
  /** The seat that Home's Secretary opens. */
  secretary = $state('secretary/main');
  /** The open seat. It shows the conversation of its agent, or of its last one. */
  seatName = $state<string | null>(null);
  private seatsAt = 0;

  selected = $state.raw<Selected | null>(null);
  conv = $state.raw<Conversation | null>(null);
  work = $state.raw<WorkList | null>(null);
  workError = $state('');
  /** The exhibits of the open session's project. */
  gallery = $state.raw<Gallery | null>(null);
  galleryError = $state('');
  /** Exhibits that a link named, by the link's own words. Null is one that is gone. */
  private linked = $state.raw<Record<string, Exhibit | null>>({});
  /** The open group of the gallery. Empty is the questions and approvals. */
  get group(): string { return this.opened[this.project] ?? ''; }
  set group(id: string) { this.opened = { ...this.opened, [this.project]: id }; store(GROUPS).set(JSON.stringify(this.opened)); }
  private opened = $state.raw<Record<string, string>>(kept(GROUPS, {}));
  private project = $derived(this.gallery?.project ?? this.session?.project ?? '');

  desk = $state(false);
  home = $state(true);
  /** On a wide screen, the left column is folded away. */
  slim = $state(!!SLIM.get());
  tab = $state<Tab>('sessions');
  view = $state<View>('');
  /** The view that a pull opens: the one that was open last. */
  last = $state<Exclude<View, ''>>('status');
  subs = $state.raw<Sub[]>([]);
  /** The page of a session that has no first message yet. */
  fresh = $state(false);
  /** Counts the openings of the New page, which stays loaded behind Home on a phone. */
  openings = $state(0);
  parent = $state.raw<{ node: string; id: string; name: string } | null>(null);
  choice = $state<Choice>(kept('houston.new', START));
  /** A first message on its way. */
  starting = $state.raw<{ text: string; dictated: boolean; choice: Choice } | null>(null);
  /** Whether the terminal shows. Its shell runs on while it does not. */
  tty = $state(false);
  shell = $state.raw<Shell | null>(null);
  note = $state.raw<Toast | null>(null);
  sizes = $state({ foot: 0, top: 0 });
  /** The open pages that hear when a value they keep changes. */
  readonly pages = new Set<(p: StatePush) => void>();
  /** The top bar is out of the way while the reader goes down. */
  away = $state(false);
  /** The share panel stands where the keyboard was. */
  sharing = $state(false);

  /** The next click on a wide screen, or the next tap on an exhibit's page, is on the spot of a comment. */
  picking = $state(false);
  /** The list of comments shows. */
  listing = $state(false);
  /** How many comments wait for the person. Null while the page has no comments, because their part did not load. */
  due = $state<number | null>(null);

  // What one part asks of another: the chat to go to its end, the message box to take text, the top bar where its bars are.
  follow?: () => void;
  putBack?: (text: string) => void;
  bars?: () => DOMRect[];

  private noteTimer?: ReturnType<typeof setTimeout>;
  private workTimer?: ReturnType<typeof setTimeout>;
  private workRow = '';

  seatRow = $derived(this.seatName ? this.seats.find((r) => r.name === this.seatName) : undefined);
  seatLabel = $derived(this.seatRow ? labelOf(this.seatRow, this.secretary) : this.seatName === this.secretary ? 'Secretary' : this.seatName ?? '');
  session = $derived(this.selected ? this.sessions.find((s) => s.node === this.selected!.node && s.id === this.selected!.id) : undefined);
  model = $derived(this.conv?.model ?? this.session?.model ?? null);
  context = $derived(this.conv?.context ?? null);
  /** How full the context is. */
  percent = $derived(this.context ? Math.min(100, Math.round((this.context.used / this.context.limit) * 100)) : null);
  week = $derived.by(() => forecast(this.quota(this.session?.platform, this.model)));
  mine = $derived(this.open.filter((e) => this.ours(e)));
  waiting = $derived(this.mine.filter((e) => e.waiting));
  /** Ids of the sessions that wait for the person. */
  asking = $derived(new Set(this.open.filter((e) => e.waiting).map((e) => e.session)));
  running = $derived((this.work?.work ?? []).filter((w) => w.state === 'running'));
  sub = $derived(this.subs.at(-1) ?? null);
  /** On a wide screen, a document takes all but the left column and the chat floats over it. */
  stage = $derived.by(() => {
    const s = this.sub;
    if (!this.desk || !s || s.kind === 'work') return false;
    const kind = s.kind === 'entry' ? this.entry(s.id)?.kind : null;
    return kind !== 'question' && kind !== 'approval';
  });

  /** The session whose retire went out, and the ended one that the person opened again. */
  private leavingId = $state('');
  reopened = $state('');
  /** A session just started, which the list does not hold yet. */
  private born = $state('');
  retiring = $derived(!!this.selected && this.selected.id === this.leavingId && !!this.session && this.session.state !== 'stopped');
  /** Whether the open session takes no message: it has ended, or its retire is out. */
  ended = $derived.by(() => {
    const s = this.selected;
    if (!s || this.seatName || s.id === this.reopened) return false;
    if (s.id === this.leavingId) return true;
    if (this.session) return this.session.state === 'stopped';
    return this.listed && s.id !== this.born && this.nodes.some((n) => n.node === s.node && n.ok);
  });

  async retire(): Promise<void> {
    const s = this.selected;
    if (!s) return;
    // A seat's agent goes to sleep, and the next line wakes it.
    if (this.seatName) { await this.api.retire(s.node, s.id); void this.loadSeats(); return; }
    this.leavingId = s.id;
    this.reopened = '';
    try { await this.api.retire(s.node, s.id); } catch (e) { this.leavingId = ''; throw e; }
  }
  /** Brings the message box back. The first message wakes the session. */
  reopen(): void { this.reopened = this.selected?.id ?? ''; this.leavingId = ''; }

  private ours = (e: EventEntry | null) => !!e && e.node === this.selected?.node && e.session === this.selected?.id;

  // --- what the server says

  start(): () => void {
    const off = this.api.onPush((p) => {
      if (p.t === 'sessions') {
        this.take(p.sessions, p.nodes);
        if (this.seatsDue()) void this.loadSeats();
      }
      else if (p.t === 'events') this.takeOpen(p.open);
      else if (p.t === 'state') this.pages.forEach((hear) => hear(p));
      else if (p.t === 'exhibits') { if (this.gallery?.project === p.project || this.subs.some((s) => s.kind === 'exhibit')) void this.exhibitsChanged(); }
      else if (p.t === 'conv' && p.node === this.selected?.node && p.id === this.selected.id) this.workSoon();
    });
    this.api.startLive();
    void this.api.me().catch(() => {});
    void this.api.sessions().then((s) => this.take(s.sessions, s.nodes)).catch(() => {});
    void this.loadClosed();
    void this.loadSeats();
    void this.models(this.choice.node).catch(() => {});
    void this.loadFacts();
    const facts = setInterval(() => { if (!document.hidden) void this.loadFleet(); }, FACTS_EVERY_MS);
    const look = () => { if (!document.hidden && this.subs.some((s) => s.kind === 'exhibit')) void this.exhibitsChanged(); };
    const lines = setInterval(() => { look(); if (!document.hidden && this.seatsDue()) void this.loadSeats(); }, LINES_EVERY_MS);
    document.addEventListener('visibilitychange', look);
    return () => { off(); clearInterval(facts); clearInterval(lines); document.removeEventListener('visibilitychange', look); };
  }

  private seatsDue = () => (!!this.seatName || this.tab === 'seats') && Date.now() - this.seatsAt > SEATS_EVERY_MS;

  private take(sessions: Session[], nodes: NodeStatus[]): void {
    this.sessions = sessions;
    this.nodes = nodes;
    this.listed = true;
    if (sessions.some((s) => s.id === this.born)) this.born = '';
    const row = JSON.stringify(this.session ?? null);
    if (row !== this.workRow) { this.workRow = row; this.workSoon(); }
  }

  private takeOpen(open: EventEntry[]): void {
    const now = new Set(open.map((e) => e.id));
    const left = this.open.some((e) => !now.has(e.id));
    this.open = open;
    if (left) void this.loadClosed();
  }

  async loadClosed(): Promise<void> {
    try {
      const { entries } = await this.api.events(100);
      this.closed = [...entries.filter((e) => e.state !== 'open'), ...this.closed.filter((e) => !entries.some((n) => n.id === e.id))];
      if (!this.open.length) this.open = entries.filter((e) => e.state === 'open');
    } catch { /* the live list still holds what waits */ }
  }

  /** An exhibit by its id. One that is not held yet is asked for once. */
  entry(id: string): EventEntry | undefined {
    return this.open.find((e) => e.id === id) ?? this.closed.find((e) => e.id === id) ?? (this.plan?.id === id ? this.plan : undefined);
  }
  private asked = new Set<string>();
  wantEntry(id: string): void {
    if (this.entry(id) || this.asked.has(id)) return;
    this.asked.add(id);
    void this.api.event(id).then((e) => { if (e.state !== 'open') this.closed = [...this.closed, e]; }).catch(() => {});
  }

  /** The exhibits of the open session that are settled, newest first. */
  settled = $derived.by(() => {
    const l = this.closed.filter((e) => this.ours(e));
    if (this.plan && this.ours(this.plan) && this.plan.state !== 'open' && !l.some((e) => e.id === this.plan!.id)) l.push(this.plan);
    return l.sort((a, b) => (b.closed_at ?? b.at) - (a.closed_at ?? a.at));
  });

  /** An answer's result, before the push that says the same. */
  settle(now: EventEntry): void {
    this.open = now.state === 'open' ? this.open.map((e) => (e.id === now.id ? now : e)) : this.open.filter((e) => e.id !== now.id);
    if (now.state !== 'open') this.closed = [now, ...this.closed.filter((e) => e.id !== now.id)];
    if (now.kind === 'plan' && this.ours(now)) this.plan = now;
  }

  async loadFacts(): Promise<void> {
    await Promise.all([this.loadFleet(), this.loadAccounts()]);
  }
  private loadFleet = () => this.api.fleet().then((f) => { this.fleet = f; }).catch(() => {});
  /** Each read asks every harness of every machine, so only a view that shows the accounts repeats it. */
  private loadAccounts = () => this.api.accounts().then((a) => { this.accounts = a.accounts; }).catch(() => {});

  async models(node: string): Promise<ModelsAnswer> {
    const got = await this.api.models(node);
    this.catalogues = { ...this.catalogues, [node]: got };
    return got;
  }
  catalogue = (node: string): ModelsAnswer | undefined => this.catalogues[node];

  limits = (platform: Platform): QuotaRow[] => (this.fleet?.quotas ?? []).filter((q) => q.service === LIMIT_OF[platform]);
  /** The week's quota that a session of this harness spends. A limit of the model itself comes before the shared one when it is fuller. */
  quota(platform: Platform | undefined, model: string | null | undefined): QuotaRow | undefined {
    const rows = platform ? this.limits(platform) : [];
    const name = model?.toLowerCase() ?? '';
    const fits = rows.filter((q) => {
      const only = /\(([^)]+)\)/.exec(q.label)?.[1].toLowerCase();
      return !only || only.startsWith('all') || only.split(/\s+/).some((w) => w.length > 3 && name.includes(w));
    });
    return fits.sort((a, b) => b.used_percent - a.used_percent)[0];
  }

  /** A read of the work goes through the whole transcript, so it waits until something shows it. */
  private workSoon(): void {
    clearTimeout(this.workTimer);
    if (!this.desk && !this.view && !this.subs.length) return;
    this.workTimer = setTimeout(() => { void this.loadWork(); void this.exhibitsChanged(); }, WORK_AFTER_MS);
  }

  async loadWork(): Promise<void> {
    const s = this.selected;
    if (!s) return;
    try {
      const got = await this.api.work(s.node, s.id);
      if (this.selected === s) { this.work = got; this.workError = ''; }
    } catch (e) {
      if (this.selected === s) this.workError = e instanceof ApiError && e.status === 501 ? '' : problem(e);
    }
  }

  /** Whether the gallery is on the screen. */
  private browsing = () => (this.desk ? this.view || this.last : this.view) === 'exhibits';

  /** A file changes without a word to Houston, so the exhibits on the screen are read again when the session does something. Another session can change one too, so an open one is read again now and then, and when the person comes back. */
  private async exhibitsChanged(): Promise<void> {
    if (this.browsing()) await this.loadGallery();
    // What the gallery just read needs no read of its own.
    const read = (ref: string) => this.browsing() && !!this.gallery?.exhibits.some((x) => x.id === ref);
    const open = [...new Set([...this.subs.flatMap((s) => (s.kind === 'exhibit' ? [s.ref] : [])), ...(this.inner?.refs ?? [])])].filter((ref) => !read(ref));
    this.linked = Object.fromEntries(Object.entries(this.linked).filter(([ref]) => open.includes(ref)));
    await Promise.all(open.map((ref) => this.readExhibit(ref)));
  }
  /** Counts the refreshes by hand. What shows a file starts over with each. */
  turn = $state(0);
  async refresh(): Promise<void> {
    await this.exhibitsChanged();
    this.turn += 1;
  }

  async loadGallery(): Promise<void> {
    const s = this.selected;
    if (!s) return;
    try {
      const got = await this.api.gallery(s.node, s.id);
      if (this.selected === s) { this.gallery = got; this.galleryError = ''; }
    } catch (e) { if (this.selected === s) this.galleryError = problem(e); }
  }

  /** An exhibit by its id or place. Undefined is not known yet, and null is gone. */
  exhibit(ref: string): Exhibit | null | undefined {
    return ref in this.linked ? this.linked[ref] : this.gallery?.exhibits.find((x) => x.id === ref || x.place === ref);
  }
  private reading: Record<string, Promise<Exhibit | null | undefined>> = {};
  /** Many windows can ask for one exhibit at once, and one read answers them all. */
  readExhibit(ref: string): Promise<Exhibit | null | undefined> {
    const s = this.selected;
    if (!s) return Promise.resolve(undefined);
    const key = `${s.node}/${s.id}/${ref}`;
    return (this.reading[key] ??= this.fetchExhibit(s, ref).finally(() => { delete this.reading[key]; }));
  }
  private async fetchExhibit(s: Selected, ref: string): Promise<Exhibit | null | undefined> {
    try {
      const x = await this.api.exhibit(s.node, s.id, ref);
      if (this.selected === s) this.linked = { ...this.linked, [x.id]: { ...x, part: null }, [ref]: x };
      return x;
    } catch (e) {
      if (!(e instanceof ApiError) || e.status !== 404) return undefined;
      if (this.selected === s) this.linked = { ...this.linked, [ref]: null };
      return null;
    }
  }
  /** The exhibit that a link leads to. It says so when there is none. */
  async lookUp(ref: string): Promise<Exhibit | null> {
    const x = this.exhibit(ref) ?? (await this.readExhibit(ref));
    if (!x) this.toast(x === null ? 'This exhibit is gone' : 'The exhibit did not load');
    return x ?? null;
  }
  async openExhibit(ref: string): Promise<void> {
    const x = await this.lookUp(ref);
    if (x) this.push({ kind: 'exhibit', ref: x.id, part: x.part });
  }
  /** Takes the dot away, here and on the person's other devices. */
  seen(x: Exhibit): void {
    const s = this.selected;
    if (!s || !x.fresh || x.version === null) return;
    const read = (y: Exhibit) => (y.id === x.id ? { ...y, fresh: false } : y);
    if (this.gallery) this.gallery = { ...this.gallery, exhibits: this.gallery.exhibits.map(read) };
    this.linked = Object.fromEntries(Object.entries(this.linked).map(([ref, y]) => [ref, y && read(y)]));
    void this.api.seenExhibit(s.node, s.id, x.id, x.version).catch(() => {});
  }

  async loadSeats(): Promise<void> {
    this.seatsAt = Date.now();
    try {
      const got = await this.api.seats();
      this.seats = got.seats;
      this.secretary = got.secretary;
      this.seatsError = got.error ?? '';
    } catch (e) { this.seatsError = problem(e); }
    this.toSeat();
  }

  /** Follows the open seat to its agent's session, which changes when the agent starts afresh. */
  private toSeat(): void {
    const r = this.seatRow, id = r?.session_id ?? r?.last_session, home = this.home;
    if (!r || !id || (id === this.selected?.id && r.node === this.selected?.node)) return;
    this.select({ node: r.node, id }, undefined, r.name);
    this.home = home;
  }

  /** Opens the seat on the list it has, unless that is stale: then the read follows the seat to its agent. */
  openSeat(name: string): void {
    this.select(null, undefined, name);
    this.home = false;
    if (Date.now() - this.seatsAt > SEATS_EVERY_MS) void this.loadSeats();
    else this.toSeat();
  }

  // --- what is open

  select(s: Selected | null, said?: { text: string; dictated: boolean }, seat: string | null = null): void {
    this.seatName = seat;
    if (s?.id !== this.selected?.id || s?.node !== this.selected?.node) {
      this.conv?.close();
      this.selected = s;
      this.reopened = '';
      if (said && s) this.born = s.id;
      this.work = null;
      this.plan = null;
      this.gallery = null;
      this.galleryError = '';
      this.linked = {};
      this.subs = [];
      this.conv = s ? new Conversation(this.api, s.node, s.id, said) : null;
      if (!this.isMachine) this.tty = false;
      if (s) {
        if (this.desk || this.view) void this.loadWork();
        void this.loadPlan();
      }
    }
    this.fresh = false;
    if (s) this.home = false;
  }

  async loadPlan(): Promise<void> {
    const s = this.selected;
    if (!s) return;
    try {
      const { entry } = await this.api.plan(s.node, s.id);
      if (this.selected === s) this.plan = entry;
    } catch { /* the open list still shows a plan that waits */ }
  }

  show(v: View): void {
    if (v) { this.last = v; if (!this.view) void this.loadWork(); } else this.subs = [];
    this.view = v;
  }

  push(sub: Sub): void {
    if (!this.desk && !this.view && sub.kind === 'work') this.show('status');
    this.subs = [...this.subs, sub];
  }

  /** The windows on top of an exhibit on a phone, and how to close the topmost. */
  inner = $state.raw<{ depth: number; back: () => void; /** The exhibits in its windows. */ refs: string[] } | null>(null);
  pop(): void { if (this.inner?.depth) this.inner.back(); else this.subs = this.subs.slice(0, -1); }
  /** Esc closes what lies on top. An exhibit stays open: its own page may use the key, and only Back closes it. */
  escape(): void {
    if (this.picking || this.listing) this.picking = this.listing = false;
    else if (this.sub?.kind === 'exhibit') return;
    else if (this.subs.length) this.pop();
    else if (!this.desk && this.view) this.show('');
  }

  openFresh(opts: { on?: string; parent?: App['parent'] } = {}): void {
    if (opts.on) this.choice.node = opts.on;
    void this.loadAccounts();
    this.parent = opts.parent ?? null;
    this.view = '';
    this.subs = [];
    this.fresh = true;
    this.openings++;
    this.home = false;
  }

  openShell(at: Shell): void {
    this.shell = at;
    this.tty = true;
  }
  /** Whether the open terminal belongs to a machine and not to a session's workspace. */
  isMachine = $derived(!!this.shell && !this.shell.project);

  toast(text: string, undo?: () => void): void {
    clearTimeout(this.noteTimer);
    this.note = { text, undo };
    this.noteTimer = setTimeout(() => { this.note = null; }, undo ? 5000 : 2600);
  }

  // --- the browser's back button closes the topmost of these, one at a time

  private layers = $derived(this.desk ? [] : [
    ...(this.home ? [] : ['chat']),
    ...(this.view ? ['view'] : []),
    ...this.subs.map(() => 'sub'),
    ...Array(this.subs.length ? (this.inner?.depth ?? 0) : 0).fill('window'),
    ...(this.tty ? ['tty'] : []),
  ]);
  private depth = 0;
  private leaving = 0;

  private closeTop(): void {
    if (this.tty) this.tty = false;
    else if (this.subs.length) this.pop();
    else if (this.view) this.view = '';
    else this.goHome();
  }

  fold(on: boolean): void { this.slim = on; SLIM.set(on ? '1' : null); }

  goHome(): void {
    this.home = true;
    this.view = '';
    this.subs = [];
  }

  /** Reads the address once and then keeps it. Call it in a component's setup. */
  route(): () => void {
    const r = parseHash(location.hash);
    this.tab = r.tab;
    if (!this.desk) history.replaceState({ depth: 0 }, '', hashOf({ ...r, selected: null, seat: null }));
    const open = (to: typeof r) => { if (to.seat) this.openSeat(to.seat); else if (to.selected) this.select(to.selected); else return false; this.show(to.view); return true; };
    open(r);
    const away = () => this.home && !this.desk;
    const want = () => hashOf({ selected: away() ? null : this.selected, seat: away() ? null : this.seatName, view: this.desk ? '' : this.view, tab: this.tab });
    const pop = (e: PopStateEvent) => {
      if (this.leaving) { this.leaving -= 1; history.replaceState({ depth: this.depth }, '', want()); return; }
      const to = (e.state as { depth?: number } | null)?.depth;
      if (to === undefined) {
        // A link or an address that was typed. Its entry stands for where the page was, and what it opens goes on top.
        const next = parseHash(location.hash);
        history.replaceState({ depth: this.depth }, '', want());
        this.tab = next.tab;
        if (!open(next) && !this.desk) this.goHome();
        return;
      }
      this.depth = to;
      while (this.layers.length > to) this.closeTop();
    };
    addEventListener('popstate', pop);
    $effect(() => {
      const hash = want();
      const n = this.layers.length;
      if (n < this.depth) {
        this.leaving += 1;
        history.go(n - this.depth);
        this.depth = n;
      } else if (n > this.depth) {
        // One step for each layer, so that a page that opens deep still closes layer by layer.
        while (this.depth < n) history.pushState({ depth: ++this.depth }, '', hash);
      } else history.replaceState({ depth: n }, '', hash);
    });
    return () => removeEventListener('popstate', pop);
  }
}

export const app = new App();
