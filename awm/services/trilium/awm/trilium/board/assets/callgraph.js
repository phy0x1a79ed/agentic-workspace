// Fleet status's call-graph views (docs/mcp-curation/call-graph-views.md): dependencies, placement
// and force, drawn from telemetry's merged mesh. Pure functions from data to data or SVG markup, so
// a test runs them under node without a page.

const CG_DAYS = 31;            // the force view's traffic window, as telemetry reads it
const CG_COL = 190, CG_ROW = 28, CG_BOX = 150;

const cgEsc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const cgGet = (m, k, make) => m.get(k) || m.set(k, make()).get(k);

// Every plugin with its tools, nodes and declared calls, and one arrow per declared call to each
// plugin that answers it. A call that resolves nowhere ends at its callee's name, marked missing.
function callModel(mesh) {
  const nodes = (mesh && mesh.nodes) || [];
  const plugins = new Map(), owner = new Map(), providers = new Map();
  for (const n of nodes) for (const e of n.entries || []) {
    const p = cgGet(plugins, e.plugin, () => ({ name: e.plugin, tools: new Set(), nodes: new Set(), calls: new Map() }));
    p.tools.add(e.tool);
    p.nodes.add(n.node);
    owner.set(e.tool, e.plugin);
    for (const k of e.implements || []) cgGet(providers, k, () => new Set()).add(e.plugin);
    for (const c of e.calls || []) {
      const have = cgGet(p.calls, c.tool || c.contract, () => ({ tool: c.tool, contract: c.contract, verbs: new Set(), soft: true }));
      for (const v of c.verbs || []) have.verbs.add(v);
      have.soft = have.soft && !!c.soft;
    }
  }
  const calls = ((mesh && mesh.calls) || []).filter((c) => plugins.has(c.caller) && owner.has(c.tool));
  const traffic = new Map();
  for (const c of calls) traffic.set(`${c.caller}>${owner.get(c.tool)}`, (traffic.get(`${c.caller}>${owner.get(c.tool)}`) || 0) + c.n);
  const arrows = [];
  for (const p of plugins.values()) for (const [callee, c] of p.calls) {
    const to = c.tool ? (owner.has(c.tool) ? [owner.get(c.tool)] : []) : [...(providers.get(c.contract) || [])];
    const base = { from: p.name, verbs: [...c.verbs].sort(), soft: c.soft, contract: c.contract || null };
    if (!to.length) arrows.push({ ...base, to: callee, missing: true, n: 0 });
    for (const t of to) if (t !== p.name) arrows.push({ ...base, to: t, missing: false, n: traffic.get(`${p.name}>${t}`) || 0 });
  }
  return { nodes, plugins, owner, arrows, calls, faces: (mesh && mesh.faces) || [] };
}

// Dependencies: callers left of their callees, one column per depth, cycles cut where they close.
function depsSvg(model) {
  const out = new Map();
  for (const a of model.arrows) cgGet(out, a.from, () => []).push(a.to);
  const depth = new Map(), open = new Set();
  const deep = (p) => {
    if (depth.has(p)) return depth.get(p);
    open.add(p);
    const d = Math.max(-1, ...(out.get(p) || []).filter((q) => !open.has(q)).map(deep)) + 1;
    open.delete(p);
    depth.set(p, d);
    return d;
  };
  const names = [...model.plugins.keys(), ...model.arrows.filter((a) => a.missing).map((a) => a.to)];
  const top = Math.max(0, ...[...new Set(names)].map(deep));
  const cols = new Map();
  for (const p of [...new Set(names)].sort()) cgGet(cols, top - depth.get(p), () => []).push(p);
  const at = new Map();
  for (const [c, ps] of cols) ps.forEach((p, i) => at.set(p, { x: 10 + c * CG_COL, y: 10 + i * CG_ROW }));
  const rows = Math.max(1, ...[...cols.values()].map((ps) => ps.length));
  const w = 20 + (top + 1) * CG_COL, h = 20 + rows * CG_ROW;
  const missing = new Set(model.arrows.filter((a) => a.missing).map((a) => a.to));
  const edges = model.arrows.map((a) => {
    const f = at.get(a.from), t = at.get(a.to);
    const [x1, y1, x2, y2] = [f.x + CG_BOX, f.y + 10, t.x, t.y + 10];
    const bend = Math.max(40, Math.abs(x2 - x1) / 2);
    const cls = ["cg-arrow", a.soft ? "cg-soft" : "", a.missing ? "cg-missing" : ""].filter(Boolean).join(" ");
    const what = `${a.from} → ${a.to}${a.contract ? ` (${a.contract})` : ""}: ${a.verbs.join(", ")}${a.soft ? ", soft" : ""}${a.missing ? ": resolves nowhere" : ""}`;
    const label = a.verbs.length > 2 ? `${a.verbs.slice(0, 2).join(", ")} +${a.verbs.length - 2}` : a.verbs.join(", ");
    return `<g class="${cls}" data-from="${cgEsc(a.from)}" data-to="${cgEsc(a.to)}"><title>${cgEsc(what)}</title>`
      + `<path d="M${x1},${y1} C${x1 + bend},${y1} ${x2 - bend},${y2} ${x2},${y2}" marker-end="url(#cg-head)"/>`
      + `<text x="${(x1 + x2) / 2}" y="${(y1 + y2) / 2 - 3}">${cgEsc(label)}</text></g>`;
  });
  const boxes = [...at].map(([p, { x, y }]) => `<g class="cg-box${missing.has(p) ? " cg-missing" : ""}" data-plugin="${cgEsc(p)}">`
    + `<title>${cgEsc(missing.has(p) ? `${p}: no plugin answers it` : `${p}: ${[...model.plugins.get(p).tools].join(", ")}`)}</title>`
    + `<rect x="${x}" y="${y}" width="${CG_BOX}" height="20" rx="4"/><text x="${x + 8}" y="${y + 14}">${cgEsc(p)}</text></g>`);
  return `<svg class="cg" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}"><defs><marker id="cg-head" viewBox="0 0 8 8" refX="8" refY="4" markerWidth="7" markerHeight="7" orient="auto"><path d="M0,0L8,4L0,8Z"/></marker></defs>${edges.join("")}${boxes.join("")}</svg>`;
}

