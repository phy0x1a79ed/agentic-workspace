// The Trilium shell on desktop: a note that is already open in another tab focuses that tab, the
// launcher folds behind one button, and the note tree slides in from the left edge unless pinned.
// Every rule hangs off body.awm-shell, which this script sets, so a failed script leaves Trilium's
// own shell in place.

const ctx = window.glob && window.glob.appContext;
const SHELL_CSS = `
body.awm-shell #launcher-pane { display: none !important; }
body.awm-shell.awm-launch-open #launcher-pane { display: flex !important; }
.awm-launch { flex: none; align-self: center; margin: 0 4px; width: 30px; height: 28px; border-radius: 6px; border: 0;
  background: transparent; color: var(--launcher-pane-text-color, inherit); cursor: pointer; display: grid; place-items: center; }
.awm-launch:hover, body.awm-launch-open .awm-launch { background: var(--hover-item-background-color, rgba(127,127,127,.2)); }
body.awm-shell:not(.awm-tree-pinned) #left-pane { position: fixed !important; top: 40px; bottom: 0; left: 0; width: 280px !important; height: auto !important;
  z-index: 1000; transform: translateX(-102%); transition: transform .18s ease; box-shadow: 12px 0 40px rgba(0,0,0,.35); }
body.awm-shell.awm-launch-open.awm-tree-open:not(.awm-tree-pinned) #left-pane, body.awm-shell.awm-launch-open .awm-edge { left: 53px; }
body.awm-shell.awm-tree-open:not(.awm-tree-pinned) #left-pane { transform: none; }
body.awm-shell:not(.awm-tree-pinned) #horizontal-main-container > .gutter { display: none; }
body.awm-shell:not(.awm-tree-pinned) #rest-pane { width: auto !important; flex: 1 1 0; }
.awm-edge { position: fixed; top: 40px; bottom: 0; left: 0; width: 12px; z-index: 999; }
body.awm-tree-pinned .awm-edge { display: none; }
#left-pane .tree-actions .awm-pin[aria-pressed="true"] { color: var(--main-text-color, inherit); background: var(--hover-item-background-color, rgba(127,127,127,.2)); }
@media (prefers-reduced-motion: reduce) { body.awm-shell #left-pane { transition: none; } }
`;

const remembered = (key) => { try { return localStorage.getItem(key) === "1"; } catch (e) { return false; } };
const remember = (key, on) => { try { localStorage.setItem(key, on ? "1" : "0"); } catch (e) { /* none */ } };

// -- an open note focuses its tab -----------------------------------------------------------------------------------------

// The tree, links and scripts all load a note into the active context with setNote. When another
// tab already shows that note, focus it instead. Empty contexts, popups and dialogs keep the
// normal path, so a new tab still opens its note.
function patchSetNote(noteContext) {
  const proto = Object.getPrototypeOf(noteContext);
  if (proto.awmFocusesOpenTab) return;
  proto.awmFocusesOpenTab = true;
  const setNote = proto.setNote;
  proto.setNote = async function (notePath, opts = {}) {
    const tabs = ctx.tabManager;
    const noteId = String(notePath || "").split("/").pop();
    if (noteId && this.note && this.note.noteId !== noteId && this === tabs.getActiveContext() && !opts.keepActiveDialog) {
      const mine = this.getMainContext();
      const open = tabs.getNoteContexts().find((c) => c.getMainContext() !== mine && c.note && c.note.noteId === noteId);
      if (open) {
        await tabs.activateNoteContext(open.ntxId);
        return open;
      }
    }
    return setNote.call(this, notePath, opts);
  };
}

// -- the launcher and the tree ---------------------------------------------------------------------------------------------

function shell() {
  const body = document.body;
  document.head.append(Object.assign(document.createElement("style"), { id: "awm-shell-style", textContent: SHELL_CSS }));
  body.classList.add("awm-shell");
  body.classList.toggle("awm-tree-pinned", remembered("awm-tree-pinned"));

  const launch = Object.assign(document.createElement("button"), { className: "awm-launch", type: "button", title: "Launcher" });
  launch.setAttribute("aria-label", "Show the launcher");
  launch.innerHTML = '<svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M2 4h12M2 8h12M2 12h12"/></svg>';
  launch.addEventListener("click", () => body.classList.toggle("awm-launch-open"));

  const pane = document.getElementById("left-pane");
  const edge = Object.assign(document.createElement("div"), { className: "awm-edge" });
  const pin = Object.assign(document.createElement("button"), { className: "awm-pin tree-floating-button bx bx-pin", type: "button", title: "Keep the tree open" });
  const pinned = () => body.classList.contains("awm-tree-pinned");
  pin.setAttribute("aria-pressed", String(pinned()));
  pin.addEventListener("click", () => {
    const on = !pinned();
    body.classList.toggle("awm-tree-pinned", on);
    body.classList.remove("awm-tree-open");
    pin.setAttribute("aria-pressed", String(on));
    remember("awm-tree-pinned", on);
  });
  const open = () => body.classList.add("awm-tree-open");
  // A context menu or dropdown from the tree lives outside it. Leaving for one keeps the tree open.
  const menuOpen = () => document.querySelector("#context-menu-container[style*='block'], .dropdown-menu.show");
  edge.addEventListener("pointerenter", open);
  // A drag cancels the pointer, which fires pointerleave with the mouse still on the tree. Until the
  // drag ends, the element under it decides whether the tree shows.
  let dragging = false;
  document.addEventListener("dragstart", () => { dragging = true; }, true);
  for (const end of ["drop", "dragend"]) document.addEventListener(end, () => { dragging = false; }, true);
  document.addEventListener("dragenter", (ev) => {
    if (!pinned()) body.classList.toggle("awm-tree-open", pane.contains(ev.target) || edge.contains(ev.target));
  }, true);
  // Leaving the pane or the edge strip for anywhere but the other one closes the tree.
  const leave = (ev) => {
    const to = ev.relatedTarget;
    if (dragging || pinned() || menuOpen() || (to && (pane.contains(to) || edge.contains(to)))) return;
    body.classList.remove("awm-tree-open");
  };
  pane.addEventListener("pointerleave", leave);
  edge.addEventListener("pointerleave", leave);
  document.addEventListener("pointerdown", (ev) => {
    if (!pinned() && !pane.contains(ev.target) && !edge.contains(ev.target) && !menuOpen()) body.classList.remove("awm-tree-open");
  }, true);
  (pane.querySelector(".tree-actions") || pane).append(pin);
  document.querySelector(".tab-row-container").prepend(launch);
  body.append(edge);
}

if (ctx && !document.body.classList.contains("mobile") && document.getElementById("left-pane") && !document.getElementById("awm-shell-style")) {
  shell();
  const first = ctx.tabManager.getNoteContexts()[0];
  if (first) patchSetNote(first);
  else ctx.registerHandler("newNoteContextCreated", ({ noteContext }) => patchSetNote(noteContext));
}
