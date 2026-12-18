/** The session tree: the home page's ring of sessions, over time, grouped by how they relate. */
import type { Module, ModuleContext, RunState, Tree, TreeNode } from '../../lib/types';
import { buildLayout, chain, type Layout } from './layout.ts';
import { Colors, LINK_WORD, STATE_WORD, clockText, isLive } from './look.ts';
import { Panel, type Chip } from './panel.ts';
import { CSS } from './style.ts';
import { TreeView, type Near } from './view.ts';

const DAYS = 30;
const REFRESH_MS = 3 * 60e3;
const RELOAD_GAP_MS = 15e3;
const FOLD_DEFAULT = 0.15;
const MAX_LINKS = 12;
const MAX_MEMBERS = 10;

function mount(target: HTMLElement, ctx: ModuleContext): () => void {
  const root = document.createElement('div');
  root.className = 'hx-tree';
  target.append(root);

  let layout: Layout | null = null;
  let colors = new Colors([]);
  let nodes = new Map<string, TreeNode>();
  let states = new Map<string, RunState>();
  let selected: string | null = null;
  let group: string | null = null;
  let near: string[] = [];
  const unfolded = new Set<string>();
  const asked = new Set<string>();
  let loading = false;
  let lastLoad = 0;

  const stateOf = (n: TreeNode): RunState => states.get(n.id) ?? (n.live ? n.state : 'stopped');
  const panel = new Panel(root, FOLD_DEFAULT, {
    fold: (v) => view.setFold(v),
    now: () => { unfolded.clear(); select(null); view.home(); },
    go: (id) => select(id, true),
    open: () => selected && openSession(selected),
  });
  root.prepend(Object.assign(document.createElement('style'), { textContent: CSS }));
  const view = new TreeView(panel.plot, { tap });
  view.setFold(FOLD_DEFAULT);

  function openSession(id: string) {
    const n = nodes.get(id);
    if (n) ctx.space.set('selected', { node: n.node, id: n.id });
  }

  function tap(hits: Near[]) {
    if (!layout) return;
    const first = hits[0];
    if (!first) return select(null);
    const id = layout.items[first.index].node.id;
    if (first.group) {
      if (group === id) { unfolded.add(id); select(null); } else { selected = null; group = id; near = []; sync(); }
      return;
    }
    if (selected === id) return openSession(id);
    select(id, false, hits.slice(1).filter((h) => !h.group).map((h) => layout!.items[h.index].node.id));
  }

  function select(id: string | null, center = false, also: string[] = []) {
    selected = id;
    group = null;
    near = also;
    sync();
    const i = id && layout ? layout.index.get(id) : undefined;
    if (center && i !== undefined) view.focus(i);
  }

  const chip = (id: string, word?: string): Chip => ({ id, label: nodes.get(id)?.title || id.slice(0, 8), word });

  function sync() {
    if (!layout) return;
    const L = layout;
    const at = (id: string | null) => (id ? L.index.get(id) ?? -1 : -1);
    const si = at(selected), gi = at(group);
    const open = new Set<number>(unfolded.size ? [...unfolded].map(at).filter((i) => i >= 0) : []);
    if (si >= 0) chain(L, si).forEach((i) => open.add(i));
    const linked = new Set<number>();
    for (const l of selected ? L.links.get(selected) ?? [] : []) if (at(l.id) >= 0) linked.add(at(l.id));
    view.setSelection(si, gi, linked, open);

    const n = selected && nodes.get(selected);
    if (n) {
      const st = stateOf(n);
      panel.session({
        title: n.title || n.id.slice(0, 8), project: n.project ?? 'no project', color: colors.of(n.project), scope: n.scope ?? '', machine: n.node,
        state: STATE_WORD[st], waiting: st === 'waiting', started: clockText(n.first), last: clockText(n.last),
        links: (L.links.get(n.id) ?? []).slice(0, MAX_LINKS).map((l) => chip(l.id, LINK_WORD[l.kind][l.older ? 'in' : 'out'])),
        near: near.map((id) => chip(id)),
      });
    } else if (gi >= 0) {
      const root = L.items[gi], members = L.items.slice(gi, root.end);
      const parts = new Map<string, number>();
      for (const m of members) parts.set(m.node.project ?? 'no project', (parts.get(m.node.project ?? 'no project') ?? 0) + 1);
      panel.group({
        count: members.length, name: root.node.scope?.split('/').pop() || root.node.project || '',
        parts: [...parts].sort((a, b) => b[1] - a[1]).map(([project, k]) => ({ project, color: colors.of(project === 'no project' ? null : project), n: k })),
        members: members.sort((a, b) => b.node.last - a.node.last).slice(0, MAX_MEMBERS).map((m) => chip(m.node.id)),
      });
    } else panel.hint();
  }

  function decorate() {
    if (!layout) return;
    const all = [...nodes.values()];
    panel.setLegend({
      waiting: all.filter((n) => stateOf(n) === 'waiting').length,
      projects: [...colors.counts].sort((a, b) => b[1] - a[1]).map(([name, n]) => ({ name, color: colors.of(name), n })),
    });
    const rank = (n: TreeNode) => (stateOf(n) === 'waiting' ? 2 : isLive(stateOf(n)) ? 1 : 0);
    panel.setTray(layout.tray.slice().sort((a, b) => rank(b) - rank(a) || b.last - a.last).map((n) => ({
      id: n.id, title: n.title || n.id.slice(0, 8), color: colors.of(n.project), state: stateOf(n) === 'stopped' ? clockText(n.last).slice(0, 6) : STATE_WORD[stateOf(n)], waiting: stateOf(n) === 'waiting',
    })));
  }

  function adopt(tree: Tree) {
    const first = layout === null;
    layout = buildLayout(tree);
    nodes = new Map(tree.nodes.map((n) => [n.id, n]));
    colors = new Colors(tree.nodes);
    for (const id of [selected, group]) if (id && !nodes.has(id)) { selected = group = null; }
    view.setLayout(layout, colors, !first);
    view.setStates(states);
    decorate();
    sync();
  }

  async function load() {
    if (loading) return;
    loading = true;
    lastLoad = Date.now();
    try {
      adopt(await ctx.api.tree(DAYS));
      for (const id of states.keys()) if (!nodes.has(id)) asked.add(id);
    } catch {
      if (!layout) panel.hint('The tree did not load', 'It will try again in a few minutes.');
    } finally { loading = false; }
  }

  const stopSessions = ctx.space.watch('sessions', ({ sessions }) => {
    states = new Map(sessions.map((s) => [s.id, s.state]));
    view.setStates(states);
    decorate();
    if (selected) sync();
    const fresh = sessions.some((s) => !nodes.has(s.id) && !asked.has(s.id));
    if (layout && fresh && Date.now() - lastLoad > RELOAD_GAP_MS) void load();
  });
  // Refresh while the tree is on screen, and once more when it comes back after a while.
  const refresh = () => {
    if (document.visibilityState === 'visible' && root.offsetParent !== null && Date.now() - lastLoad >= REFRESH_MS) void load();
  };
  const timer = setInterval(refresh, REFRESH_MS / 3);
  document.addEventListener('visibilitychange', refresh);
  void load();

  return () => {
    stopSessions();
    clearInterval(timer);
    document.removeEventListener('visibilitychange', refresh);
    view.destroy();
    root.remove();
  };
}

const tree: Module = { name: 'tree', slot: 'tree', mount };
export default tree;
