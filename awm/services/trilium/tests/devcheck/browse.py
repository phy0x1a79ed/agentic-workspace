"""Open the Control panel, Fleet status and a note in the dev vault and assert what a person would see.

Env awm-queue (playwright). Needs the dev server on 37750, alcor_stub on 37751 and seed.py run.
"""

from __future__ import annotations

import json
import os
import sys
import urllib.request
from pathlib import Path

from playwright.sync_api import sync_playwright

VAULT = "http://127.0.0.1:37750"
ALCOR = "http://127.0.0.1:37751"
SHOTS = Path(os.environ.get("SHOTS", "/tmp/awm-shots"))
SHOTS.mkdir(parents=True, exist_ok=True)
results: list[tuple[str, bool, str]] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    results.append((name, bool(ok), detail))
    print(("PASS " if ok else "FAIL ") + name + (f"  [{detail}]" if detail else ""))


def calls(prefix: str = "") -> list[dict]:
    return [c for c in json.load(urllib.request.urlopen(f"{ALCOR}/_calls")) if c.get("path", "").startswith(prefix)]


def stub(method: str, path: str) -> None:
    urllib.request.urlopen(urllib.request.Request(f"{ALCOR}/{path}", method=method))


def settle(page) -> None:
    """Trilium restores the tabs of earlier runs; keep only the active one so selectors are unique."""
    page.wait_for_selector(".fancytree-node", state="attached", timeout=60000)
    page.evaluate("glob.appContext.triggerCommand('closeOtherTabs', "
                  "{ntxId: glob.appContext.tabManager.getActiveContext().ntxId})")
    page.wait_for_timeout(700)


def open_note(page, path: str, ready: str) -> None:
    page.goto(f"{VAULT}/#root/{path}")
    settle(page)
    for _ in range(4):  # the dev server's on-demand bundler sometimes fails the first module fetch
        try:
            page.locator(ready).locator("visible=true").first.wait_for(timeout=20000)
            return
        except Exception:
            page.reload()
            settle(page)
    page.locator(ready).locator("visible=true").first.wait_for(timeout=30000)


def set_hidden(page, hidden: bool) -> None:
    page.evaluate("h => { Object.defineProperty(document, 'hidden', {value: h, configurable: true});"
                  " document.dispatchEvent(new Event('visibilitychange')); }", hidden)


def heads(page) -> list[str]:
    return page.eval_on_selector_all(".awm-board .awm-sections .awm-hd h2", "e => e.map(x => x.textContent)")


