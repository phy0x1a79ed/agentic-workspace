// Fleet status: a verdict, the problems, one card per node in the style of capella's Rainmeter
// skins, the singletons, live SSH connections, the outsource providers, the edge permissions, the
// call graph (callgraph.js) and the plugin grid. The roster note gives the
// fleet. Machine figures come from alcor's metrics route, asked only while this note is on
// screen. One answer for every node arrives with the page's first draw. After it, each node's
// answer holds until the node sends more, so the page runs no timer.

const firstPackage = api.getNote(SWARM_STATE_ID);
const firstRoster = swarmRoster();
const box = api.$container[0];
const $ = (sel) => box.querySelector(sel);
const origin = await swarmOrigin();
const KEEP = 90;                 // samples drawn per graph
const DISK_WARN = 85;
const W = 180, H = 45;
let roster = {};
let counts = new Map();          // node -> {all, need}: live cards, private ones left out
const metrics = new Map();       // node -> {samples, ssh, err, busy}
let onScreen = false;
// Asked before anything else and never waited on: the page draws from the vault and the figures follow.
let first = document.hidden ? null : swarmCall(origin, "/api/metrics", undefined, "GET");
first?.catch(() => {});

const enc = encodeURIComponent;
const last = (a) => a[a.length - 1];
const nodes = () => roster.nodes || [];
// alcor's roster decides silence, so a quiet fleet whose vault copy has not changed stays online.
const silent = (n) => !n.last_seen || n.down;

function bytes(v, unit = "") {
  if (v === undefined || v === null) return "–";
  const k = ["B", "K", "M", "G", "T"];
  let i = 0;
  while (v >= 1000 && i < k.length - 1) { v /= 1024; i++; }
  return `${v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1)}${k[i]}${unit}`;
}


// -- the graphs: a grey histogram with coloured lines over it, as the Rainmeter skins draw them ---------------------------

function histo(a, max) {
  const bw = W / KEEP, off = KEEP - a.length;
  return a.map((v, i) => {
    const h = Math.max(0, Math.min(1, (v || 0) / max)) * H;
    return `M${((off + i) * bw).toFixed(1)},${H}V${(H - h).toFixed(1)}h${bw.toFixed(2)}V${H}Z`;
  }).join("");
}

function line(a, max) {
  const off = KEEP - a.length;
  return a.map((v, i) => `${i ? "L" : "M"}${((off + i) / (KEEP - 1) * W).toFixed(1)},${(H - Math.max(0, Math.min(1, (v || 0) / max)) * H).toFixed(1)}`).join("");
}

function graph(fill, fillMax, lines, left, right) {
  const g = el("div", { class: "awm-graph" });
  const paths = lines.filter(([a]) => a.some((v) => v !== undefined))
    .map(([a, max, colour]) => `<path d="${line(a, max)}" fill="none" stroke="${colour}" stroke-width="1.5" vector-effect="non-scaling-stroke"/>`).join("");
  g.innerHTML = `<svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="none"><path d="${histo(fill, fillMax)}" fill="var(--rm-fill)"/>${paths}</svg>`;
  if (left) g.append(el("span", { class: "lt" }, left));
  if (right) g.append(right);
  return g;
}

const blk = (title, right, ...rest) => el("div", { class: "awm-blk" }, el("div", { class: "awm-r" }, el("span", { class: "ttl" }, title), ...right), ...rest);
const peak = (a, floor) => Math.max(floor, ...a.filter((v) => v !== undefined));

// -- one node card, as cells that line up across the cards -------------------------------------------------------------------

