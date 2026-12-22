// The Control panel: one card per session, in one column under sticky section headers. Sections
// are the statuses or the nodes, filters narrow either, and Ended pages in at the bottom. Seats
// shows every chat seat instead, idle ones too, so a seat's settings stay reachable with no agent. A card
// opens a drawer with what the session asks, its approvals, seat settings, todos and Retire.
// Private cards appear only after the live indicator reveals them, and hide again after a minute
// with no activity on the page or when the page goes hidden. Every press is a fetch to alcor's API.
// Live cards come from the package note, read once. Trilium's websocket then patches its labels and
// the page redraws from them. Only an opened drawer reads a card's record.

const firstPackage = api.getNote(SWARM_STATE_ID);
const firstRoster = swarmRoster();
const box = api.$container[0];
const $ = (sel) => box.querySelector(sel);
const origin = await swarmOrigin();
const STATUSES = [["needs_you", "Needs you", "need"], ["working", "Working", "work"], ["idle", "Idle", "idle"]];
const STATUS_RANK = Object.fromEntries(STATUSES.map(([k], i) => [k, i]));
const SEAT_SECTIONS = [["needs_you", "Needs you", "need"], ["error", "Error", "bad"], ["active", "Active", "work"], ["standby", "Standby", "idle"]];
const sections = () => (view.kind === "seats" ? SEAT_SECTIONS : STATUSES);
const rank = (k) => sections().findIndex(([x]) => x === k);
const PAGE = 30;
const NEAR_PX = 200;
const PRIVATE_IDLE_MS = 60000;
// A node that sends no `harnesses` report is an older one: it offers Claude's four models.
const CLAUDE = "cc";
const OLDER_NODE = [{ platform: CLAUDE, label: "Claude Code", allowance: [], models: ["opus", "sonnet", "haiku", "fable"].map((id) => ({
  id, label: id[0].toUpperCase() + id.slice(1), efforts: ["low", "medium", "high"], default_effort: "medium", available: true, named_only: id === "fable" })) }];
const harnessesOf = (node) => ((roster.nodes || []).find((n) => n.name === node) || {}).harnesses || OLDER_NODE;
// The seat rows keep Claude's models only.
const claudeOf = (node) => harnessesOf(node).find((h) => h.platform === CLAUDE) || OLDER_NODE[0];

// What Tony picked survives a reload. Fleet status writes the same key to open a node's sessions.
const saved = remembered(VIEW_KEY, {});
const view = { kind: saved.kind === "seats" ? "seats" : "sessions", group: saved.group === "node" ? "node" : "status",
               sort: saved.sort === "name" ? "name" : "activity", show: "live", nodes: new Set(saved.nodes || []) };
const saveView = () => remember(VIEW_KEY, { kind: view.kind, group: view.group, sort: view.sort, nodes: [...view.nodes] });
let showPrivate = false;
let selected = null;        // card id
let live = [];              // the package's cards: {id, title, section, node, session, active, ...}
let raw = new Map();        // card id -> its package label value, to tell which cards changed
let rec = null;             // the selected card's record: {id, data}
let roster = {};
let ended = [];             // ended cards, in the same shape, read from their notes
let endedMore = false;
let paging = false;
let nearEnd = false;

