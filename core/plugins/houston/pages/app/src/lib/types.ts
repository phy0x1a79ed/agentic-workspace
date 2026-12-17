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

interface ItemBase { id: string; at: number }
export type Item =
  | (ItemBase & { kind: 'user'; text: string; from: 'person' | 'agent' | 'system'; sender?: string; images?: ImageRef[] })
  | (ItemBase & { kind: 'text'; text: string })
  | (ItemBase & { kind: 'tool'; tool: string; title: string; input: string; cut: boolean })
  | (ItemBase & { kind: 'tool_result'; for: string; error: boolean; text: string; cut: boolean; images?: ImageRef[] })
  | (ItemBase & { kind: 'file'; path: string; caption: string | null })
  | (ItemBase & { kind: 'notice'; text: string });

export interface LiveText { id: string; kind: 'text'; text: string }
export interface Queued { text: string; at: number }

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
}

export interface Lock { open: boolean; until: number | null }
export interface Me { subject: string; signed_in_until: number; lock: Lock; unlock_url: string }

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
/** `from` is the older session. Strongest kind first: started, cites, read, message, git, continues, similar. */
export interface TreeEdge { from: string; to: string; kind: 'started' | 'cites' | 'read' | 'message' | 'git' | 'continues' | 'similar' }
export interface Tree { nodes: TreeNode[]; edges: TreeEdge[]; at: number }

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
  | ({ t: 'lock' } & Lock);

export interface Selected { node: string; id: string }

/** The board's standing facts, by name. */
export interface Facts {
  sessions: { sessions: Session[]; nodes: NodeStatus[] };
  selected: Selected | null;
  lock: Lock;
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

// Files and the terminal.
export interface FileEntry { name: string; dir: boolean; link: boolean; size: number; mtime: number }
export interface FolderList { path: string; parent: string | null; entries: FileEntry[]; cut: boolean }
export interface FileText { path: string; text: string; size: number; mtime: number; hash: string; writable: boolean }
export type ChangeStatus = 'modified' | 'added' | 'deleted' | 'renamed' | 'untracked' | 'conflict';
export interface Changes { root: string | null; branch?: string | null; files?: { path: string; status: ChangeStatus }[]; cut?: boolean }
export interface FileDiff { path: string; before: string; after: string }