function blocks(n) {
  const m = metrics.get(n.name) || { samples: [] };
  const s = m.samples.slice(-KEEP);
  const now1 = last(s) || {};
  const services = n.services || [];
  const up = services.filter((x) => x.up).length;
  const c = counts.get(n.name) || { all: 0, need: 0 };
  const b = {
    hd: el("div", { class: "awm-rm-hd" },
      n.portal ? el("a", { class: "nm", href: n.portal, target: "_blank", rel: "noopener", title: `open ${n.name}'s portal` }, n.name) : el("span", { class: "nm" }, n.name), el("span", { class: "role" }, n.role),
      silent(n) ? el("span", { class: "r bad", title: "last report" }, `since ${ago(n.last_seen, "never")}`) : el("span", { class: "r" }, "online")),
    ft: el("div", { class: "awm-rm-ft" },
      el("button", { type: "button", "data-sessions": n.name, onclick: () => openSessions(n.name) }, `${c.all} sessions`),
      c.need ? el("span", { class: "need" }, `· ${c.need} need you`) : null,
      el("span", { class: `svc${up < services.length ? " bad" : ""}` }, `${up}/${services.length} services`)),
    disks: [], gpus: [],
  };
  if (!s.length) {
    b.cpu = el("div", { class: "awm-noreport" }, m.err ? `no report: ${m.err}` : onScreen ? "waiting for the node…" : "");
    return b;
  }
  const memPct = s.map((x) => x.mem && x.mem.total ? 100 * x.mem.used / x.mem.total : undefined);
  b.cpu = blk("CPU", [el("span", { class: "use" }, `USE: ${now1.cpu === undefined ? "–" : now1.cpu.toFixed(0)}%`),
    el("span", { class: "mem" }, `MEM: ${now1.mem ? bytes(now1.mem.used) : "–"}`)],
    graph(s.map((x) => x.cpu), 100, [[memPct, 100, "var(--rm-mem)"], [s.map((x) => x.cpu_temp), 100, "var(--rm-temp)"]],
      now1.cpu_temp !== undefined ? `${now1.cpu_temp.toFixed(0)}°C` : null));
  const net = now1.net || {};
  b.ip = blk("ADAPTER IP", [el("span", { class: "use awm-mono" }, net.ip || net.iface || "–")]);
  for (const [key, title] of [["down", "DOWNLOAD"], ["up", "UPLOAD"]]) {
    const a = s.map((x) => x.net && x.net[key]);
    const top = peak(a, 1024);
    b[key] = blk(title, [el("span", { class: "cap" }, `${bytes(net[key], "/s")} | ${bytes(top, "/s")}`)],
      graph(a, top, [[a, top, "var(--rm-mem)"]]));
  }
  b.disks = (now1.disks || []).map((d) => {
    const hist = s.map((x) => (x.disks || []).find((y) => y.mount === d.mount) || {});
    const reads = hist.map((x) => x.read), writes = hist.map((x) => x.write);
    const top = peak(reads.concat(writes), 1 << 20);
    const pct = d.total ? 100 * d.used / d.total : 0;
    return blk(`DISK ${d.mount}`, [el("span", { class: "cap" }, `${bytes(d.total - d.used)} Free / ${bytes(d.total)}`)],
      el("div", { class: "awm-usedbar" }, el("i", { class: pct > DISK_WARN ? "warn" : "", style: `width:${pct.toFixed(0)}%` })),
      graph(reads, top, [[writes, top, "var(--rm-mem)"]], null,
        el("span", { class: "rt" }, el("span", {}, `R ${bytes(d.read, "/s")}`), el("br"), el("span", { class: "r" }, `W ${bytes(d.write, "/s")}`))));
  });
  b.gpus = (now1.gpus || []).map((g, i) => {
    const hist = s.map((x) => (x.gpus || [])[i] || {});
    const memPct = hist.map((x) => x.mem_total ? 100 * x.mem_used / x.mem_total : undefined);
    return blk(g.name || `GPU ${i}`, [el("span", { class: "use" }, `USE: ${g.util === undefined ? "–" : Number(g.util).toFixed(0)}%`),
      el("span", { class: "mem" }, `MEM: ${bytes(g.mem_used)}`)],
      graph(hist.map((x) => x.util), 100, [[memPct, 100, "var(--rm-mem)"], [hist.map((x) => x.temp), 100, "var(--rm-temp)"]],
        g.temp !== undefined ? `${Number(g.temp).toFixed(0)}°C` : null));
  });
  return b;
}