// Placement: each node with the tools it serves and their verbs' levels, and the faces it reaches.
// A node that is not connected keeps its last catalogue.
function placement(model) {
  return model.nodes.map((n) => ({
    node: n.node,
    connected: n.connected !== false,
    tools: (n.entries || []).map((e) => ({
      tool: e.tool, plugin: e.plugin, up: (e.builds || []).some((b) => b.up),
      verbs: (e.verbs || []).map((v) => ({ name: v.name, level: v.level || "local", user: !!v.user })),
    })).sort((a, b) => a.tool.localeCompare(b.tool)),
    faces: model.faces.filter((f) => f.node === n.node).map((f) => ({ tool: f.tool, host: f.host })),
  })).sort((a, b) => a.node.localeCompare(b.node));
}

// Force: one point per plugin on each node, a link per declared call weighted by its calls in the
// window. A call to a tool its own node serves stays on that node; any other goes to each host.
function forceModel(model) {
  const inst = [], index = new Map();
  for (const n of model.nodes) for (const e of n.entries || []) {
    const id = `${n.node}/${e.plugin}`;
    if (!index.has(id)) index.set(id, inst.push({ id, node: n.node, plugin: e.plugin, connected: n.connected !== false }) - 1);
  }
  const links = new Map();
  const targets = (node, plugin) => index.has(`${node}/${plugin}`) ? [`${node}/${plugin}`] : inst.filter((i) => i.plugin === plugin).map((i) => i.id);
  const link = (a, b) => cgGet(links, `${a}>${b}`, () => ({ a, b, n: 0 }));
  for (const ar of model.arrows) if (!ar.missing) for (const i of inst.filter((x) => x.plugin === ar.from)) for (const t of targets(i.node, ar.to)) link(i.id, t);
  for (const c of model.calls) {
    const from = `${c.node}/${c.caller}`, to = targets(c.node, model.owner.get(c.tool));
    if (index.has(from)) for (const t of to) link(from, t).n += c.n / to.length;
  }
  return { inst, index, links: [...links.values()].filter((l) => l.a !== l.b) };
}