def board(page) -> None:
    open_note(page, "iF0A3SWEGqUx/awmSwarmBoard", ".awm-card")
    page.evaluate("localStorage.removeItem('awm-board-view')")
    page.reload()
    settle(page)
    page.locator(".awm-card").locator("visible=true").first.wait_for(timeout=30000)
    check("status sections: Needs you, Working, Idle", heads(page) == ["Needs you", "Working", "Idle"], str(heads(page)))
    check("no 'null' on the cards", "null" not in page.inner_text(".awm-sections").lower())
    check("a private card is hidden and uncounted",
          not page.query_selector("[data-card=stub-private]") and page.inner_text("[data-show=working] .n") == "1")
    page.screenshot(path=str(SHOTS / "board-1.png"))

    page.click(".awm-live")
    page.wait_for_selector(".awm-card.awm-priv[data-card=stub-private]")
    check("the live indicator reveals private cards with an outline",
          page.eval_on_selector(".awm-priv", "e => getComputedStyle(e).outlineStyle") == "dashed")
    set_hidden(page, True)
    set_hidden(page, False)
    check("a hidden page hides private cards again", not page.query_selector("[data-card=stub-private]"))

    page.click("[data-group=node]")
    check("node sections", heads(page) == ["alcor", "altair", "deneb", "lyra", "mizar"], str(heads(page)))
    page.click(".awm-nodefilter [data-node=altair]")
    check("a node filter narrows the sections", heads(page) == ["altair"], str(heads(page)))
    page.click(".awm-nodefilter [data-node=altair]")
    page.click("[data-group=status]")

    # New agent: the first press has no cookie, so a 401 opens the sign-in frame and the call repeats.
    page.click(".awm-new")
    nodes = page.eval_on_selector_all(".awm-pop .awm-r:first-of-type .opt", "e => e.map(x => x.firstChild.textContent)")
    check("New agent nodes: fewest 7-day sessions first, no deneb", nodes == ["alcor", "lyra", "altair", "mizar"], str(nodes))
    for value in ("altair", "sonnet", "medium"):
        page.click(f".awm-pop .opt:text-is('{value}')") if value != "altair" else page.click(".awm-pop .opt >> text=altair")
    frames: list[str] = []
    page.on("framenavigated", lambda f: frames.append(f.url))
    page.click(".awm-pop .awm-btn.primary")
    page.wait_for_function("[...document.querySelectorAll('.awm-toast')].some(t => t.textContent.includes('Agent starting'))", timeout=15000)
    check("a 401 opens the sign-in frame, then the call repeats", any("/signin?frame=1" in u for u in frames), str(frames))
    agent = calls("/api/agent")
    check("New agent posts node, model and effort",
          agent and agent[-1]["body"] == {"node": "altair", "model": "sonnet", "effort": "medium"}, str(agent[-1:]))

    page.click("[data-card=stub-needs]")
    page.wait_for_selector(".awm-drawer:not([hidden]) .awm-ask")
    drawer = page.inner_text(".awm-drawer")
    check("the drawer shows the ask, todos and a claude.ai link",
          "Which layout" in drawer and "draft" in drawer and page.query_selector(".awm-drawer a[href^='https://claude.ai/']"), drawer[:120])
    appr = page.eval_on_selector_all(".awm-drawer .awm-appr", "e => e.map(x => x.querySelector('button') ? 'pending' : 'past')")
    check("approvals: pending first", appr == ["pending", "past"], str(appr))
    page.click(".awm-drawer button:text-is('Approve with passkey')")
    page.wait_for_selector(".awm-shade iframe")
    check("Approve opens alcor's modal", "/modal/approve/req-1" in page.get_attribute(".awm-shade iframe", "src"))
    page.frame_locator(".awm-shade iframe").locator("#go").click()
    page.wait_for_function("!document.querySelector('.awm-shade')")
    page.click(".awm-drawer button:text-is('Reject')")
    retire = ".awm-drawer .awm-retire"
    page.click(retire)
    check("the first Retire press arms it and calls nothing", not calls("/api/session/retire"), page.inner_text(retire))
    page.click("[data-card=stub-needs]")
    check("a redraw between the presses keeps Retire armed", page.inner_text(retire) == "Press again to retire", page.inner_text(retire))
    page.click(retire)
    page.wait_for_timeout(600)
    check("Reject and Retire post to the contract routes",
          calls("/api/request/req-1/reject") and [c["body"] for c in calls("/api/session/retire")] == [{"node": "mizar", "session_id": "stub-needs"}],
          str(calls("/api/session/retire")))
    page.screenshot(path=str(SHOTS / "drawer.png"))

    check("Sessions leaves out a seat's agent", not page.query_selector("[data-card=seat-session]"))
    page.click("[data-kind=seats]")
    check("Seats shows each seat, an idle one too",
          page.query_selector("[data-card=seat-session]") and page.query_selector("[data-card='seat:acct/222']")
          and page.locator(".awm-ended").is_hidden())
    where = page.eval_on_selector_all(".awm-sections section", "e => e.map(s => [s.dataset.section, [...s.querySelectorAll('[data-card]')].map(c => c.dataset.card)])")
    check("seat sections: an outsider's seat needs you, the agent's is active, the idle one is on standby",
          where == [["needs_you", ["seat:acct/333"]], ["error", []], ["active", ["seat-session"]], ["standby", ["seat:acct/222"]]], str(where))
    page.screenshot(path=str(SHOTS / "seats.png"))
    page.click("[data-card='seat:acct/222']")
    page.wait_for_selector(".awm-drawer [data-seat='acct/222']")
    page.click(".awm-drawer [data-seat] input[type=checkbox]")
    page.wait_for_function("[...document.querySelectorAll('.awm-toast')].some(t => t.textContent.includes('requested'))", timeout=15000)
    check("an idle seat's Remote Control switch posts to the seat route",
          calls("/api/seat/remote_control")[-1]["body"] == {"seat": "acct/222", "on": True}, str(calls("/api/seat/")))
    page.click("[data-card=seat-session]")
    page.wait_for_selector(".awm-drawer [data-seat='acct/111']")
    picked = page.eval_on_selector_all(".awm-drawer [data-seat] select", "e => e.map(x => x.value)")
    check("a seat's card carries its model and effort", picked == ["opus", "high"], str(picked))
    page.select_option(".awm-drawer select[aria-label=model]", "sonnet")
    page.click(".awm-drawer button:text-is('Refresh')")
    page.click(".awm-drawer [data-seat] input[type=checkbox]")
    page.wait_for_timeout(800)
    check("Refresh and the Remote Control switch post to the seat routes",
          calls("/api/seat/refresh")[-1]["body"] == {"seat": "acct/111", "model": "sonnet", "effort": "high"}
          and calls("/api/seat/remote_control")[-1]["body"] == {"seat": "acct/111", "on": False}, str(calls("/api/seat/")))
    page.keyboard.press("Escape")
    page.click("[data-kind=sessions]")

    page.click(".awm-ended > summary")
    page.wait_for_function("document.querySelectorAll('.awm-ended .awm-erow').length >= 30")
    page.evaluate("document.querySelector('.awm-board .awm-scroll').scrollTop = 1e9")
    page.wait_for_timeout(800)
    page.evaluate("document.querySelector('.awm-board .awm-scroll').scrollTop = 1e9")
    page.wait_for_function("document.querySelectorAll('.awm-ended .awm-erow').length >= 60", timeout=15000)
    check("Ended pages in as it scrolls", True)

    page.click(".awm-twofa")
    page.click(".awm-pop .opt:text-is('2')")
    page.wait_for_selector(".awm-shade iframe")
    check("2FA opens the twofa modal", "/modal/twofa?count=2" in page.get_attribute(".awm-shade iframe", "src"))
    page.frame_locator(".awm-shade iframe").locator("#go").click()
    page.wait_for_function("!document.querySelector('.awm-shade')")
    page.screenshot(path=str(SHOTS / "control-panel.png"))


