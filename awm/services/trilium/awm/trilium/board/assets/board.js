// The Control panel: one card per session, in one column under sticky section headers. Sections
// are the statuses or the nodes, filters narrow either, and Ended pages in at the bottom. A card
// opens a drawer with what the session asks, its approvals, seat settings, todos and Retire.
// Private cards appear only after the live indicator reveals them, and hide again after a minute
// with no activity on the page or when the page goes hidden. Every press is a fetch to alcor's API.
// The page re-renders when Trilium reports changed entities.

const box = api.$container[0];
const $ = (sel) => box.querySelector(sel);
const origin = await swarmOrigin();
const STATUSES = [["needs_you", "Needs you", "need"], ["working", "Working", "work"], ["idle", "Idle", "idle"]];
const STATUS_RANK = Object.fromEntries(STATUSES.map(([k], i) => [k, i]));
const PAGE = 30;
const NEAR_PX = 200;
const PRIVATE_IDLE_MS = 60000;
const MODELS = ["haiku", "sonnet", "opus", "fable"];
const EFFORTS = ["low", "medium", "high"];
const VIEW_KEY = "awm-board-view";

const remembered = (key, fallback) => { try { return JSON.parse(localStorage.getItem(key)) ?? fallback; } catch (e) { return fallback; } };
const remember = (key, value) => { try { localStorage.setItem(key, JSON.stringify(value)); } catch (e) { /* none */ } };

// What Tony picked survives a reload. Fleet status writes the same key to open a node's sessions.
const saved = remembered(VIEW_KEY, {});
const view = { group: saved.group === "node" ? "node" : "status", show: "live", nodes: new Set(saved.nodes || []) };
const saveView = () => remember(VIEW_KEY, { group: view.group, nodes: [...view.nodes] });
let showPrivate = false;
let selected = null;        // card id
let live = [];              // {note, rec} for every card not ended
let roster = {};
let ended = [];
let endedMore = false;
let paging = false;
let nearEnd = false;
let rendering = false;
let again = false;