function drawNodes() {
  const all = nodes();
  const wrap = $(".awm-widgets");
  if (!all.length) { wrap.replaceChildren(empty("No nodes reported.")); return; }
  const B = all.map(blocks);
  const maxD = Math.max(0, ...B.map((b) => b.disks.length)), maxG = Math.max(0, ...B.map((b) => b.gpus.length));
  const rows = [["hd", "top"], ["CPU"], ["cpu"], ["Network"], ["ip"], ["down"], ["up"]];
  if (maxD) rows.push(["Disks"], ...Array.from({ length: maxD }, (_, i) => [["disks", i]]));
  if (maxG) rows.push(["Accelerators"], ...Array.from({ length: maxG }, (_, i) => [["gpus", i]]));
  rows.push(["ft", "bot"]);
  const cells = [];
  for (const [key, edge] of rows) {
    const group = typeof key === "string" && /^[A-Z]/.test(key);
    B.forEach((b, col) => {
      const cell = group ? key : Array.isArray(key) ? b[key[0]][key[1]] : b[key];
      cells.push(el("div", { class: `awm-wc${group ? " grp" : ""}${edge ? ` ${edge}` : ""}`, style: `grid-column:${col + 1}` }, cell || ""));
    });
  }
  const left = wrap.scrollLeft;
  wrap.replaceChildren(el("div", { class: "awm-wgrid", style: `grid-template-columns:repeat(${all.length},230px)` }, ...cells));
  wrap.scrollLeft = left;
}

// -- problems, singletons, SSH, plugins ------------------------------------------------------------------------------------------

function problems() {
  const out = [];
  for (const n of nodes()) {
    if (silent(n)) out.push(["bad", n.name, `not reporting since ${ago(n.last_seen, "never")}`]);
    for (const s of n.services || []) if (s.enabled && !s.up) out.push(["bad", n.name, `${s.service} is enabled but not running`]);
    const m = metrics.get(n.name);
    if (m && m.err && !silent(n)) out.push(["warn", n.name, `no machine report: ${m.err}`]);
    for (const d of ((m && last(m.samples)) || {}).disks || []) {
      const pct = d.total ? 100 * d.used / d.total : 0;
      if (pct > DISK_WARN) out.push(["warn", n.name, `disk ${d.mount} is ${pct.toFixed(0)}% full`]);
    }
  }
  for (const s of roster.services || []) if (s.health === "down") out.push(["bad", s.host, `singleton ${s.service} is down`]);
  return out;
}

function sshCells() {
  const names = nodes().map((n) => n.name);
  const hosts = new Set();
  for (const n of names) for (const h of Object.keys((metrics.get(n) || {}).ssh || {})) hosts.add(h);
  return { names, hosts: [...hosts].sort() };
}

const SSH_MARK = { connected: ["g-up", "●"], connecting: ["g-wait", "◌"], disconnecting: ["g-wait", "◌"] };

function drawSsh() {
  const { names, hosts } = sshCells();
  let connected = 0;
  const rows = hosts.map((h) => el("tr", {}, el("th", { class: "p" }, h), ...names.map((n) => {
    const c = ((metrics.get(n) || {}).ssh || {})[h];
    const mk = c && SSH_MARK[c.status];
    if (c && c.status === "connected") connected++;
    return el("td", {}, mk ? el("span", { class: mk[0], title: c.status }, mk[1]) : "");
  })));
  $(".awm-ssh-n").textContent = String(connected);
  $(".awm-ssh").replaceChildren(hosts.length ? el("div", { class: "awm-mx-wrap" }, el("table", { class: "awm-mx" },
    el("thead", {}, el("tr", {}, el("th", { class: "p" }, "host"), ...names.map((n) => el("th", {}, n)))), el("tbody", {}, ...rows)))
    : empty(onScreen ? "No SSH connections reported." : ""));
  return connected;
}