def fleet(page) -> None:
    open_note(page, "iF0A3SWEGqUx/awmSwarmFleet", ".awm-wgrid")
    page.wait_for_function("document.querySelectorAll('.awm-fleet .awm-graph').length >= 4", timeout=30000)
    names = page.eval_on_selector_all(".awm-rm-hd .nm", "e => e.map(x => x.textContent)")
    check("one node card per node", names == ["alcor", "altair", "deneb", "lyra", "mizar"], str(names))
    probs = page.inner_text(".awm-problems")
    check("problems: silent node, failed service, full disk, down singleton",
          all(p in probs for p in ("not reporting", "scopeview is enabled but not running", "/data is 92% full", "trilium is down")), probs)
    grp = page.eval_on_selector_all(".awm-wc.grp", "e => [...new Set(e.map(x => x.textContent))]")
    check("blocks group as CPU, Network, Disks, Accelerators", grp == ["CPU", "Network", "Disks", "Accelerators"], str(grp))
    check("SSH shows altair's connection to fir", page.query_selector(".awm-ssh th.p:text-is('fir')") is not None)
    groups = page.eval_on_selector_all(".awm-pg", "gs => gs.map(g => [g.querySelector('.awm-pg-hd').lastChild.textContent, g.querySelectorAll('.awm-pr').length])")
    check("providers group under their host node", groups == [["altair", 2], ["mizar", 1]], str(groups))
    keys = page.eval_on_selector_all(".awm-edges td span", "s => s.map(x => x.textContent)")
    check("the edge table marks each edge's key", sorted(keys) == ["S", "S", "U", "U", "U"], str(keys))
    page.screenshot(path=str(SHOTS / "fleet.png"), full_page=True)

    check("the first draw asks every node in one call", calls("/api/metrics")[0]["path"] == "/api/metrics", str(calls("/api/metrics")[:1]))
    set_hidden(page, True)
    page.wait_for_timeout(3000)
    before = len(calls("/api/metrics"))
    page.wait_for_timeout(5000)
    check("no metrics request while the note is hidden", len(calls("/api/metrics")) == before, f"{before} -> {len(calls('/api/metrics'))}")
    set_hidden(page, False)
    page.wait_for_timeout(1500)
    again = [c for c in calls("/api/metrics")[before:] if "node=altair" in c["path"] or "node=mizar" in c["path"]]
    check("coming back asks for the backlog after the last sample", again and all("after=" in c["path"] for c in again), str(again[:2]))

    page.click(".awm-plugins > summary")
    page.click(".awm-plugins tr[data-plugin=scopeview] td:nth-of-type(5) button")
    page.wait_for_timeout(600)
    check("a plugin cell switches its service", calls("/api/service/toggle")[-1]["body"] == {"node": "mizar", "service": "scopeview", "on": False},
          str(calls("/api/service/toggle")))

    # An expired session while followAll keeps asking: one sign-in frame, and one tap clears it.
    stub("PUT", "_hold")
    page.context.clear_cookies(name="awm_device")
    page.reload()
    page.wait_for_selector(".awm-shade iframe", timeout=30000)
    page.wait_for_timeout(1500)
    frames: list[str] = []
    page.on("framenavigated", lambda f: frames.append(f.url))
    for _ in range(2):
        set_hidden(page, True)
        set_hidden(page, False)
        page.wait_for_timeout(800)
    shades = page.eval_on_selector_all(".awm-shade", "e => e.length")
    check("an expired session opens one sign-in frame, however often followAll asks",
          shades == 1 and not any("/signin" in u for u in frames), f"{shades} shades, {frames}")
    page.frame_locator(".awm-shade iframe").locator("#go").click()
    page.wait_for_selector(".awm-shade", state="detached", timeout=5000)
    check("one tap clears every sign-in", not page.query_selector(".awm-shade"))
    stub("DELETE", "_hold")

    page.click("[data-sessions=altair]")
    page.locator(".awm-board .awm-card").locator("visible=true").first.wait_for(timeout=20000)
    check("a node's session count opens the Control panel by that node", heads(page) == ["altair"], str(heads(page)))


