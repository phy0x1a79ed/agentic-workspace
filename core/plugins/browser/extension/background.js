// A relay between the awm browser service on this machine and Chrome's tabs, tab groups and
// debugger. It decides nothing: the service confines each agent to its own group.
//
// All code lives in awm(), whose source text is the code hash the hello carries. The service
// hashes the same text from the file it ships, so a worker still running older code than its
// folder holds reports the older hash.
function awm() {
  const SERVICE = "ws://127.0.0.1:17321";
  let ws = null, pinger = null;
  const downloads = new Map();
  // The debugger sessions of the frames other processes run, by tab. Chrome opens them on a tab
  // whose Target.setAutoAttach is on.
  const frames = new Map();
  const hashed = crypto.subtle.digest("SHA-256", new TextEncoder().encode(awm.toString()))
    .then((d) => Array.from(new Uint8Array(d), (b) => b.toString(16).padStart(2, "0")).join(""));

  function post(msg) {
    if (ws && ws.readyState === 1) ws.send(JSON.stringify(msg));
  }

  async function detachAll() {
    for (const t of await chrome.debugger.getTargets()) {
      if (t.attached && t.tabId !== undefined) await chrome.debugger.detach({tabId: t.tabId}).catch(() => {});
    }
  }

  function connect() {
    if (ws && ws.readyState <= 1) return;
    ws = new WebSocket(SERVICE);
    ws.onopen = async () => {
      post({hello: true, hash: await hashed});
      pinger = setInterval(() => post({ping: Date.now()}), 20000);
    };
    ws.onclose = () => {
      clearInterval(pinger);
      detachAll();
      setTimeout(connect, 2000);
    };
    ws.onmessage = async (e) => {
      const {id, op, args = {}} = JSON.parse(e.data);
      try { post({id, result: await run(op, args)}); }
      catch (err) { post({id, error: String((err && err.message) || err)}); }
    };
  }

  const row = (t) => ({id: t.id, url: t.url, title: t.title, groupId: t.groupId, windowId: t.windowId, active: t.active});

  // Load about:blank in a tab and wait for it, since no extension may attach to the New Tab page.
  function blank(tabId) {
    return new Promise((resolve) => {
      const done = (id, change) => {
        if (id === tabId && change.status === "complete") { chrome.tabs.onUpdated.removeListener(done); resolve(true); }
      };
      chrome.tabs.onUpdated.addListener(done);
      chrome.tabs.update(tabId, {url: "about:blank"});
    });
  }

  // Fetch a file as this Chrome does, with its cookies and no page's origin rules, and keep it
  // for the service to read in pieces.
  async function fetchFile(url) {
    const r = await fetch(url, {credentials: "include"});
    if (!r.ok) throw new Error("the server answered HTTP " + r.status);
    const blob = await r.blob(), id = crypto.randomUUID();
    downloads.set(id, blob);
    return {id, url: r.url, size: blob.size, type: blob.type, disposition: r.headers.get("content-disposition") || ""};
  }

  // One piece of a kept file, base64. The last piece drops the file.
  async function readFile(id, offset, length) {
    const blob = downloads.get(id);
    if (!blob) throw new Error("this download is gone: call download again");
    const bytes = new Uint8Array(await blob.slice(offset, offset + length).arrayBuffer());
    let bin = "";
    for (let i = 0; i < bytes.length; i += 32768) bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 32768));
    if (offset + bytes.length >= blob.size) downloads.delete(id);
    return btoa(bin);
  }

  async function run(op, a) {
    switch (op) {
      case "reload": setTimeout(() => chrome.runtime.reload(), 100); return true;
      case "reset": await detachAll(); return true;
      case "groups": return (await chrome.tabGroups.query({})).map((g) => ({id: g.id, title: g.title}));
      case "tabs": return (await chrome.tabs.query(a.groupId === undefined ? {} : {groupId: a.groupId})).map(row);
      case "create": {
        const t = await chrome.tabs.create({url: a.url, active: false, ...(a.windowId === undefined ? {} : {windowId: a.windowId})});
        if (a.groupId !== undefined) await chrome.tabs.group({tabIds: [t.id], groupId: a.groupId});
        return row(await chrome.tabs.get(t.id));
      }
      case "window": {
        const w = await chrome.windows.create({url: a.url, focused: false});
        return row(w.tabs[0]);
      }
      case "group": {
        // Without a window, Chrome makes the group in the current one and moves the tabs there.
        const {windowId} = await chrome.tabs.get(a.tabIds[0]);
        const g = await chrome.tabs.group({tabIds: a.tabIds, createProperties: {windowId}});
        await chrome.tabGroups.update(g, {title: a.title, color: a.color});
        return g;
      }
      case "join": await chrome.tabs.group({tabIds: a.tabIds, groupId: a.groupId}); return true;
      case "ungroup": await chrome.tabs.ungroup(a.tabIds); return true;
      case "raise": {
        const t = await chrome.tabs.update(a.tabId, {active: true});
        await chrome.windows.update(t.windowId, {focused: true, state: "maximized"});
        return true;
      }
      case "blank": return await blank(a.tabId);
      case "fetch": return await fetchFile(a.url);
      case "read": return await readFile(a.id, a.offset, a.length);
      case "activate": await chrome.tabs.update(a.tabId, {active: true}); return true;
      case "close": await chrome.tabs.remove(a.tabIds || a.tabId); return true;
      case "attach": await chrome.debugger.attach({tabId: a.tabId}, "1.3"); return true;
      case "detach": frames.delete(a.tabId); await chrome.debugger.detach({tabId: a.tabId}).catch(() => {}); return true;
      case "frames": return [...(frames.get(a.tabId) || [])];
      case "send": return await chrome.debugger.sendCommand({tabId: a.tabId, ...(a.sessionId && {sessionId: a.sessionId})}, a.method, a.params || {});
      default: throw new Error("unknown op " + op);
    }
  }

  chrome.debugger.onEvent.addListener((src, method, params) => {
    if (method === "Target.attachedToTarget" && params.targetInfo.type === "iframe") {
      if (!frames.has(src.tabId)) frames.set(src.tabId, new Set());
      frames.get(src.tabId).add(params.sessionId);
      chrome.debugger.sendCommand({tabId: src.tabId, sessionId: params.sessionId}, "Target.setAutoAttach", {autoAttach: true, waitForDebuggerOnStart: false, flatten: true}).catch(() => {});
    } else if (method === "Target.detachedFromTarget") frames.get(src.tabId)?.delete(params.sessionId);
  });
  chrome.debugger.onDetach.addListener((src, reason) => { frames.delete(src.tabId); post({detached: src.tabId, reason}); });
  chrome.alarms.create("wake", {periodInMinutes: 0.5});
  chrome.alarms.onAlarm.addListener(connect);
  chrome.runtime.onStartup.addListener(connect);
  chrome.runtime.onInstalled.addListener(connect);
  connect();
}
awm();
