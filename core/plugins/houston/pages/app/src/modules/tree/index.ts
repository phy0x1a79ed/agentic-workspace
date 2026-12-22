/** The session tree: rows of sessions over time, next to the sessions they continue. */
import { store, when } from '../../lib/format';
import type { Module, ModuleContext, RunState, Tree, TreeNode } from '../../lib/types';
import { buildLayout, type Layout } from './layout.ts';
import { colorOf, LINK_WORD, NO_PROJECT, STATE, titleOf } from './look.ts';
import { Panel } from './panel.ts';
import { CSS } from './style.ts';
import { TreeView } from './view.ts';

const DAYS = 30;
const OLD_MS = 3 * 60e3;
const RELOAD_GAP_MS = 10e3;
const RETRY_MS = 60e3;
const MAX_LINKS = 12;

function mount(target: HTMLElement, ctx: ModuleContext): () => void {
  const root = document.createElement('div');
  root.className = 'hx-tree';
  target.append(root);

  const lastChat = store('houston.tree.chat');
  let tree: Tree | null = null;
  let layout: Layout | null = null;
  let nodes = new Map<string, TreeNode>();
  let states = new Map<string, RunState>();
  let known = '';
  let selected: string | null = null;
  let open = lastChat.get();
  let runningOnly = false;

  const stateOf = (n: TreeNode): RunState => states.get(n.id) ?? (n.live ? n.state : 'stopped');
  const panel = new Panel(root, {
    running: (on) => showRunningOnly(on),
    find: () => { if (open) reveal(open); },
    zoom: (v) => view.setZoom(v),
    go: (id) => reveal(id),
    open: () => { if (selected) openChat(selected); },
  });
  root.prepend(Object.assign(document.createElement('style'), { textContent: CSS }));
  const view = new TreeView(panel.plot, {
    tap: (id) => { if (id) openChat(id); else select(null); },
    zoomed: (v) => panel.setZoom(v),
    shown: () => refresh(),
  });

  /** An ended session can lack its machine, so the server then looks for the one that holds the chat. */
  async function openChat(id: string) {
    const n = nodes.get(id);
    if (!n) return;
    select(id);
    try {
      n.node ||= (await ctx.api.where(id)).node;
    } catch {
      if (selected === id) panel.hint('No machine that is on holds this chat any more.');
      return;
    }
    if (selected === id) ctx.space.set('selected', { node: n.node, id });
  }

  function showRunningOnly(on: boolean) {
    runningOnly = on;
    panel.setRunning(on);
    arrange();
  }

  function reveal(id: string) {
    if (!layout?.byId.has(id)) showRunningOnly(false);
    select(id);
    view.find(id);
  }

  function select(id: string | null) {
    selected = id;
    view.setMarks(selected, open);
    const n = id ? nodes.get(id) : undefined;
    if (!n || !layout) return panel.hint();
    panel.details({
      title: titleOf(n), project: n.project ?? NO_PROJECT, color: colorOf(tree!.projects, n.project), scope: n.scope, machine: n.node,
      state: STATE[stateOf(n)].word, started: when(n.first), last: when(n.last),
      links: layout.links.get(n.id)!.slice(0, MAX_LINKS).map((l) => ({ id: l.id, word: LINK_WORD[l.kind][l.older ? 'in' : 'out'], label: titleOf(nodes.get(l.id)!) })),
    });
  }

  function arrange() {
    if (!tree) return;
    layout = buildLayout(tree, (n) => stateOf(n) !== 'stopped', runningOnly);
    nodes = new Map(tree.nodes.map((n) => [n.id, n]));
    view.setLayout(layout, tree.projects, stateOf);
    panel.setFind(!!open && nodes.has(open));
    select(selected && nodes.has(selected) ? selected : null);
  }

  let loading = false;
  let stale = true;
  let loadedAt = 0;
  let timer = 0;
  const onScreen = () => document.visibilityState === 'visible' && root.offsetParent !== null;

  async function load() {
    if (loading || !onScreen()) return;
    loading = true;
    stale = false;
    loadedAt = Date.now();
    let wait = RELOAD_GAP_MS;
    try {
      tree = await ctx.api.tree(DAYS);
      arrange();
    } catch {
      stale = true;
      wait = RETRY_MS;
      if (!tree) panel.hint('The tree did not load. It will try again in a minute.');
    }
    loading = false;
    if (stale) timer = window.setTimeout(load, wait);
  }

  function reload() {
    stale = true;
    if (loading) return;
    clearTimeout(timer);
    timer = window.setTimeout(load, Math.max(0, loadedAt + RELOAD_GAP_MS - Date.now()));
  }

  function refresh() { if (stale || Date.now() - loadedAt > OLD_MS) reload(); }

  const off = [
    // A session that starts, ends or finishes a turn can bring a new link. One that moves or is renamed changes its place or label.
    ctx.space.watch('sessions', ({ sessions }) => {
      const now = sessions.map((s) => [s.id, s.state, s.name, s.project, s.scope].join(' ')).sort().join();
      if (now === known) return;
      known = now;
      states = new Map(sessions.map((s) => [s.id, s.state]));
      arrange();
      reload();
    }),
    ctx.space.watch('selected', (s) => {
      if (!s) return;
      open = s.id;
      lastChat.set(open);
      panel.setFind(nodes.has(open));
      select(open);
    }),
  ];
  document.addEventListener('visibilitychange', refresh);
  panel.hint('Loading the tree.');
  reload();

  return () => {
    off.forEach((f) => f());
    clearTimeout(timer);
    document.removeEventListener('visibilitychange', refresh);
    view.destroy();
    root.remove();
  };
}

const tree: Module = { name: 'tree', slot: 'tree', mount };
export default tree;