def tree(page) -> None:
    """The unpinned tree stays open while it is in use. Real mouse, drag and touch input only: a script's events skip the pointer cancel."""
    page.goto(f"{VAULT}/#root/iF0A3SWEGqUx/{SEED['book']}/{SEED['source']}")
    page.reload()
    settle(page)
    mouse, key = page.mouse, page.keyboard

    def shown() -> bool:
        page.wait_for_timeout(350)
        return page.evaluate("document.getElementById('left-pane').getBoundingClientRect().x >= 0")

    def out() -> None:
        mouse.move(900, 500)
        mouse.move(910, 510)

    def enter() -> None:
        mouse.move(3, 500)
        page.wait_for_timeout(350)

    def row(title: str) -> tuple[float, float]:
        box = page.locator("#left-pane .fancytree-title", has_text=title).first.bounding_box()
        return box["x"] + 20, box["y"] + box["height"] / 2

    page.wait_for_selector("body.awm-shell", state="attached")
    out()
    key.press("Control+.")
    check("Ctrl+. shows the tree", shown())
    out()
    check("the tree hides at the next mouse move outside it", not shown())

    key.press("Control+s")
    check("Ctrl+S shows the tree with the cursor in its search box",
          shown() and page.evaluate("document.activeElement.matches('#left-pane .search-string')"))
    key.type("note")
    out()
    check("typing in the search box keeps the tree open", shown())
    key.press("Enter")
    page.wait_for_selector(".quick-search .dropdown-menu.show .dropdown-item")
    check("the search results are on screen", page.eval_on_selector(".quick-search .dropdown-menu.show", "e => e.getBoundingClientRect().x >= 0"))
    mouse.click(900, 200)  # a click in the padding below a note closes none of Trilium's menus
    out()
    check("the tree hides after a search is dismissed", not shown())

    enter()
    mouse.click(*row(SEED["title"]), button="right")
    page.wait_for_selector("#context-menu-container", state="visible")
    out()
    check("a context menu keeps the tree open", shown())
    mouse.click(900, 200)
    out()
    check("the tree hides after its menu is dismissed", not shown())

    enter()
    mouse.click(*row(SEED["title"]))
    out()
    check("the hidden tree gives up the keyboard", not shown() and not page.evaluate("document.activeElement.closest('#left-pane') !== null"))

    page.evaluate("""document.body.append(Object.assign(document.createElement('iframe'), { id: 'awm-frame', srcdoc: 'a PDF',
        style: 'position:fixed; left:280px; top:40px; width:900px; height:800px; z-index:900' }))""")
    page.wait_for_timeout(300)
    enter()
    mouse.move(600, 500)
    check("the tree hides when the mouse enters a frame, such as a PDF", not shown())
    page.evaluate("document.getElementById('awm-frame').remove()")

    mouse.move(700, 200)
    mouse.down()
    mouse.move(3, 200, steps=8)
    check("selecting text up to the left edge leaves the tree hidden", not shown())
    mouse.up()
    out()

    # Two fresh notes, so the drop moves nothing that another check reads.
    one, two = (f"drag {page.evaluate('Date.now()')} {n}" for n in "ab")
    ids = page.evaluate("""async ([parent, titles]) => {
        const made = [];
        for (const title of titles) made.push((await fetch(`api/notes/${parent}/children?target=into`, { method: 'POST',
            headers: { 'Content-Type': 'application/json', 'x-csrf-token': glob.csrfToken },
            body: JSON.stringify({ title, content: '', type: 'text' }) }).then((r) => r.json())).note.noteId);
        return made; }""", [SEED["book"], [one, two]])
    page.locator("#left-pane .fancytree-title", has_text=two).wait_for(state="attached")
    enter()
    page.locator("#left-pane .fancytree-title", has_text=two).scroll_into_view_if_needed()
    x, y = row(two)
    mouse.move(x, y)
    mouse.down()
    mouse.move(x + 8, y + 2, steps=4)
    check("a drag keeps the tree open", shown())
    mouse.move(900, 500, steps=8)
    check("a drag out of the tree hides it", not shown())
    mouse.move(3, 500, steps=8)
    check("a drag to the left edge brings it back", shown())
    mouse.move(*row(one), steps=8)
    page.wait_for_timeout(300)
    mouse.up()
    page.wait_for_timeout(1000)
    parents = page.evaluate("id => glob.froca.getNoteFromCache(id).getParentNoteIds()", ids[1])
    check("a dragged note lands on its target", parents == [ids[0]], str(parents))
    out()

    touch = page.context.new_cdp_session(page)
    for name, x, want in (("on the left edge opens the tree", 4, True), ("elsewhere closes it", 900, False)):
        touch.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": 500}]})
        touch.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
        check(f"a tap {name}", shown() == want)

    page.evaluate("glob.appContext.triggerCommand('hideLeftPane')")
    page.wait_for_timeout(800)
    page.reload()
    settle(page)
    page.wait_for_selector("body.awm-shell", state="attached")
    page.wait_for_timeout(800)
    enter()
    check("a left pane that was turned off comes back", page.locator("#left-pane .fancytree-node").first.is_visible() and shown())
    page.click(".awm-launch")
    check("the launcher offers no left-pane button", not page.locator(".left-pane-toggle-button").first.is_visible())
    out()
    page.wait_for_timeout(400)
    page.click(".awm-launch")


