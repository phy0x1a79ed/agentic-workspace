// The shapes of docs/harness-chat/API.md.

export type Platform = 'cc' | 'cx' | 'ds';
export type RunState = 'idle' | 'busy' | 'waiting' | 'stopped' | 'unknown';

export interface Session {
  id: string;
  node: string;
  platform: Platform;
  name: string;
  project: string | null;
  scope: string | null;
  /** The folder the session works in. */
  cwd: string | null;
  state: RunState;
  /** What the session waits for, when it waits. */
  needs: string | null;
  /** One line on what it does now. */
  detail: string | null;
  plan_mode: boolean;
  model: string | null;
  effort: string | null;
  parent: string | null;
  started_at: number | null;
  active_at: number | null;
  private: boolean;
  open: { kind: 'url' | 'command'; value: string } | null;
}

export interface NodeStatus { node: string; ok: boolean; error: string | null }

/** One row of `channel list kind=seat`. A seat is keyed by its name: its agent's session changes when it starts afresh. */
export interface SeatRow {
  name: string;
  node: string;
  state: 'empty' | 'asleep' | 'starting' | 'occupied';
  /** The name Houston shows, set by a rename. */
  title: string;
  /** Where the seat's people read its agent. Null for a Discord or Slack seat. */
  front: 'room' | 'houston' | null;
  /** The seat's chat platform: `room` for a room or Houston seat, else `discord` or `slack`. */
  platform: string;
  /** `<account>/<channel_id>`. */
  id: string;
  session_id: string | null;
  last_session: string | null;
  queued: number;
  held: string | null;
  breaker: { hold_until: number } | null;
  /** The last line into the seat. Its agent's replies are only in its transcript. */
  last_line: { who: string; text: string; at: number } | null;
  /** The person's lines that the agent has not taken yet, oldest first. */
  waiting?: { text: string; dictated: boolean }[];
  /** The question open in the agent's terminal, which holds the lines back. */
  asking?: string | null;
}
export interface ImageRef { ref: string; mime: string }

export type AgentEvent = 'started' | 'finished' | 'failed' | 'stopped';

interface ItemBase { id: string; at: number }
export type Item =
  | (ItemBase & { kind: 'user'; text: string; from: 'person' | 'agent' | 'system'; sender?: string; images?: ImageRef[]; dictated?: boolean; seeded?: Selected })
  | (ItemBase & { kind: 'text'; text: string })
  | (ItemBase & { kind: 'tool'; tool: string; title: string; input: string; cut: boolean; agent?: boolean })
  | (ItemBase & { kind: 'tool_result'; for: string; error: boolean; text: string; cut: boolean; launched?: boolean; images?: ImageRef[] })
  | (ItemBase & { kind: 'file'; path: string; caption: string | null })
  | (ItemBase & { kind: 'agent'; title: string; event: AgentEvent; text: string })
  | (ItemBase & { kind: 'notice'; text: string });

export interface LiveText { id: string; kind: 'text'; text: string }
export interface Queued { text: string; at: number; from: 'person' | 'agent'; sender?: string; dictated?: boolean }

export interface ConvPage {
  items: Item[];
  start: string | null;
  end: string;
  state: RunState;
  queued: Queued[];
  live: LiveText[];
  model: string | null;
  effort: string | null;
  context: { used: number; limit: number } | null;
  /** The task in progress, from the session's own list. */
  task?: string | null;
  /** How many subagents run now. */
  agents?: number;
}

export interface Me { subject: string; signed_in_until: number; approver_origin: string }

export interface TreeNode {
  id: string;
  title: string;
  node: string;
  platform: Platform;
  project: string | null;
  scope: string | null;
  /** Epoch ms of the first and the last sign of the session. */
  first: number;
  last: number;
  live: boolean;
  state: RunState;
  private: boolean;
}
/** `from` is the older session. A session has at most one `main` edge to it, which places it in the tree. */
export type EdgeKind = 'follows' | 'continued' | 'seeded' | 'cleared' | 'started' | 'scope' | 'cites' | 'opened' | 'alike';
export interface TreeEdge { from: string; to: string; kind: EdgeKind; main: boolean; at: number; title: string | null; score?: number }
export interface Tree { nodes: TreeNode[]; edges: TreeEdge[]; order: { projects: string[]; families: string[]; hues?: Record<string, number> }; at: number }
export interface Join { title: string | null; text: string; at: number | null }