const STATES = {
  up: ["g-up", "●", "running"], off: ["g-off", "○", "stopped"], down: ["g-down", "✕", "failed"],
  lib: ["g-lib", "▪", "library, no service"], host: ["g-up", "◆", "singleton host"],
};
// Switching one of these off can take the Control panel, or the way back to it, with it.
const BREAKS_OPS = new Set(["telemetry", "telemetry-node", "operations", "trilium", "reflection", "auth"]);
const mark = (state, title) => el("span", { class: STATES[state][0], title: title || STATES[state][2] }, STATES[state][1]);

async function toggleService(node, plugin, svc, btn) {
  const on = !svc.enabled;
  if (!on && (plugin.core || BREAKS_OPS.has(svc.service))
      && !window.confirm(`${svc.service} on ${node} is a core service. Switching it off can break the Control panel or the node's links. Switch it off?`)) return;
  btn.disabled = true;
  const body = { node, service: svc.service, on };
  try {
    let out = await swarmCall(origin, "/api/service/toggle", body);
    if (out.needs_approval) {
      if (!await approvalModal(origin, out.request_id)) { btn.disabled = false; return; }
      out = await swarmCall(origin, "/api/service/toggle", body);
    }
    toast(`${svc.service} on ${node}: ${on ? "start" : "stop"} sent`);
  } catch (e) { toast(e.message, true); btn.disabled = false; }
}

function pluginCell(name, n) {
  const plugin = (n.plugins || []).find((p) => p.name === name);
  if (!plugin) return el("td", {});
  if ((roster.services || []).some((s) => s.host === n.name && s.service === name)) return el("td", {}, mark("host"));
  const svc = (n.services || []).find((s) => s.plugin === name || s.service === name);
  if (!svc) return el("td", {}, mark("lib", plugin.version || STATES.lib[2]));
  const state = svc.enabled === false ? "off" : svc.up ? "up" : "down";
  if (name === "reflection" && svc.enabled) return el("td", {}, mark(state));
  const btn = el("button", { type: "button", title: `${STATES[state][2]}: click to ${svc.enabled ? "stop" : "start"}` }, mark(state));
  btn.addEventListener("click", () => toggleService(n.name, plugin, svc, btn));
  return el("td", {}, btn);
}

function drawPlugins() {
  const all = nodes();
  const names = [...new Set(all.flatMap((n) => (n.plugins || []).map((p) => p.name)))].sort();
  const core = new Set(all.flatMap((n) => (n.plugins || []).filter((p) => p.core).map((p) => p.name)));
  $(".awm-plug-n").textContent = `${names.length} plugins across ${all.length} nodes`;
  $(".awm-plugins > div").replaceChildren(
    el("div", { class: "awm-legend" }, ...Object.keys(STATES).map((k) => el("span", {}, mark(k), " ", STATES[k][2]))),
    el("div", { class: "awm-mx-wrap" }, el("table", { class: "awm-mx" },
      el("thead", {}, el("tr", {}, el("th", { class: "p" }, "plugin"), ...all.map((n) => el("th", {}, n.name)))),
      el("tbody", {}, ...names.map((p) => el("tr", { "data-plugin": p },
        el("th", { class: "p" }, p, core.has(p) ? el("small", {}, "core") : null), ...all.map((n) => pluginCell(p, n))))))));
}