def shell(page) -> None:
    check("the launcher folds behind one button", page.eval_on_selector("#launcher-pane", "e => getComputedStyle(e).display") == "none")
    page.click(".awm-launch")
    check("the button shows the launcher", page.eval_on_selector("#launcher-pane", "e => getComputedStyle(e).display") != "none")
    check("the folded tree leaves the launcher clear", page.evaluate("document.elementFromPoint(25, 300).closest('#launcher-pane') !== null"))
    page.mouse.move(700, 400)
    page.wait_for_timeout(400)
    page.click(".awm-launch")
    page.mouse.move(400, 400)
    page.mouse.move(3, 400)
    page.wait_for_timeout(400)
    check("the tree slides in from the left edge", page.evaluate("document.body.classList.contains('awm-tree-open')"))
    page.screenshot(path=str(SHOTS / "tree-open.png"))
    page.mouse.move(900, 400)
    page.wait_for_timeout(300)
    check("the tree hides when the mouse leaves", not page.evaluate("document.body.classList.contains('awm-tree-open')"))
    page.mouse.move(3, 400)
    page.hover("#left-pane .tree-actions")
    page.click(".awm-pin")
    quick = page.eval_on_selector("#left-pane .quick-search", "e => e.getBoundingClientRect().left")
    launch = page.eval_on_selector(".awm-launch", "e => e.getBoundingClientRect().right")
    check("pinning keeps the tree beside the launcher button", page.evaluate("document.body.classList.contains('awm-tree-pinned')")
          and page.evaluate("!document.elementFromPoint(20, 60).closest('.awm-launch')"), f"quick-search {quick}, launch {launch}")
    page.hover("#left-pane .tree-actions")
    page.click(".awm-pin")

    book = SEED["book"]
    page.goto(f"{VAULT}/#root/iF0A3SWEGqUx/{book}")
    settle(page)
    page.evaluate("glob.appContext.tabManager.openContextWithNote('awmSwarmFleet', {activate: true})")
    page.wait_for_timeout(1500)
    page.evaluate(f"glob.appContext.tabManager.getActiveContext().setNote('{book}')")
    page.wait_for_timeout(800)
    state = page.evaluate("""() => { const t = glob.appContext.tabManager; return [t.getMainNoteContexts().length,
        t.getActiveContext().note.noteId, t.getMainNoteContexts().map(c => c.note && c.note.noteId)]; }""")
    check("opening a note open in another tab focuses that tab", state[0] == 2 and state[1] == book, str(state))