// Lay the points out: each node's plugins hold together, the nodes push apart as groups, and each
// link pulls harder the more calls it carries. `pos` carries over between runs; `pinned` stays put.
function forceLayout(fm, { width = 900, height = 520, pos = new Map(), pinned = new Set(), steps = 300 } = {}) {
  const groups = [...new Set(fm.inst.map((i) => i.node))];
  const R = Math.min(width, height) * 0.32;
  fm.inst.forEach((i, k) => {
    if (pos.has(i.id)) return;
    const g = groups.indexOf(i.node), a = (2 * Math.PI * g) / groups.length, b = k * 2.39996;
    pos.set(i.id, { x: width / 2 + R * Math.cos(a) + 30 * Math.cos(b), y: height / 2 + R * Math.sin(a) + 30 * Math.sin(b) });
  });
  const P = fm.inst.map((i) => pos.get(i.id));
  for (let s = 0; s < steps; s++) {
    const F = P.map(() => ({ x: 0, y: 0 }));
    const centre = new Map();
    fm.inst.forEach((i, k) => { const c = cgGet(centre, i.node, () => ({ x: 0, y: 0, n: 0 })); c.x += P[k].x; c.y += P[k].y; c.n++; });
    for (let i = 0; i < P.length; i++) for (let j = i + 1; j < P.length; j++) {
      const dx = P[i].x - P[j].x, dy = P[i].y - P[j].y, d2 = Math.max(dx * dx + dy * dy, 4), d = Math.sqrt(d2);
      const k = (fm.inst[i].node === fm.inst[j].node ? 900 : 2600) / d2;
      F[i].x += (k * dx) / d; F[i].y += (k * dy) / d; F[j].x -= (k * dx) / d; F[j].y -= (k * dy) / d;
    }
    for (const l of fm.links) {
      const i = fm.index.get(l.a), j = fm.index.get(l.b);
      const dx = P[j].x - P[i].x, dy = P[j].y - P[i].y, d = Math.max(1, Math.hypot(dx, dy));
      const k = 0.004 * (1 + Math.log1p(l.n)) * (d - 90);
      F[i].x += (k * dx) / d; F[i].y += (k * dy) / d; F[j].x -= (k * dx) / d; F[j].y -= (k * dy) / d;
    }
    fm.inst.forEach((i, k) => {
      const c = centre.get(i.node);
      F[k].x += 0.06 * (c.x / c.n - P[k].x) + 0.004 * (width / 2 - P[k].x);
      F[k].y += 0.06 * (c.y / c.n - P[k].y) + 0.004 * (height / 2 - P[k].y);
    });
    const cool = 1 - s / (steps + 1);
    fm.inst.forEach((i, k) => {
      if (pinned.has(i.id)) return;
      P[k].x = Math.min(width - 20, Math.max(20, P[k].x + Math.max(-12, Math.min(12, F[k].x)) * cool));
      P[k].y = Math.min(height - 12, Math.max(24, P[k].y + Math.max(-12, Math.min(12, F[k].y)) * cool));
    });
  }
  return pos;
}

function forceSvg(fm, pos, { width = 900, height = 520 } = {}) {
  const groups = new Map();
  for (const i of fm.inst) cgGet(groups, i.node, () => ({ connected: i.connected, pts: [] })).pts.push(pos.get(i.id));
  const hulls = [...groups].map(([node, g]) => {
    const xs = g.pts.map((p) => p.x), ys = g.pts.map((p) => p.y);
    const [x, y] = [Math.min(...xs) - 16, Math.min(...ys) - 22];
    return `<g class="cg-group${g.connected ? "" : " cg-off"}" data-group="${cgEsc(node)}"><title>${cgEsc(node + (g.connected ? "" : ": not connected, its last catalogue"))}</title>`
      + `<rect x="${x}" y="${y}" width="${Math.max(...xs) - x + 16}" height="${Math.max(...ys) - y + 16}" rx="10"/><text x="${x + 8}" y="${y + 13}">${cgEsc(node)}</text></g>`;
  });
  const lines = fm.links.map((l) => {
    const a = pos.get(l.a), b = pos.get(l.b), n = Math.round(l.n);
    const what = n ? `${l.a} → ${l.b}: ${n} calls in ${CG_DAYS} days` : `${l.a} → ${l.b}: declared, no calls in ${CG_DAYS} days, a candidate to drop from [[calls]]`;
    return `<line class="cg-link${n ? "" : " cg-unused"}" x1="${a.x.toFixed(1)}" y1="${a.y.toFixed(1)}" x2="${b.x.toFixed(1)}" y2="${b.y.toFixed(1)}" stroke-width="${(1 + Math.log2(1 + n)).toFixed(2)}"><title>${cgEsc(what)}</title></line>`;
  });
  const dots = fm.inst.map((i) => {
    const p = pos.get(i.id);
    return `<g class="cg-dot${i.connected ? "" : " cg-off"}" data-id="${cgEsc(i.id)}"><circle cx="${p.x.toFixed(1)}" cy="${p.y.toFixed(1)}" r="5"/><text x="${(p.x + 8).toFixed(1)}" y="${(p.y + 4).toFixed(1)}">${cgEsc(i.plugin)}</text></g>`;
  });
  return `<svg class="cg" viewBox="0 0 ${width} ${height}" width="100%" height="${height}">${hulls.join("")}${lines.join("")}${dots.join("")}</svg>`;
}

if (typeof module !== "undefined") module.exports = { callModel, depsSvg, placement, forceModel, forceLayout, forceSvg };