function draw() {
  const pr = problems();
  const connected = drawSsh();
  const reporting = nodes().filter((n) => !silent(n)).length;
  const singles = roster.services || [];
  const hosts = [...new Set(singles.map((s) => s.host).filter(Boolean))].sort();
  const v = $(".awm-verdict");
  if (pr.length) v.dataset.problems = ""; else delete v.dataset.problems;
  v.querySelector(".vt").textContent = `${reporting} of ${nodes().length} nodes reporting · ${pr.length ? `${pr.length} problem${pr.length > 1 ? "s" : ""}` : "no problems"}`;
  v.querySelector(".vs").textContent = `${connected} live SSH connections · ${singles.filter((s) => s.health === "up").length} of ${singles.length} singletons up${hosts.length ? ` on ${hosts.join(" and ")}` : ""}`;
  $(".awm-problems").replaceChildren(...(pr.length ? [el("h3", { class: "awm-sh" }, "Problems"), el("div", { class: "awm-probs" },
    ...pr.map(([level, node, text]) => el("div", { class: `awm-prob ${level}` }, el("span", { class: "awm-tag node" }, node), el("span", {}, text))))] : []));
  $(".awm-sgs").replaceChildren(...(singles.length ? singles.map((s) => el("div", { class: "awm-sg" },
    s.health === "up" ? mark("up", "up") : s.health === "down" ? mark("down", "down") : el("span", { class: "g-off", title: "unknown" }, "?"),
    el("span", { class: "awm-mono" }, s.service), el("span", { class: "awm-tag node" }, s.host)))
    : [empty("No singletons in the roster.")]));
  drawNodes();
  if ($(".awm-plugins").open) drawPlugins();
}

// -- the roster's static sections: drawn on a roster change, not on each sample -----------------------------------------------

function drawProviders() {
  const hosts = nodes().filter((n) => (n.providers || []).length);
  $(".awm-prov-n").textContent = String(hosts.reduce((k, n) => k + n.providers.length, 0));
  $(".awm-provs").replaceChildren(...(hosts.length ? hosts.map((n) => el("div", { class: "awm-pg" },
    el("div", { class: "awm-pg-hd" }, silent(n) ? mark("off", "node not reporting") : mark("up", "online"), " ", n.name),
    ...n.providers.map((p) => el("div", { class: "awm-pr" },
      el("span", { class: "awm-mono" }, p.id), p.ssh ? el("span", { class: "awm-tag", title: "its jobs run over ssh here" }, p.ssh) : null,
      el("span", { class: "cap" }, `${p.running}/${p.slots} slots`, p.cpus ? ` · ${p.cpus} cpu` : "", p.mem_mb ? ` · ${bytes(p.mem_mb * 2 ** 20)}` : "")))))
    : [empty("No node reports an outsource provider.")]));
}

const KEY = { user: ["k-user", "U", "user key: a shell login"], service: ["k-svc", "S", "service key"] };

function drawEdges() {
  const edges = (roster.edges || {}).edges || [];
  const names = [...new Set(edges.flatMap((e) => [e.from, e.to]))].sort();
  const at = new Map(edges.map((e) => [`${e.from}>${e.to}`, e]));
  const cell = (from, to) => {
    const e = at.get(`${from}>${to}`);
    if (!e) return el("td", {}, "");
    const [cls, letter, what] = KEY[e.key];
    return el("td", {}, el("span", { class: cls, title: `${from} → ${to} over ${e.network}: ${what}` }, letter));
  };
  $(".awm-edges").replaceChildren(names.length ? el("div", { class: "awm-mx-wrap" }, el("table", { class: "awm-mx" },
    el("thead", {}, el("tr", {}, el("th", { class: "p" }, "from \\ to"), ...names.map((n) => el("th", {}, n)))),
    el("tbody", {}, ...names.map((f) => el("tr", {}, el("th", { class: "p" }, f), ...names.map((t) => cell(f, t)))))))
    : empty("The roster carries no edge list."));
}

// -- the call graph: drawn on a roster change; the force view relaxes again on each drag ---------------------------------------

let cgView = remembered("awm-fleet-cg", "deps");
const cgPos = new Map();         // the force layout's points, kept across redraws so a roster change moves little
const CG_LEGEND = {
  deps: "An arrow per declared call, labelled with its verbs. Dashed: a soft call. Red: a call no plugin answers.",
  place: "One column per node with the tools it serves and their verbs. Italic: a face, served by its host. Faded: a node not connected, shown with its last catalogue.",
  force: `Each plugin on each node, held with its node. A link's weight is its calls in ${CG_DAYS} days. Dashed: declared but never called, a candidate to drop. Drag a node or a plugin.`,
};