const label = (n, name) => n.getLabelValue(name) || "";
const visible = (c) => showPrivate || !c.private;
const claudeLink = (url) => (/^https:\/\/claude\.ai\//.test(url || "") ? url : null);

const when = (ts) => (Number(ts) ? new Date(Number(ts) * 1000).toLocaleString() : "");

async function recordOf(cardId) {
  try {
    const note = await api.getNote("swr" + hex(cardId));
    return JSON.parse((note && (await note.getBlob()).content) || "{}");
  } catch (e) { return {}; }
}

function readPackage(note) {
  const next = packageOf(note);
  const changed = (id) => raw.get(id) !== next.get(id);
  const gone = [...raw.keys()].some((id) => !next.has(id));
  if (rec && changed(rec.id)) rec = null;
  raw = next;
  live = [...next].map(([id, v]) => parseCard(id, v)).filter((c) => c && STATUS_RANK[c.section] !== undefined);
  return gone;
}

// An ended card from its note, in the package's shape.
const endedCard = (n) => ({ id: label(n, "cardId"), title: n.title, section: "ended", node: label(n, "node"),
                            session: label(n, "sessionId"), private: n.hasLabel("private"), ended: Number(label(n, "endedAt")) || 0 });

const seatOf = (sid) => (roster.seats || []).find((s) => s.session_id && s.session_id === sid);
const SEAT = "seat:";

// Every seat as a card: its agent's own card when one is live and visible, else a stand-in.
const seatCards = () => (roster.seats || []).map((s) =>
  live.find((c) => s.session_id && c.session === s.session_id && visible(c))
  || { id: SEAT + s.seat, title: s.label, section: "idle", node: s.node, seat: s, where: s.scope || s.seat, line: s.state === "empty" ? "" : s.state });

// A seat's section, and why when it is not plain Active or Standby. Standby: no agent, the next message starts one.
function seatGroup(s, c) {
  const down = (roster.nodes || []).some((n) => n.name === s.node && n.down);
  const until = Number(s.hold_until) * 1000;
  if ((s.held || "").startsWith("outside")) return ["needs_you", `${s.held.slice(8)} wrote from outside the lab; admit them or not`];
  if (c && c.section === "needs_you") return ["needs_you"];
  if (s.held === "scope") return ["error", `its scope ${s.scope} is missing`];
  if (until > Date.now()) return ["error", `4 starts failed; held until ${new Date(until).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}`];
  if (down) return ["error", `${s.node} is down`];
  if (s.paused) return ["error", `the seats on ${s.node} are paused`];
  return [s.state === "empty" ? "standby" : "active"];
}

const cardsInView = () => (view.kind === "seats"
  ? seatCards().map((c) => { const [group, why] = seatGroup(c.seat || seatOf(c.session), c.seat ? null : c); return { ...c, group, line: why || c.line }; })
  : live.filter((c) => visible(c) && !seatOf(c.session)).map((c) => ({ ...c, group: c.section })));
const where = (r) => [r.project, r.scope].filter(Boolean).join("/");
const todos = (r) => (r.todos || []).filter((t) => t && (t.subject || t.content));

// -- the sections ------------------------------------------------------------------------------------------

function card(c) {
  const { id, group, node } = c;
  const kind = (sections().find(([k]) => k === group) || [])[2] || "idle";
  const seat = c.seat || seatOf(c.session);
  return el("button", { type: "button", class: `awm-card ${kind}${c.private ? " awm-priv" : ""}`, "data-card": id,
                        "aria-selected": selected === id ? "true" : "false", onclick: () => select(selected === id ? null : id) },
    el("div", { class: "t" }, c.private ? el("span", { class: "awm-lock", title: "Private" }, "◌") : null, el("span", {}, show(c.title))),
    el("div", { class: "right" },
      c.approvals ? el("span", { class: "awm-tag appr" }, `${c.approvals} to approve`) : null,
      seat ? el("span", { class: "awm-tag seat" }, seat.level || "seat") : null,
      seat && seat.remote_control ? el("span", { class: "awm-tag seat", title: "Remote Control is on" }, "RC") : null,
      view.group === "status" ? el("span", { class: "awm-tag node" }, show(node))
        : el("span", { class: "awm-tag" }, (sections().find(([k]) => k === group) || [, group])[1])),
    c.line ? el("div", { class: "line" }, show(c.line)) : null,
    el("div", { class: "sub" }, el("span", { class: "awm-mono" }, show(c.where)),
      seat ? el("span", {}, [seat.model, seat.effort].filter(Boolean).join(" · ")) : null,
      el("span", { class: "awm-mono age" }, ago(c.created))));
}

function section(key, title, cls, cards, aside = null) {
  return el("section", { "data-section": key },
    el("div", { class: `awm-hd ${cls}` }, el("h2", {}, title), el("span", { class: "n" }, String(cards.length)), aside),
    el("div", { class: "awm-list" }, ...(cards.length ? cards.map(card) : [empty("Nothing here.")])));
}

const byName = new Intl.Collator(undefined, { numeric: true }).compare;
const activity = (c) => c.active || c.created || 0;
const bySort = (a, b) => (view.sort === "activity" && activity(b) - activity(a)) || byName(show(a.title), show(b.title));
const nodeNames = () => [...new Set((roster.nodes || []).map((n) => n.name).concat(live.map((c) => c.node), (roster.seats || []).map((s) => s.node)).filter(Boolean))].sort();

function filterChip(attrs, text, n, pressed, onclick) {
  return el("button", { type: "button", class: "awm-fchip", "aria-pressed": pressed ? "true" : "false", onclick, ...attrs },
    text, " ", el("span", { class: "n" }, String(n)));
}

function draw() {
  const shown = cardsInView();
  const inNodes = (c) => !view.nodes.size || view.nodes.has(c.node);
  const inShow = (c) => view.show === "live" || c.group === view.show;
  const cards = shown.filter((c) => inNodes(c) && inShow(c)).sort(bySort);
  const count = (k) => shown.filter((c) => c.group === k).length;
  const redraw = (change) => () => { change(); saveView(); draw(); drawEnded(); };
  $(".awm-groups").replaceChildren(
    el("div", { class: "awm-seg" }, ...[["sessions", "Sessions"], ["seats", "Seats"]].map(([k, t]) =>
      el("button", { type: "button", "data-kind": k, "aria-pressed": view.kind === k ? "true" : "false",
                     onclick: redraw(() => { view.kind = k; view.show = "live"; }) }, t))),
    el("span", { class: "awm-lbl" }, "Sections"),
    el("div", { class: "awm-seg" }, ...[["status", "Status"], ["node", "Node"]].map(([g, t]) =>
      el("button", { type: "button", "data-group": g, "aria-pressed": view.group === g ? "true" : "false",
                     onclick: redraw(() => { view.group = g; }) }, t))),
    el("span", { class: "awm-lbl" }, "Sort"),
    el("div", { class: "awm-seg" }, ...[["activity", "Activity"], ["name", "Name"]].map(([k, t]) =>
      el("button", { type: "button", "data-sort": k, "aria-pressed": view.sort === k ? "true" : "false",
                     onclick: redraw(() => { view.sort = k; }) }, t))),
    el("span", { class: "awm-lbl" }, "Show"),
    filterChip({ "data-show": "live" }, "Live", shown.length, view.show === "live", redraw(() => { view.show = "live"; })),
    ...sections().map(([k, t]) => filterChip({ "data-show": k }, t, count(k), view.show === k, redraw(() => { view.show = k; }))));
  $(".awm-nodefilter").replaceChildren(el("span", { class: "awm-lbl" }, "Nodes"),
    ...nodeNames().map((n) => filterChip({ "data-node": n }, n, shown.filter((c) => c.node === n).length,
      view.nodes.has(n), redraw(() => { if (!view.nodes.delete(n)) view.nodes.add(n); }))));
  let secs;
  if (view.group === "status") {
    secs = sections().filter(([k]) => view.show === "live" || view.show === k)
      .map(([k, t, cls]) => section(k, t, cls, cards.filter((c) => c.group === k)));
  } else {
    const latest = new Map();
    for (const c of cards) latest.set(c.node, Math.max(latest.get(c.node) || 0, activity(c)));
    const nodes = nodeNames().filter((n) => !view.nodes.size || view.nodes.has(n));
    if (view.sort === "activity") nodes.sort((a, b) => (latest.get(b) || 0) - (latest.get(a) || 0) || byName(a, b));
    secs = nodes.map((n) => {
      const mine = cards.filter((c) => c.node === n).sort((a, b) => rank(a.group) - rank(b.group));
      const need = mine.filter((c) => c.group === "needs_you").length;
      return section(n, n, "node", mine, need ? el("span", { class: "aside need" }, `${need} need you`) : null);
    });
  }
  $(".awm-sections").replaceChildren(...secs);
  endedPart.hidden = view.kind === "seats";
}

// -- Ended ---------------------------------------------------------------------------------------------------------

const endedPart = $(".awm-ended");

function endedRow(c) {
  return el("button", { type: "button", class: `awm-erow${c.private ? " awm-priv" : ""}`, "data-card": c.id, onclick: () => select(c.id) },
    el("span", {}, c.private ? el("span", { class: "awm-lock" }, "◌ ") : null, c.title),
    el("span", { class: "nd" }, el("span", { class: "awm-tag node" }, c.node)),
    el("span", { class: "awm-mono" }, when(c.ended).split(",")[0]));
}

function drawEnded() {
  const rows = ended.filter((c) => visible(c) && (!view.nodes.size || view.nodes.has(c.node)));
  endedPart.querySelector(".awm-list").replaceChildren(...(rows.length ? rows.map(endedRow) : [empty("No ended sessions loaded.")]));
}

const endedPage = async (before) => (await api.searchForNotes(
  `#swarmCard #section=ended${before ? ` #endedAt < ${Number(before)}` : ""} orderBy #endedAt desc limit ${PAGE}`)).map(endedCard);

async function loadEnded() {
  const first = await endedPage(null);
  const have = new Set(first.map((c) => c.id));
  const tail = (first[first.length - 1] || {}).ended || 0;
  // A change reloads only the first page. The older pages Tony scrolled through stay.
  const older = ended.filter((c) => !have.has(c.id) && c.ended <= tail);
  ended = first.concat(older);
  if (!paging) endedMore = first.length === PAGE || older.length > 0;
  drawEnded();
}

async function pageBack() {
  if (paging) return;
  paging = true;
  try {
    while (endedPart.open && endedMore && ended.length && nearEnd) {
      const page = await endedPage(ended[ended.length - 1].ended);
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

// A package change redraws from the labels in hand. A card that left it may have ended.
async function repackage() {
  const gone = readPackage(await api.getNote(SWARM_STATE_ID));
  draw();
  if (gone && endedPart.open) await loadEnded();
  await drawer();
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
  const sel = selected && live.concat(ended).find((c) => c.id === selected);
  if (!on && sel && sel.private) selected = null;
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
    el("div", { class: "sum" }, rich(a.summary)),
    pending ? el("div", { class: "awm-row" },
      el("button", { class: "awm-btn primary", type: "button", onclick: async () => {
        if (await approvalModal(origin, a.request_id)) toast("Approved"); } }, "Approve with passkey"),
      el("button", { class: "awm-btn", type: "button", onclick: () =>
        act(`/api/request/${encodeURIComponent(a.request_id)}/reject`, "Rejected") }, "Reject"))
      : el("div", { class: "awm-row" }, el("span", { class: "awm-tag" }, show(a.state)), el("small", {}, when(a.decided_at || a.requested_at))));
}

// How to open a session on its harness: the `open` its harness reported, else the Remote Control link.
function openHow(open, claude) {
  if (open && open.kind === "command" && open.value) {
    return el("div", { class: "awm-cmd" }, el("code", {}, open.value),
      el("button", { class: "awm-btn awm-sm", type: "button", onclick: () => copy(open.value, "Copied the command") }, "Copy"));
  }
  const url = open && open.kind === "url" && /^https?:\/\//.test(open.value) ? open.value : claude;
  return url ? el("a", { class: "awm-btn", href: url, target: "_blank", rel: "noopener" }, claude === url ? "Open in claude.ai ↗" : "Open session ↗") : null;
}

// Retire takes two presses within ARM_MS. The presses are kept by session, because a card update
// redraws the drawer and replaces the button between them.
const retires = new Map();
const ARM_MS = 5000;

function retireButton(node, sid) {
  const b = el("button", { class: "awm-btn danger awm-retire", type: "button", "data-session": sid });
  const draw = () => {
    const r = retires.get(sid), age = r ? Date.now() - r.at : Infinity;
    const sent = r && r.sent && age < GIVE_UP_MS, armed = r && !r.sent && age < ARM_MS;
    if (r && !sent && !armed) retires.delete(sid);
    if (armed) setTimeout(draw, ARM_MS - age);
    b.disabled = !!sent;
    b.toggleAttribute("data-armed", !!armed);
    b.textContent = sent ? "Retiring…" : armed ? "Press again to retire" : "Retire session";
  };
  b.addEventListener("click", async () => {
    const armed = b.hasAttribute("data-armed");
    retires.set(sid, { at: Date.now(), sent: armed });
    draw();
    if (!armed) return;
    try {
      await swarmCall(origin, "/api/session/retire", { node, session_id: sid });
      toast(`Retiring the session on ${node}`);
    } catch (e) { retires.delete(sid); draw(); toast(e.message, true); }
  });
  draw();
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
  const claude = claudeOf(s.node).models;
  const model = choose("model", claude.map((m) => m.id)), effort = choose("effort", [...new Set(claude.flatMap((m) => m.efforts))]);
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
  const c = selected && [...live, ...ended, ...seatCards()].find((x) => x.id === selected);
  for (const b of box.querySelectorAll(".awm-card")) b.setAttribute("aria-selected", b.dataset.card === selected ? "true" : "false");
  if (!c || !visible(c)) { d.hidden = true; d.replaceChildren(); delete $(".awm-board").dataset.drawer; return; }
  settleSeats();
  if (c.id.startsWith(SEAT)) return seatDrawer(d, c.seat);
  if (!rec || rec.id !== c.id) {
    const data = await recordOf(c.id);
    if (selected !== c.id) return;
    rec = { id: c.id, data };
  }
  const r = rec.data;
  const { section, node, session: sid } = c;
  const seat = seatOf(sid);
  const approvals = r.approvals || [];
  const pending = approvals.filter((a) => a.state === "pending");
  // The asks arrive oldest first. An approval can hide the open one from the reason.
  const asks = r.asks || [], open = asks.find((a) => !a.ended_at);
  const asking = r.reason || (open && open.text);
  const earlier = asks.filter((a) => a.ended_at).reverse();
  const list = todos(r);
  const current = list.findIndex((t) => t.status === "in_progress");
  d.replaceChildren(
    el("div", { class: "awm-dr-hd" },
      el("div", { class: "top" }, el("h2", {}, c.private ? el("span", { class: "awm-lock" }, "◌ ") : null, show(c.title)),
        el("button", { class: "awm-icon", type: "button", "aria-label": "Close", onclick: () => select(null) }, "✕")),
      el("div", { class: "tags" }, el("span", { class: `awm-tag${section === "needs_you" ? " appr" : ""}` }, section.replace("_", " ")),
        el("span", { class: "awm-tag node" }, show(node)), seat ? el("span", { class: "awm-tag seat" }, seat.level || "seat") : null),
      el("div", { class: "acts" },
        openHow(r.open, claudeLink(r.rc_url)),
        ...urlsIn(asking).filter(isAgentBrowser).slice(0, 1).map((u) => el("a", { class: "awm-btn", href: u, target: "_blank", rel: "noopener" }, "Open agent browser ↗")),
        el("button", { class: "awm-btn", type: "button", onclick: () => api.activateNote("swc" + hex(c.id)) }, "Open note"),
        r.source_note ? el("button", { class: "awm-btn", type: "button", onclick: () => api.activateNote(r.source_note) }, "Source note") : null)),
    el("div", { class: "awm-dr-body" },
      asking ? el("div", { class: "awm-sec" }, el("h5", {}, section === "needs_you" ? "Asking" : "Last ask"), el("div", { class: "awm-ask" }, rich(asking))) : null,
      earlier.length ? el("div", { class: "awm-sec" }, el("h5", {}, "Earlier asks"), ...earlier.map((a) => el("div", {},
        el("div", { class: "awm-ask" }, rich(a.text)), el("small", {}, `${when(a.at)} · ${show(a.ended_how).replace("_", " ")}`)))) : null,
      approvals.length ? el("div", { class: "awm-sec" }, el("h5", {}, `Approvals${pending.length ? ` · ${pending.length} pending` : ""}`),
        el("div", { class: "awm-list" }, ...approvals.map(approvalRow))) : null,
      seat ? seatSection(seat) : null,
      el("div", { class: "awm-sec" }, el("h5", {}, "Session"), el("dl", { class: "awm-kv" },
        el("dt", {}, "Scope"), el("dd", { class: "awm-mono" }, where(r) || "–"),
        el("dt", {}, "Started"), el("dd", {}, when(r.created)),
        r.ended_at ? [el("dt", {}, "Ended"), el("dd", {}, when(r.ended_at))] : null,
        r.status ? [el("dt", {}, "Status"), el("dd", {}, show(r.status))] : null,
        el("dt", {}, "Session"), el("dd", {}, el("span", { class: "awm-id", title: "Copy the session id", onclick: () => copy(sid, `Copied ${sid}`) }, sid))),
        r.plan ? el("details", {}, el("summary", {}, "Plan"), el("pre", { class: "awm-plan" }, show(r.plan))) : null),
      list.length ? el("div", { class: "awm-sec" }, el("h5", {}, "Todos"), ...list.map((t, i) => {
        const done = t.status === "completed";
        return el("div", { class: `awm-todo${done ? " done" : ""}${i === current ? " cur" : ""}` },
          el("i", {}, done ? "✓" : i === current ? "▸" : "○"), show(t.subject || t.content));
      })) : null,
      section !== "ended" && node && sid ? el("div", { class: "awm-sec" }, retireButton(node, sid)) : null));
  d.hidden = false;
  $(".awm-board").dataset.drawer = "";
}

// A seat with no live agent: its settings, and where its next agent will run.
function seatDrawer(d, s) {
  d.replaceChildren(
    el("div", { class: "awm-dr-hd" },
      el("div", { class: "top" }, el("h2", {}, show(s.label)),
        el("button", { class: "awm-icon", type: "button", "aria-label": "Close", onclick: () => select(null) }, "✕")),
      el("div", { class: "tags" }, el("span", { class: "awm-tag" }, show(s.state) || "empty"), el("span", { class: "awm-tag node" }, show(s.node)),
        el("span", { class: "awm-tag seat" }, show(s.level) || "seat")),
      claudeLink(s.rc_url) ? el("div", { class: "acts" }, openHow(null, claudeLink(s.rc_url))) : null),
    el("div", { class: "awm-dr-body" }, seatSection(s),
      el("div", { class: "awm-sec" }, el("h5", {}, "Seat"), el("dl", { class: "awm-kv" },
        el("dt", {}, "Seat"), el("dd", { class: "awm-mono" }, show(s.seat)),
        s.scope ? [el("dt", {}, "Scope"), el("dd", { class: "awm-mono" }, s.scope)] : null,
        s.session_id ? [el("dt", {}, "Session"), el("dd", { class: "awm-mono" }, s.session_id)] : null))));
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

const spawn = remembered("awm-spawn", {});

// What the popup has chosen on `node`: the remembered model while its node still lists it and it can
// start, else the first model that can start and is not named-only. Pressing a chip names the model.
function chosen(node) {
  const harnesses = harnessesOf(node);
  const hit = (h, m) => ({ h, m, effort: m.efforts.includes(spawn.effort) ? spawn.effort : m.default_effort || m.efforts[0] || null });
  for (const h of harnesses) {
    const m = h.platform === spawn.platform && h.models.find((x) => x.id === spawn.model);
    if (m && m.available) return hit(h, m);
  }
  for (const h of harnesses) {
    const m = h.models.find((x) => x.available && !x.named_only);
    if (m) return hit(h, m);
  }
  return null;
}

const untilReset = (ms) => {
  const m = Math.round((ms - Date.now()) / 60000);
  return m <= 0 ? "soon" : m < 90 ? `${m}m` : m < 2880 ? `${Math.round(m / 60)}h` : `${Math.round(m / 1440)}d`;
};

const fill = (pct) => { const i = el("i"); i.style.width = `${pct}%`; return i; };

// One bar per allowance window, with what is left shown as a fill of what is used.
function allowanceBars(h) {
  return el("div", { class: "awm-allow" }, ...(h.allowance || []).flatMap((a) => a.error
    ? [el("span", { class: "awm-al err", title: a.error }, `${a.label}: no figure`)]
    : (a.windows || []).map((w) => {
      const pct = Math.max(0, Math.min(100, Math.round(w.used_percent)));
      return el("span", { class: "awm-al", title: `${a.label} · ${w.label} · ${pct}% used${w.resets_at_ms ? ` · resets ${new Date(w.resets_at_ms).toLocaleString()}` : ""}` },
        el("span", { class: "k" }, w.label),
        el("span", { class: "bar", "data-level": pct >= 90 ? "high" : pct >= 70 ? "mid" : "low" }, fill(pct)),
        el("span", { class: "pct" }, `${pct}%`),
        w.resets_at_ms ? el("small", {}, untilReset(w.resets_at_ms)) : null);
    })));
}

function harnessSection(h, pick, repick) {
  const chip = (m) => el("button", { type: "button", class: `opt${m.available ? "" : " off"}`, "data-model": m.id, "aria-pressed": pick && pick.m === m ? "true" : "false",
    "aria-disabled": m.available ? "false" : "true", title: m.available ? m.label : `${m.label}: ${m.reason || "not available"}`,
    onclick: () => { if (m.available) repick({ platform: h.platform, model: m.id }); } },
    m.label || m.id, m.named_only ? el("small", { class: "named", title: "Chosen only by name" }, "named") : null);
  const mine = pick && pick.h === h ? pick : null;
  return el("div", { class: "awm-hs", "data-platform": h.platform },
    el("div", { class: "awm-hh" }, el("span", { class: "awm-lbl" }, h.label || h.platform), allowanceBars(h)),
    h.models.length ? el("div", { class: "awm-r" }, ...h.models.map(chip)) : el("div", { class: "awm-why" }, h.error || "No models reported."),
    ...h.models.filter((m) => !m.available).map((m) => el("div", { class: "awm-why", "data-why": m.id }, `${m.label || m.id}: ${m.reason || "not available"}`)),
    mine && mine.m.efforts.length ? el("div", { class: "awm-r awm-fx" }, el("span", { class: "awm-lbl" }, "Effort"), ...mine.m.efforts.map((e) =>
      el("button", { type: "button", class: "opt", "data-effort": e, "aria-pressed": e === mine.effort ? "true" : "false", onclick: () => repick({ effort: e }) }, e))) : null);
}

$(".awm-new").addEventListener("click", (ev) => openPop(ev.currentTarget, function fill(p) {
  const nodes = nodeChoices(roster).map((n) => n.name);
  if (!nodes.includes(spawn.node)) spawn.node = nodes[0];
  const pick = chosen(spawn.node);
  const repick = (k) => (v) => { spawn[k] = v; remember("awm-spawn", spawn); fill(p); };
  const liveOn = (n) => live.filter((c) => visible(c) && c.node === n).length;
  const again = (change) => { Object.assign(spawn, change); remember("awm-spawn", spawn); fill(p); };
  p.replaceChildren(
    el("span", { class: "awm-lbl" }, "Node"),
    nodes.length ? optRow(nodes, (v) => v === spawn.node, repick("node"), (v) => el("small", {}, String(liveOn(v)))) : empty("No nodes in the roster."),
    ...harnessesOf(spawn.node).map((h) => harnessSection(h, pick, again)),
    el("button", { class: "awm-btn primary", type: "button", disabled: !spawn.node || !pick, onclick: async () => {
      closePop();
      try {
        await swarmCall(origin, "/api/agent", { node: spawn.node, platform: pick.h.platform, model: pick.m.id, ...(pick.effort ? { effort: pick.effort } : {}) });
        toast(`${pick.m.label || pick.m.id} starting on ${spawn.node}`);
      } catch (e) { toast(e.message, true); }
    } }, pick ? `Start ${pick.m.label || pick.m.id} on ${spawn.node}` : "No model can start here"));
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

async function reroster() {
  roster = await swarmRoster();
  draw();
  await drawer();
}

// The package note is loaded before the handlers go on, so Trilium applies every later label row to it.
const [pkg, r0] = await Promise.all([firstPackage, firstRoster]);
roster = r0;
readPackage(pkg);
draw();
status();
entitiesChanged(box, packageChanged, repackage);
entitiesChanged(box, pushed, status);
entitiesChanged(box, rosterChanged, reroster);