export interface ModelRow {
  id: string; label: string; family?: string; efforts: string[]; default_effort: string | null;
  available: boolean; reason?: string; named_only: boolean;
}
export interface ModelsAnswer { harnesses: HarnessRow[] }
export interface HarnessRow {
  harness: string; platform: Platform; label: string; models: ModelRow[];
  allowance?: { service: string; label: string; error?: string; windows?: { label: string; used_percent: number; resets_at_ms: number }[] }[];
}

export type LivePush =
  | { t: 'sessions'; sessions: Session[]; nodes: NodeStatus[] }
  | ({ t: 'conv'; node: string; id: string } & Omit<ConvPage, 'start'>)
  | { t: 'stale'; node: string; id: string }
  | { t: 'events'; open: EventEntry[] }
  | { t: 'comments' }
  | { t: 'exhibits'; node: string; project: string; scope: string }
  | StatePush;

export interface Selected { node: string; id: string }

// --- Events and Status ---------------------------------------------------------------------

export type EventKind = 'question' | 'report' | 'review' | 'plan' | 'approval';
export type EventState = 'open' | 'answered' | 'dismissed' | 'withdrawn';

export interface EventEntry {
  id: string;
  kind: EventKind;
  node: string;
  session: string;
  name: string;
  title: string;
  text: string;
  options: string[];
  path: string | null;
  /** The address of an approval's own page on alcor. */
  frame: string | null;
  /** The version of a plan's text, which an approval names. */
  version: string | null;
  /** The entry needs the person. */
  waiting: boolean;
  state: EventState;
  answer: string | null;
  at: number;
  closed_at: number | null;
  /** The list cut `text`; `GET /api/event/<id>` gives it whole. */
  cut?: boolean;
}

export interface EventAnswer { text?: string; option?: string; approve?: boolean; version?: string | null }

export interface Todo { id: string; text: string; state: 'pending' | 'in_progress' | 'completed' }

export interface Work {
  id: string;
  kind: 'agent' | 'task';
  title: string;
  detail: string | null;
  state: 'running' | 'done' | 'failed' | 'stopped';
  started_at: number | null;
  ended_at: number | null;
  can_stop: boolean;
}

/** `earlier` holds the finished lists that a newer one replaced, newest first. Only Claude Code keeps them. */
export interface WorkList { todos: Todo[]; earlier?: Todo[][]; work: Work[] }
export interface WorkOutput { text: string; end: string; done: boolean; skipped: boolean }

// --- Exhibits ------------------------------------------------------------------------------

/** Values that an exhibit's page keeps changed. `from` is the frame that changed them. */
export interface StatePush { t: 'state'; node: string; project: string; id: string; from: string; set: Record<string, unknown> }

/** One exhibit of a project. `path` is null when its source is gone, and `fresh` says that the person has not opened this version. */
export interface Exhibit {
  id: string; title: string; group: string; place: string; at: number;
  node: string | null; path: string | null; version: number | null; size: number | null; fresh: boolean;
  /** Where a live site opens. Its `path` is then the page's address. */
  site?: string | null;
  /** The named rectangles of a picture. */
  parts?: Area[];
  /** The part that the link which found it names. */
  part?: string | null;
}
/** `at` is left, top, width and height, as shares of the picture. */
export interface Area { id: string; at: [number, number, number, number]; kind?: string; title?: string; link?: string }
/** A link in an exhibit: what it leads to, and its place among the links there that lead to the same. A page that draws itself opens one with `n` -1, at a spot of the page. */
export interface XLink { ref: string; n: number; spot?: [number, number, number, number] }
/** A window around an open exhibit, as the server keeps it. `from` is the window its link is in, and 0 is the exhibit itself. `spot` is where it was dragged. */
export interface Kept { id: number; from: number; link: XLink; exhibit: string; part: string | null; whole: boolean; side: number; spot: [number, number] | null }
/** Where a sealed page says its links and its shown part are, from the top left of its frame. */
export interface Places {
  links: { ref: string; n: number; rect: [number, number, number, number] }[];
  part: { rect: [number, number, number, number]; shown: [number, number, number, number]; title: string } | null;
  scroll: [number, number];
}
/** What a sealed page is asked to say of itself: the part to bring into view, whether only that part shows, and whether it hands on the wheel. */
export interface Watch { part: string | null; cut: boolean; hands: boolean }
export interface Wheel { dx: number; dy: number; zoom: boolean; x: number; y: number }
/** `icon` is the inside of an SVG 24 by 24. */
export interface ExhibitGroup { id: string; title: string; icon: string }
export interface Gallery { project: string | null; scope: string | null; groups: ExhibitGroup[]; exhibits: Exhibit[] }
/** A place in a file that a person points at: the words there, and the spot as data for the agent. */
export interface Pick { quote: string; spot: Record<string, unknown>; picture?: string | null }