SEED = json.loads((SHOTS / "seed.json").read_text())


def bot(page) -> None:
    page.goto(f"{VAULT}/#root/iF0A3SWEGqUx/{SEED['book']}/{SEED['source']}")
    page.wait_for_timeout(1500)
    page.evaluate("document.body.classList.add('awm-tree-pinned')")
    row = page.locator(".fancytree-node", has_text=SEED["title"]).first
    row.hover()
    page.wait_for_selector(".awm-bot-button", state="attached", timeout=15000)
    row.locator(".awm-bot-button").click(force=True)
    page.wait_for_selector(".awm-menu .item")
    page.click(".awm-menu .item >> text=altair")
    page.wait_for_timeout(600)
    sent = [c for c in calls("/api/agent") if c["body"].get("note_id")]
    check("the bot button posts {node, note_id}", sent and sent[-1]["body"]["note_id"] == SEED["source"], str(sent[-1:]))


def main() -> int:
    lib = os.path.join(sys.prefix, "lib")
    env = {**os.environ, "LD_LIBRARY_PATH": ":".join(filter(None, [lib, os.environ.get("LD_LIBRARY_PATH")]))}
    stub("DELETE", "_calls")
    stub("DELETE", "_hold")
    with sync_playwright() as p:
        browser = p.chromium.launch(args=["--no-sandbox"], env=env)
        ctx = browser.new_context(viewport={"width": 1500, "height": 900})
        page = ctx.new_page()
        errors: list[str] = []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
        for part in (board, fleet, shell, tree, bot):
            try:
                part(page)
            except Exception as e:  # one broken part still lets the others report
                page.screenshot(path=str(SHOTS / f"{part.__name__}-error.png"))
                check(f"{part.__name__} ran to the end", False, str(e).splitlines()[0])
        check("no page errors", not [e for e in errors if "awm" in e.lower() or "swarm" in e.lower()], str(errors[:5]))
        browser.close()
    bad = [r for r in results if not r[1]]
    print(f"\n{len(results) - len(bad)} passed, {len(bad)} failed")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