function drawPlacement(model) {
  const lv = (v) => el("span", { class: `lv-${v.level}`, title: `${v.level}${v.user ? ", user verb" : ""}` }, v.name);
  return el("div", { class: "awm-place" }, ...placement(model).map((n) => el("div", { class: `col${n.connected ? "" : " off"}` },
    el("h4", {}, n.node, n.connected ? null : el("small", {}, " not connected")),
    ...n.tools.map((t) => el("div", {}, n.connected && t.up ? mark("up", "a build is up") : mark("off", "no build up"), " ",
      el("span", { class: "awm-mono" }, t.tool), t.plugin !== t.tool ? el("small", {}, ` ${t.plugin}`) : null,
      el("div", { class: "verbs" }, ...t.verbs.flatMap((v, i) => (i ? [" ", lv(v)] : [lv(v)]))))),
    ...n.faces.map((f) => el("div", { class: "face", title: `served by ${f.host}` }, `${f.tool} → ${f.host}`)))));
}

function drawForce(wrap, model) {
  const fm = forceModel(model), pos = cgPos;
  forceLayout(fm, { pos });
  wrap.innerHTML = forceSvg(fm, pos);
  let drag = null;
  wrap.onpointerdown = (ev) => {
    const g = ev.target.closest("[data-id],[data-group]");
    if (!g) return;
    const ids = g.dataset.id ? [g.dataset.id] : fm.inst.filter((i) => i.node === g.dataset.group).map((i) => i.id);
    drag = { ids: new Set(ids), x: ev.clientX, y: ev.clientY, scale: 900 / wrap.firstChild.getBoundingClientRect().width };
    wrap.setPointerCapture(ev.pointerId);
  };
  wrap.onpointermove = (ev) => {
    if (!drag) return;
    const [dx, dy] = [(ev.clientX - drag.x) * drag.scale, (ev.clientY - drag.y) * drag.scale];
    [drag.x, drag.y] = [ev.clientX, ev.clientY];
    for (const id of drag.ids) { const p = pos.get(id); p.x += dx; p.y += dy; }
    forceLayout(fm, { pos, pinned: drag.ids, steps: 12 });
    wrap.innerHTML = forceSvg(fm, pos);
  };
  wrap.onpointerup = wrap.onpointercancel = () => { drag = null; };
}

function drawGraph() {
  const model = callModel(roster.mesh);
  for (const b of box.querySelectorAll(".awm-cg-tabs button")) b.setAttribute("aria-pressed", String(b.dataset.view === cgView));
  $(".awm-cg-legend").textContent = CG_LEGEND[cgView];
  const wrap = $(".awm-cg-view");
  wrap.onpointerdown = wrap.onpointermove = wrap.onpointerup = wrap.onpointercancel = null;
  if (!model.plugins.size) return wrap.replaceChildren(empty("The roster carries no catalogue yet."));
  if (cgView === "deps") wrap.innerHTML = depsSvg(model);
  else if (cgView === "place") wrap.replaceChildren(drawPlacement(model));
  else drawForce(wrap, model);
}

for (const b of box.querySelectorAll(".awm-cg-tabs button")) {
  b.addEventListener("click", () => { cgView = b.dataset.view; remember("awm-fleet-cg", cgView); drawGraph(); });
}

// One redraw per microtask, however many answers land together.
let queued = false;
function redraw() {
  if (queued) return;
  queued = true;
  queueMicrotask(() => { queued = false; if (box.isConnected) draw(); });
}

// -- the metrics pull: only while this note is on screen ----------------------------------------------------------------------