/** The file that a comment is on, and the chat that shows it. */
export interface CommentFile { chat: Selected; exhibit?: string; title: string; path: string }
/** A comment on its way: on a file, or else on Houston itself. */
export type NewComment = Pick & { text: string; dictated: boolean; file?: CommentFile };
/** A person's comment, and where it stands. It goes to the chat it was made in, or to Houston's support seat. */
export interface CommentEntry { id: string; at: number; changed_at: number; to: { chat: Selected; seat?: undefined } | { seat: string; chat?: undefined }; on: string; text: string; quote: string; picture: boolean; stage: 'sent' | 'fixing' | 'live' | 'waiting' | 'done'; note: string; delivered: boolean }

// --- Systems ---------------------------------------------------------------------------------

export interface Drive { name: string; label?: string; size: number; used: number; read?: number; write?: number }
interface Load {
  cpu?: number;
  cpu_temp?: number;
  mem?: { used: number; total: number };
  net?: { down?: number; up?: number };
  drives?: Drive[];
  gpus?: { name?: string; util?: number; mem_used?: number; mem_total?: number; temp?: number }[];
}
export interface Hog { name: string; cpu: number; mem: number; platform?: Platform; session?: string }
/** One sample of the machine history, every 30 s. */
/** `work` is the CPU load of outsourced jobs and of agents with awm itself, in percent of the machine. */
export interface Coarse extends Load { at: number; top?: Hog[]; work?: { jobs: number; agents: number } }
export interface History { at: number; step_s: number; nodes: Record<string, { samples: Coarse[]; seen: number | null }> }

/** A time of the roster: epoch seconds or an ISO string. */
export type Stamp = number | string | null;
export interface FleetService { service: string; plugin: string | null; tools: string[]; up: boolean; since: Stamp; enabled: boolean }
export interface Link { to: string; key: 'user' | 'service'; network?: string; state: 'up' | 'down' | 'signed_out' | 'off'; detail: string | null; checked_at: number | null }
export interface Backup { name: string; enabled: boolean; last_run: number | null; ok: boolean | null; error: string | null; next_run: number | null }
export interface Provider {
  id: string; ssh?: string; slots: number; running: number; cpus?: number; mem_mb?: number;
  /** `share_used` is the group's recent use of a cluster, in percent of its fair share. */
  load?: { share_used: number; at: number } | null;
}
export interface FleetNode {
  node: string;
  role: string | null;
  portal: string | null;
  last_seen: Stamp;
  down: Stamp;
  sessions: { all: number; need: number };
  services: FleetService[];
  plugins: { name: string; version?: string; core: boolean }[];
  providers: Provider[];
  links?: Link[];
  backups?: Backup[];
}
export interface Singleton { tool: string; host: string; service: string | null; health: 'up' | 'down' | 'unknown'; since: Stamp; last_response: Stamp; last_used: Stamp }
export interface QuotaRow {
  service: string; label: string; at_ms: number; resets_at_ms: number; used_percent: number;
  projected_percent: number | null; ratio: number | null; basis: 'weeks' | 'pace'; advice: 'faster' | 'slower' | 'steady'; typical_percent: number | null;
}
export interface Fleet { nodes: FleetNode[]; services: Singleton[]; quotas?: QuotaRow[] }

export interface Engine { node: string; model: string; state: 'stopped' | 'starting' | 'ready' | 'active' | 'busy' | 'unknown'; reason: string | null }
export interface Account {
  node: string; platform: Platform; ok: boolean; error?: string | null; service?: string;
  signed_in?: boolean | null; expires_at?: number | null; detail?: string | null;
  default_model?: string | null; default_effort?: string | null; can_set_default?: boolean;
  credit?: { left: number; total: number; currency: string } | null; engine?: Engine | null;
}
export interface Accounts { accounts: Account[] }
export interface Job {
  id: string; title: string; node: string; caller: { node: string; session: string | null } | null; provider: string; provider_node: string | null;
  phase: string; asked_at: number | null; started_at: number | null; ended_at: number | null; estimate_s: number | null;
}
export type Group = 'personal' | 'service' | 'lab' | 'hpc';
export interface Settings { version: number; groups: Record<string, Group>; hidden: string[] }

export interface FileEntry { name: string; dir: boolean; link: boolean; size: number; mtime: number }
export interface FolderList { path: string; parent: string | null; entries: FileEntry[]; cut: boolean }
export interface FileText { path: string; text: string; size: number; mtime: number }
