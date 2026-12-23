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
export interface ImageRef { ref: string; mime: string }

export type AgentEvent = 'started' | 'finished' | 'failed' | 'stopped';

interface ItemBase { id: string; at: number }
export type Item =
  | (ItemBase & { kind: 'user'; text: string; from: 'person' | 'agent' | 'system'; sender?: string; images?: ImageRef[] })
  | (ItemBase & { kind: 'text'; text: string })
  | (ItemBase & { kind: 'tool'; tool: string; title: string; input: string; cut: boolean; agent?: boolean })
  | (ItemBase & { kind: 'tool_result'; for: string; error: boolean; text: string; cut: boolean; launched?: boolean; images?: ImageRef[] })
  | (ItemBase & { kind: 'file'; path: string; caption: string | null })
  | (ItemBase & { kind: 'agent'; title: string; event: AgentEvent; text: string })
  | (ItemBase & { kind: 'notice'; text: string });

export interface LiveText { id: string; kind: 'text'; text: string }
export interface Queued { text: string; at: number; from: 'person' | 'agent'; sender?: string }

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
export interface TreeEdge { from: string; to: string; kind: 'cites' | 'opened' | 'started' | 'continues'; main: boolean }
export interface Tree { nodes: TreeNode[]; edges: TreeEdge[]; projects: string[]; at: number }

export interface ModelRow {
  id: string; label: string; efforts: string[]; default_effort: string | null;
  available: boolean; reason?: string; named_only: boolean;
}
export interface HarnessRow {
  harness: string; platform: Platform; label: string; models: ModelRow[];
  allowance?: { service: string; label: string; error?: string; windows?: { label: string; used_percent: number; resets_at_ms: number }[] }[];
}

export type LivePush =
  | { t: 'sessions'; sessions: Session[]; nodes: NodeStatus[] }
  | ({ t: 'conv'; node: string; id: string } & Omit<ConvPage, 'start'>)
  | { t: 'stale'; node: string; id: string }
  | { t: 'events'; open: EventEntry[] };

export interface Selected { node: string; id: string }

/** The board's standing facts, by name. */
export interface Facts {
  sessions: { sessions: Session[]; nodes: NodeStatus[] };
  selected: Selected | null;
  /** The open Events entries of every session. */
  events: EventEntry[];
  /** The plan of the session on screen, also once it is closed. */
  plan: EventEntry | null;
  /** The model of the session on screen and how full its context is, in percent. */
  about: { model: string | null; percent: number | null } | null;
  view: 'home' | 'session' | 'events' | 'machines';
}

export type Slot = 'tree' | 'chat' | 'new' | 'events' | 'status' | 'files' | 'machines';

/** What a module's index.ts exports as its default. */
export interface Module {
  name: string;
  slot: Slot;
  /** Draw into `target`. The answer takes the module down again. */
  mount(target: HTMLElement, ctx: ModuleContext): () => void;
}

export interface ModuleContext {
  space: import('./space').Space;
  api: import('./api').Api;
}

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

export interface WorkList { todos: Todo[]; work: Work[] }
export interface WorkOutput { text: string; end: string; done: boolean; skipped: boolean }

// --- Machines --------------------------------------------------------------------------------

export interface Sample {
  /** Epoch seconds. */
  ts: number;
  cpu?: number;
  cpu_temp?: number;
  mem?: { used: number; total: number };
  net?: { ip?: string; iface?: string; down?: number; up?: number };
  disks?: { mount: string; used: number; total: number; read?: number; write?: number }[];
  gpus?: { name?: string; util?: number; mem_used?: number; mem_total?: number; temp?: number }[];
}
export interface SshLink { status: 'connected' | 'connecting' | 'disconnecting' | string }
export interface NodeFigures { node?: string; samples: Sample[]; ssh: Record<string, SshLink> | null }
/** `GET /api/machines`: with a node its figures, without every node's under `nodes`. */
export type MachinesAnswer = NodeFigures & { nodes?: Record<string, NodeFigures> };

/** A time of the roster: epoch seconds or an ISO string. */
export type Stamp = number | string | null;
export interface FleetService { service: string; plugin: string | null; tools: string[]; up: boolean; since: Stamp; enabled: boolean }
export interface FleetNode {
  node: string;
  role: string | null;
  portal: string | null;
  last_seen: Stamp;
  down: Stamp;
  sessions: { all: number; need: number };
  services: FleetService[];
  plugins: { name: string; version?: string; core: boolean }[];
  providers: { id: string; ssh?: string; slots: number; running: number; cpus?: number; mem_mb?: number }[];
}
export interface Singleton { tool: string; host: string; service: string | null; health: 'up' | 'down' | 'unknown'; since: Stamp; last_response: Stamp; last_used: Stamp }
export interface Edge { from: string; to: string; network: string; key: 'user' | 'service' }
export interface MeshEntry {
  tool: string;
  plugin: string;
  implements?: string[];
  calls?: { tool?: string; contract?: string; verbs?: string[]; soft?: boolean }[];
}
export interface Fleet {
  nodes: FleetNode[];
  services: Singleton[];
  edges: Edge[];
  mesh: { nodes: { node: string; connected: boolean; entries: MeshEntry[] }[]; calls: { node: string; caller: string; tool: string; n: number }[] };
}

// Files and the terminal.
export interface FileEntry { name: string; dir: boolean; link: boolean; size: number; mtime: number }
export interface FolderList { path: string; parent: string | null; entries: FileEntry[]; cut: boolean }
export interface FileText { path: string; text: string; size: number; mtime: number; hash: string; writable: boolean }
export type ChangeStatus = 'modified' | 'added' | 'deleted' | 'renamed' | 'untracked' | 'conflict';
export interface Changes { root: string | null; branch?: string | null; files?: { path: string; status: ChangeStatus }[]; cut?: boolean }
export interface FileDiff { path: string; before: string; after: string }