function figures(name) {
  if (!metrics.has(name)) metrics.set(name, { samples: [], ssh: null, err: null, busy: false });
  return metrics.get(name);
}

// Keeps the samples newer than the last one held. Returns whether any were.
function take(m, out) {
  const after = (last(m.samples) || {}).ts;
  const fresh = (out.samples || []).filter((s) => !after || s.ts > after);
  m.ssh = out.ssh || null;
  if (!fresh.length) return false;
  m.err = null;
  m.samples = m.samples.concat(fresh).slice(-KEEP);
  return true;
}

function takeAll(all) {
  for (const [name, out] of Object.entries((all && all.nodes) || {})) take(figures(name), out);
}

// Each answer holds at alcor until the node sends more, so an empty answer is asked again. A
// failed answer stops the pull for that node until the note comes on screen again or the roster changes.
async function follow(name) {
  const m = figures(name);
  if (m.busy) return;
  m.busy = true;
  try {
    while (onScreen && box.isConnected) {
      const after = (last(m.samples) || {}).ts;
      let out;
      try {
        out = await swarmCall(origin, `/api/metrics?node=${enc(name)}${after ? `&after=${after}` : ""}`, undefined, "GET");
      } catch (e) { m.err = e.message; redraw(); return; }
      if (!take(m, out)) m.err = "the node sent nothing";
      redraw();
    }
  } finally { m.busy = false; }
}

async function followAll() {
  if (!onScreen) return;
  // One call for every node first, so a sign-in opens once and not once per node.
  const ask = first || swarmCall(origin, "/api/metrics", undefined, "GET");
  first = null;
  try { takeAll(await ask); } catch (e) { return; }
  redraw();
  for (const n of nodes()) if (!silent(n)) follow(n.name);
}

function setOnScreen(seen) {
  const was = onScreen;
  onScreen = seen && !document.hidden && box.isConnected;
  if (onScreen && !was) followAll();
}
let inView = false;
new IntersectionObserver((seen) => { inView = last(seen).isIntersecting; setOnScreen(inView); }).observe(box);
document.addEventListener("visibilitychange", () => setOnScreen(inView));

// -- the Control panel link and the roster --------------------------------------------------------------------------------------

function openSessions(node) {
  remember(VIEW_KEY, { ...remembered(VIEW_KEY, {}), kind: "sessions", group: "node", nodes: [node] });
  window.dispatchEvent(new Event("awm-board-view"));
  api.activateNote(SWARM_BOARD_ID);
}

function countCards(note) {
  counts = new Map();
  for (const [id, v] of packageOf(note)) {
    const c = parseCard(id, v);
    if (!c || c.private) continue;
    const k = counts.get(c.node || "") || { all: 0, need: 0 };
    k.all++;
    if (c.section === "needs_you") k.need++;
    counts.set(c.node || "", k);
  }
}

function paint() {
  drawProviders();
  drawEdges();
  drawGraph();
  draw();
  followAll();
}

async function load() {
  roster = await swarmRoster();
  paint();
}

$(".awm-plugins").addEventListener("toggle", () => { if ($(".awm-plugins").open) drawPlugins(); });

// Trilium's note pane scrolls a column of auto heights, so the page takes the pane's height itself.
(function fitPane() {
  const page = $(".awm-fleet"), pane = box.closest(".scrolling-container");
  if (!pane) return;
  new ResizeObserver(() => {
    const above = page.getBoundingClientRect().top - pane.getBoundingClientRect().top + pane.scrollTop;
    page.style.height = `${Math.max(320, pane.clientHeight - above)}px`;
  }).observe(pane);
})();

// The package note is loaded before the handlers go on, so Trilium applies every later label row to it.
const [pkg, r0] = await Promise.all([firstPackage, firstRoster]);
countCards(pkg);
roster = r0;
paint();
entitiesChanged(box, rosterChanged, load);
entitiesChanged(box, packageChanged, async () => { countCards(await api.getNote(SWARM_STATE_ID)); redraw(); });