const label = (n, name) => n.getLabelValue(name) || "";
const isPrivate = (n) => n.hasLabel("private");
const visible = (n) => showPrivate || !isPrivate(n);
const empty = (text) => el("div", { class: "awm-empty" }, text);
const claudeLink = (url) => (/^https:\/\/claude\.ai\//.test(url || "") ? url : null);

function ago(ts) {
  const v = Number(ts);
  if (!v) return "";
  const s = Math.max(0, Math.round(Date.now() / 1000 - v));
  if (s < 3600) return `${Math.max(1, Math.round(s / 60))}m`;
  if (s < 86400) return `${Math.round(s / 3600)}h`;
  return `${Math.round(s / 86400)}d`;
}

const when = (ts) => (Number(ts) ? new Date(Number(ts) * 1000).toLocaleString() : "");

async function recordOf(cardId) {
  try {
    const note = await api.getNote("swr" + [...new TextEncoder().encode(cardId)].map((b) => b.toString(16).padStart(2, "0")).join(""));
    return JSON.parse((note && (await note.getBlob()).content) || "{}");
  } catch (e) { return {}; }
}

const seatOf = (sid) => (roster.seats || []).find((s) => s.session_id && s.session_id === sid);
const where = (rec) => [rec.project, rec.scope].filter(Boolean).join("/");
const todos = (rec) => (rec.todos || []).filter((t) => t && (t.subject || t.content));
const doing = (rec) => (todos(rec).find((t) => t.status === "in_progress") || {}).subject || show(rec.status);

// -- the sections ------------------------------------------------------------------------------------------

function card(c) {
  const { note, rec } = c;
  const id = label(note, "cardId"), section = label(note, "section"), node = label(note, "node");
  const kind = (STATUSES.find(([k]) => k === section) || [])[2] || "idle";
  const waiting = Number(label(note, "pendingApprovals")) || 0;
  const seat = seatOf(label(note, "sessionId"));
  const line = section === "needs_you" ? show(rec.reason) || doing(rec) : doing(rec);
  return el("button", { type: "button", class: `awm-card ${kind}${isPrivate(note) ? " awm-priv" : ""}`, "data-card": id,
                        "aria-selected": selected === id ? "true" : "false", onclick: () => select(selected === id ? null : id) },
    el("div", { class: "t" }, isPrivate(note) ? el("span", { class: "awm-lock", title: "Private" }, "◌") : null, el("span", {}, note.title)),
    el("div", { class: "right" },
      waiting ? el("span", { class: "awm-tag appr" }, `${waiting} to approve`) : null,
      seat ? el("span", { class: "awm-tag seat" }, "seat") : null,
      view.group === "status" ? el("span", { class: "awm-tag node" }, node)
        : el("span", { class: "awm-tag" }, (STATUSES.find(([k]) => k === section) || [, section])[1])),
    line ? el("div", { class: "line" }, line) : null,
    el("div", { class: "sub" }, el("span", { class: "awm-mono" }, where(rec)),
      seat ? el("span", {}, [seat.model, seat.effort].filter(Boolean).join(" · ")) : null,
      el("span", { class: "awm-mono age" }, ago(rec.created))));
}

function section(key, title, cls, cards, aside = null) {
  return el("section", { "data-section": key },
    el("div", { class: `awm-hd ${cls}` }, el("h2", {}, title), el("span", { class: "n" }, String(cards.length)), aside),
    el("div", { class: "awm-list" }, ...(cards.length ? cards.map(card) : [empty("Nothing here.")])));
}

const nodeNames = () => [...new Set((roster.nodes || []).map((n) => n.name).concat(live.map((c) => label(c.note, "node"))).filter(Boolean))].sort();

function filterChip(attrs, text, n, pressed, onclick) {
  return el("button", { type: "button", class: "awm-fchip", "aria-pressed": pressed ? "true" : "false", onclick, ...attrs },
    text, " ", el("span", { class: "n" }, String(n)));
}

function draw() {
  const shown = live.filter((c) => visible(c.note));
  const inNodes = (c) => !view.nodes.size || view.nodes.has(label(c.note, "node"));
  const inShow = (c) => view.show === "live" || label(c.note, "section") === view.show;
  const cards = shown.filter((c) => inNodes(c) && inShow(c));
  const count = (k) => shown.filter((c) => label(c.note, "section") === k).length;
  const redraw = (change) => () => { change(); saveView(); draw(); drawEnded(); };
  $(".awm-groups").replaceChildren(
    el("span", { class: "awm-lbl" }, "Sections"),
    el("div", { class: "awm-seg" }, ...[["status", "Status"], ["node", "Node"]].map(([g, t]) =>
      el("button", { type: "button", "data-group": g, "aria-pressed": view.group === g ? "true" : "false",
                     onclick: redraw(() => { view.group = g; }) }, t))),
    el("span", { class: "awm-lbl" }, "Show"),
    filterChip({ "data-show": "live" }, "Live", shown.length, view.show === "live", redraw(() => { view.show = "live"; })),
    ...STATUSES.map(([k, t]) => filterChip({ "data-show": k }, t, count(k), view.show === k, redraw(() => { view.show = k; }))));
  $(".awm-nodefilter").replaceChildren(el("span", { class: "awm-lbl" }, "Nodes"),
    ...nodeNames().map((n) => filterChip({ "data-node": n }, n, shown.filter((c) => label(c.note, "node") === n).length,
      view.nodes.has(n), redraw(() => { if (!view.nodes.delete(n)) view.nodes.add(n); }))));
  let secs;
  if (view.group === "status") {
    secs = STATUSES.filter(([k]) => view.show === "live" || view.show === k)
      .map(([k, t, cls]) => section(k, t, cls, cards.filter((c) => label(c.note, "section") === k)));
  } else {
    secs = nodeNames().filter((n) => !view.nodes.size || view.nodes.has(n)).map((n) => {
      const mine = cards.filter((c) => label(c.note, "node") === n)
        .sort((a, b) => STATUS_RANK[label(a.note, "section")] - STATUS_RANK[label(b.note, "section")]);
      const need = mine.filter((c) => label(c.note, "section") === "needs_you").length;
      return section(n, n, "node", mine, need ? el("span", { class: "aside need" }, `${need} need you`) : null);
    });
  }
  $(".awm-sections").replaceChildren(...secs);
}

// -- Ended ---------------------------------------------------------------------------------------------------------

const endedPart = $(".awm-ended");

function endedRow(n) {
  const id = label(n, "cardId");
  return el("button", { type: "button", class: `awm-erow${isPrivate(n) ? " awm-priv" : ""}`, "data-card": id, onclick: () => select(id) },
    el("span", {}, isPrivate(n) ? el("span", { class: "awm-lock" }, "◌ ") : null, n.title),
    el("span", { class: "nd" }, el("span", { class: "awm-tag node" }, label(n, "node"))),
    el("span", { class: "awm-mono" }, when(label(n, "endedAt")).split(",")[0]));
}

function drawEnded() {
  const rows = ended.filter((n) => visible(n) && (!view.nodes.size || view.nodes.has(label(n, "node"))));
  endedPart.querySelector(".awm-list").replaceChildren(...(rows.length ? rows.map(endedRow) : [empty("No ended sessions loaded.")]));
}

const endedPage = (before) => api.searchForNotes(
  `#swarmCard #section=ended${before ? ` #endedAt < ${Number(before)}` : ""} orderBy #endedAt desc limit ${PAGE}`);

async function loadEnded() {
  const first = await endedPage(null);
  const have = new Set(first.map((n) => n.noteId));
  const tail = Number(label(first[first.length - 1] || { getLabelValue: () => "" }, "endedAt")) || 0;
  // A change reloads only the first page. The older pages Tony scrolled through stay.
  const older = ended.filter((n) => !have.has(n.noteId) && Number(label(n, "endedAt")) <= tail);
  ended = first.concat(older);
  if (!paging) endedMore = first.length === PAGE || older.length > 0;
  drawEnded();
}

async function pageBack() {
  if (paging) return;
  paging = true;
  try {
    while (endedPart.open && endedMore && ended.length && nearEnd) {
      const page = await endedPage(label(ended[ended.length - 1], "endedAt"));
      endedMore = page.length === PAGE;
      ended = ended.concat(page);
      drawEnded();
    }
  } finally { paging = false; }
}

endedPart.addEventListener("toggle", () => { if (endedPart.open) loadEnded().then(pageBack); });
new IntersectionObserver((seen) => { nearEnd = seen[seen.length - 1].isIntersecting; if (nearEnd) pageBack(); },
                         { root: $(".awm-scroll"), rootMargin: `${NEAR_PX}px` })
  .observe(endedPart.querySelector(".awm-sentinel"));

// -- render ------------------------------------------------------------------------------------------------------------

async function render() {
  if (rendering) { again = true; return; }
  rendering = true;
  try {
    do {
      again = false;
      const [notes, r] = await Promise.all([
        api.searchForNotes("#swarmCard #section != ended orderBy #updatedAt desc"), swarmRoster(), status()]);
      roster = r;
      live = await Promise.all(notes.filter((n) => STATUS_RANK[label(n, "section")] !== undefined)
        .map(async (note) => ({ note, rec: await recordOf(label(note, "cardId")) })));
      draw();
      if (endedPart.open) await loadEnded();
      await drawer();
    } while (again);
  } finally { rendering = false; }
  pageBack();
}

async function status() {
  const root = await api.getNote(SWARM_BOARD_ID);
  const at = Number(root && root.getLabelValue("queueChangedAt")) || 0;
  const b = $(".awm-live");
  b.querySelector(".txt").textContent = at ? `alcor · ${new Date(at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}` : "alcor has not pushed";
  b.title = at ? `alcor pushed at ${new Date(at * 1000).toLocaleString()}` : "alcor has not pushed yet";
  if (at) delete b.dataset.down; else b.dataset.down = "";
}

// -- private sessions ---------------------------------------------------------------------------------------------------

let idleTimer = null;
const hidePrivate = () => setPrivate(false);
function armHide() {
  clearTimeout(idleTimer);
  if (showPrivate) idleTimer = setTimeout(hidePrivate, PRIVATE_IDLE_MS);
}

function setPrivate(on) {
  if (showPrivate === on) return;
  showPrivate = on;
  if (on) $(".awm-live").dataset.reveal = ""; else delete $(".awm-live").dataset.reveal;
  armHide();
  const sel = selected && live.concat(ended.map((note) => ({ note }))).find((c) => label(c.note, "cardId") === selected);
  if (!on && sel && isPrivate(sel.note)) selected = null;
  draw();
  drawEnded();
  drawer();
}
$(".awm-live").addEventListener("click", () => setPrivate(!showPrivate));
for (const ev of ["pointermove", "keydown", "pointerdown", "wheel", "touchstart"]) {
  box.addEventListener(ev, () => { if (showPrivate) armHide(); }, { passive: true });
}
document.addEventListener("visibilitychange", () => { if (document.hidden && box.isConnected) hidePrivate(); });

// -- the drawer ------------------------------------------------------------------------------------------------------------

async function act(path, ok, body) {
  try { await swarmCall(origin, path, body); toast(ok); } catch (e) { toast(e.message, true); }
}

function approvalRow(a) {
  const pending = a.state === "pending";
  return el("div", { class: "awm-appr", "data-request": show(a.request_id) },
    el("div", { class: "sum" }, show(a.summary)),
    pending ? el("div", { class: "awm-row" },
      el("button", { class: "awm-btn primary", type: "button", onclick: async () => {
        if (await approvalModal(origin, a.request_id)) toast("Approved"); } }, "Approve with passkey"),
      el("button", { class: "awm-btn", type: "button", onclick: () =>
        act(`/api/request/${encodeURIComponent(a.request_id)}/reject`, "Rejected") }, "Reject"))
      : el("div", { class: "awm-row" }, el("span", { class: "awm-tag" }, show(a.state)), el("small", {}, when(a.decided_at || a.requested_at))));
}

// Retire takes two presses. The first arms the button. Leaving it, or a redraw, disarms it.
function retireButton(node, sid) {
  const idle = () => { b.removeAttribute("data-armed"); b.textContent = "Retire session"; };
  const b = el("button", { class: "awm-btn danger awm-retire", type: "button", "data-session": sid,
    onpointerleave: (e) => { if (e.pointerType === "mouse" && !b.disabled) idle(); },
    onblur: () => { if (!b.disabled) idle(); },
    onclick: async () => {
      if (!b.hasAttribute("data-armed")) { b.setAttribute("data-armed", ""); b.textContent = "Press again to retire"; return; }
      b.disabled = true;
      b.textContent = "Retiring…";
      try {
        await swarmCall(origin, "/api/session/retire", { node, session_id: sid });
        toast(`Retiring the session on ${node}`);
      } catch (e) { b.disabled = false; idle(); toast(e.message, true); }
    } }, "Retire session");
  return b;
}

// A flip or a Refresh waits for the seat's answer: a seat event newer than the row it was sent on.
const flips = new Map();
const refreshes = new Map();
const picks = new Map();
const GIVE_UP_MS = 120000;

function answered(waits, s, answer) {
  const w = waits.get(s.seat);
  if (!w) return null;
  if (Date.now() - w.at > GIVE_UP_MS) { waits.delete(s.seat); return null; }
  if (!s[answer] || s.ts === w.ts) return null;
  waits.delete(s.seat);
  return w;
}

function settleSeats() {
  for (const s of roster.seats || []) {
    const f = answered(flips, s, "rc_live");
    if (f) {
      const failed = s.rc_live.startsWith("failed");
      toast(failed ? `${s.label}: Remote Control ${f.want ? "on" : "off"} ${s.rc_live}` : `${s.label}: Remote Control ${s.remote_control ? "on" : "off"}`, failed);
    }
    if (answered(refreshes, s, "refresh_live")) {
      toast(`${s.label}: ${s.model} at ${s.effort} effort ${s.refresh_live === "pending" ? "once its agent is between turns" : "from its next start"}`);
    }
  }
}

function seatSection(s) {
  const pick = picks.get(s.seat) || { model: s.model, effort: s.effort };
  const choose = (name, options) => {
    const opts = options.includes(pick[name]) || !pick[name] ? options : options.concat(pick[name]);
    const sel = el("select", { "aria-label": name }, ...opts.map((v) => el("option", { value: v, selected: v === pick[name] }, v)));
    sel.addEventListener("change", () => picks.set(s.seat, { ...pick, [name]: sel.value }));
    return sel;
  };
  const model = choose("model", MODELS), effort = choose("effort", EFFORTS);
  const waiting = refreshes.has(s.seat) || s.refresh;
  const refresh = el("button", { class: "awm-btn", type: "button", disabled: waiting }, waiting ? "Pending" : "Refresh");
  refresh.addEventListener("click", async () => {
    refresh.disabled = true;
    refresh.textContent = "Pending";
    refreshes.set(s.seat, { ts: s.ts, at: Date.now() });
    try {
      await swarmCall(origin, "/api/seat/refresh", { seat: s.seat, model: model.value, effort: effort.value });
      picks.delete(s.seat);
      toast(`${s.label}: refresh on ${model.value} at ${effort.value} effort requested`);
    } catch (e) { refreshes.delete(s.seat); refresh.disabled = false; refresh.textContent = "Refresh"; toast(e.message, true); }
  });
  const sw = el("input", { type: "checkbox", title: "Remote Control" });
  sw.checked = !!s.remote_control;
  sw.disabled = flips.has(s.seat);
  sw.addEventListener("change", async () => {
    const want = sw.checked;
    sw.checked = !want;
    sw.disabled = true;
    flips.set(s.seat, { want, ts: s.ts, at: Date.now() });
    try {
      // The seat id holds a slash, so it travels in the body.
      await swarmCall(origin, "/api/seat/remote_control", { seat: s.seat, on: want });
      toast(`${s.label}: Remote Control ${want ? "on" : "off"} requested`);
    } catch (e) { flips.delete(s.seat); sw.disabled = false; toast(e.message, true); }
  });
  return el("div", { class: "awm-sec", "data-seat": s.seat }, el("h5", {}, `Seat · ${s.label}`),
    el("div", { class: "awm-row" }, model, effort, refresh),
    el("div", { class: "awm-row" }, el("label", {}, sw, flips.has(s.seat) ? " Remote Control (requested)" : " Remote Control")));
}

async function drawer() {
  const d = $(".awm-drawer");
  const c = selected && (live.find((x) => label(x.note, "cardId") === selected)
    || ended.filter((n) => label(n, "cardId") === selected).map((note) => ({ note }))[0]);
  for (const b of box.querySelectorAll(".awm-card")) b.setAttribute("aria-selected", b.dataset.card === selected ? "true" : "false");
  if (!c || !visible(c.note)) { d.hidden = true; d.replaceChildren(); delete $(".awm-board").dataset.drawer; return; }
  const note = c.note, rec = c.rec || await recordOf(selected);
  const section = label(note, "section"), node = label(note, "node"), sid = label(note, "sessionId");
  const seat = seatOf(sid);
  const approvals = rec.approvals || [];
  const pending = approvals.filter((a) => a.state === "pending");
  const link = claudeLink(rec.rc_url);
  const list = todos(rec);
  const current = list.findIndex((t) => t.status === "in_progress");
  settleSeats();
  d.replaceChildren(
    el("div", { class: "awm-dr-hd" },
      el("div", { class: "top" }, el("h2", {}, isPrivate(note) ? el("span", { class: "awm-lock" }, "◌ ") : null, note.title),
        el("button", { class: "awm-icon", type: "button", "aria-label": "Close", onclick: () => select(null) }, "✕")),
      el("div", { class: "tags" }, el("span", { class: `awm-tag${section === "needs_you" ? " appr" : ""}` }, section.replace("_", " ")),
        el("span", { class: "awm-tag node" }, node), seat ? el("span", { class: "awm-tag seat" }, "seat") : null),
      el("div", { class: "acts" },
        link ? el("a", { class: "awm-btn", href: link, target: "_blank", rel: "noopener" }, "Open in claude.ai ↗") : null,
        el("button", { class: "awm-btn", type: "button", onclick: () => api.activateNote(note.noteId) }, "Open note"),
        rec.source_note ? el("button", { class: "awm-btn", type: "button", onclick: () => api.activateNote(rec.source_note) }, "Source note") : null)),
    el("div", { class: "awm-dr-body" },
      rec.reason ? el("div", { class: "awm-sec" }, el("h5", {}, section === "needs_you" ? "Asking" : "Last ask"), el("div", { class: "awm-ask" }, show(rec.reason))) : null,
      approvals.length ? el("div", { class: "awm-sec" }, el("h5", {}, `Approvals${pending.length ? ` · ${pending.length} pending` : ""}`),
        el("div", { class: "awm-list" }, ...approvals.map(approvalRow))) : null,
      seat ? seatSection(seat) : null,
      el("div", { class: "awm-sec" }, el("h5", {}, "Session"), el("dl", { class: "awm-kv" },
        el("dt", {}, "Scope"), el("dd", { class: "awm-mono" }, where(rec) || "–"),
        el("dt", {}, "Started"), el("dd", {}, when(rec.created)),
        rec.ended_at ? [el("dt", {}, "Ended"), el("dd", {}, when(rec.ended_at))] : null,
        rec.status ? [el("dt", {}, "Status"), el("dd", {}, show(rec.status))] : null,
        el("dt", {}, "Session"), el("dd", {}, el("span", { class: "awm-id", title: "Copy the session id", onclick: async () => {
          try { await navigator.clipboard.writeText(sid); toast(`Copied ${sid}`); } catch (e) { toast("The browser refused the copy.", true); } } }, sid))),
        rec.plan ? el("details", {}, el("summary", {}, "Plan"), el("pre", { class: "awm-plan" }, show(rec.plan))) : null),
      list.length ? el("div", { class: "awm-sec" }, el("h5", {}, "Todos"), ...list.map((t, i) => {
        const done = t.status === "completed";
        return el("div", { class: `awm-todo${done ? " done" : ""}${i === current ? " cur" : ""}` },
          el("i", {}, done ? "✓" : i === current ? "▸" : "○"), show(t.subject || t.content));
      })) : null,
      section !== "ended" && node && sid ? el("div", { class: "awm-sec" }, retireButton(node, sid)) : null));
  d.hidden = false;
  $(".awm-board").dataset.drawer = "";
}

function select(id) {
  selected = id;
  drawer();
}

document.addEventListener("keydown", (ev) => { if (ev.key === "Escape" && selected && box.isConnected) select(null); });

// -- New agent and 2FA pop-ups ------------------------------------------------------------------------------------------

let pop = null;
function closePop() { if (pop) { pop.remove(); pop = null; } }
document.addEventListener("mousedown", (ev) => { if (pop && !pop.contains(ev.target) && !ev.target.closest(".awm-new, .awm-twofa")) closePop(); }, true);

function openPop(anchor, fill) {
  closePop();
  pop = el("div", { class: "awm-pop", role: "dialog" });
  document.body.append(pop);
  fill(pop);
  const r = anchor.getBoundingClientRect();
  pop.style.top = `${r.bottom + 6}px`;
  pop.style.left = `${Math.max(8, Math.min(r.right - pop.offsetWidth, window.innerWidth - pop.offsetWidth - 8))}px`;
}

const optRow = (values, pressed, onpick, extra = () => null) => el("div", { class: "awm-r" }, ...values.map((v) =>
  el("button", { type: "button", class: "opt", "aria-pressed": pressed(v) ? "true" : "false", onclick: () => onpick(v) }, v, extra(v))));

const spawn = remembered("awm-spawn", { model: "opus", effort: "high" });

$(".awm-new").addEventListener("click", (ev) => openPop(ev.currentTarget, function fill(p) {
  const nodes = nodeChoices(roster).map((n) => n.name);
  if (!nodes.includes(spawn.node)) spawn.node = nodes[0];
  const repick = (k) => (v) => { spawn[k] = v; remember("awm-spawn", spawn); fill(p); };
  const liveOn = (n) => live.filter((c) => visible(c.note) && label(c.note, "node") === n).length;
  p.replaceChildren(
    el("span", { class: "awm-lbl" }, "Node"),
    nodes.length ? optRow(nodes, (v) => v === spawn.node, repick("node"), (v) => el("small", {}, String(liveOn(v)))) : empty("No nodes in the roster."),
    el("span", { class: "awm-lbl" }, "Model"), optRow(MODELS, (v) => v === spawn.model, repick("model")),
    el("span", { class: "awm-lbl" }, "Effort"), optRow(EFFORTS, (v) => v === spawn.effort, repick("effort")),
    el("button", { class: "awm-btn primary", type: "button", disabled: !spawn.node, onclick: async () => {
      closePop();
      try {
        await swarmCall(origin, "/api/agent", { node: spawn.node, model: spawn.model, effort: spawn.effort });
        toast(`Agent starting on ${spawn.node}`);
      } catch (e) { toast(e.message, true); }
    } }, spawn.node ? `Start on ${spawn.node}` : "Start"));
}));

$(".awm-twofa").addEventListener("click", (ev) => openPop(ev.currentTarget, (p) => p.replaceChildren(
  el("span", { class: "awm-lbl" }, "Arm 2FA burst"),
  optRow(["1", "2", "4"], () => false, async (n) => { closePop(); if (await twofaModal(origin, n)) toast(`Armed for ${n}`); }))));

// Fleet status opens a node's sessions by writing the view and telling an open panel.
window.addEventListener("awm-board-view", () => {
  if (!box.isConnected) return;
  const v = remembered(VIEW_KEY, {});
  view.group = v.group === "node" ? "node" : "status";
  view.nodes = new Set(v.nodes || []);
  view.show = "live";
  draw();
  drawEnded();
});

// Trilium's note pane scrolls a column of auto heights, so the page takes the pane's height itself
// and its own column scrolls.
(function fitPane() {
  const board = $(".awm-board"), pane = box.closest(".scrolling-container");
  if (!pane) return;
  new ResizeObserver(() => {
    const above = board.getBoundingClientRect().top - pane.getBoundingClientRect().top + pane.scrollTop;
    board.style.height = `${Math.max(320, pane.clientHeight - above)}px`;
  }).observe(pane);
})();

entitiesChanged(box, (lr) => cardsChanged(lr) || rosterChanged(lr), render);
await render();
