/** Styles for the tree module. Every rule starts at `.hx-tree`, so nothing leaks into the page. */
export const CSS = `
.hx-tree{--bg:#0e0e10;--s1:#17171a;--s2:#1f1f24;--bd:#2a2a30;--bd2:#38383f;--tx:#e8e8ec;--tx2:#a0a0b0;--ac:#3b82f6;--warn:#ff5d4d;
  display:flex;flex-direction:column;height:100%;min-height:0;background:var(--bg);color:var(--tx);
  font:14px/1.35 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;position:relative;overflow:hidden;-webkit-tap-highlight-color:transparent}
.hx-tree *{box-sizing:border-box}
.hx-tree button{font:inherit;color:inherit;background:var(--s2);border:1px solid var(--bd2);border-radius:8px;cursor:pointer}
.hx-tree .hx-top{flex:none;display:flex;align-items:center;gap:8px;padding:6px 8px 6px 12px;border-bottom:1px solid var(--bd)}
.hx-tree .hx-legend{flex:1;min-width:0;display:flex;gap:12px;overflow-x:auto;white-space:nowrap;scrollbar-width:none;font-size:12px;color:var(--tx2);mask-image:linear-gradient(90deg,#000 calc(100% - 24px),transparent);-webkit-mask-image:linear-gradient(90deg,#000 calc(100% - 24px),transparent)}
.hx-tree .hx-legend::-webkit-scrollbar{display:none}
.hx-tree .hx-legend span{display:inline-flex;align-items:center;gap:5px;flex:none}
.hx-tree .hx-legend i{width:9px;height:9px;border-radius:50%;display:inline-block}
.hx-tree .hx-legend .hx-w{color:var(--warn);font-weight:600}
.hx-tree .hx-legend .hx-w i{background:var(--warn)}
.hx-tree .hx-loose{flex:none;min-height:36px;padding:0 12px;font-size:13px;border-radius:18px}
.hx-tree .hx-loose.hx-w{border-color:var(--warn)}
.hx-tree .hx-plot{flex:1;min-height:0;position:relative;touch-action:none;overflow:hidden}
.hx-tree .hx-canvas{position:absolute;inset:0;width:100%;height:100%;display:block;touch-action:none;user-select:none}
.hx-tree .hx-pulses{position:absolute;inset:0;pointer-events:none}
.hx-tree .hx-pulse{position:absolute;left:-14px;top:-14px;width:28px;height:28px;border-radius:50%;border:3px solid var(--warn);animation:hx-pulse 1.2s ease-in-out infinite alternate}
@keyframes hx-pulse{from{opacity:.95}to{opacity:.2}}
.hx-tree .hx-tray{position:absolute;right:8px;top:6px;width:min(360px,calc(100% - 16px));max-height:70%;overflow:auto;background:var(--s1);border:1px solid var(--bd2);border-radius:10px;display:none;z-index:5;box-shadow:0 6px 24px #000a}
.hx-tree .hx-tray.open{display:block}
.hx-tree .hx-tray h3{margin:0;padding:10px 12px;font-size:13px;font-weight:600;position:sticky;top:0;background:var(--s1);border-bottom:1px solid var(--bd)}
.hx-tree .hx-tray button{display:flex;align-items:center;gap:10px;width:100%;min-height:44px;padding:6px 12px;border:0;border-bottom:1px solid var(--bd);border-radius:0;background:none;text-align:left;font-size:13px}
.hx-tree .hx-tray i{width:10px;height:10px;border-radius:50%;flex:none}
.hx-tree .hx-tray span{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.hx-tree .hx-tray em{font-style:normal;font-size:12px;color:var(--tx2);flex:none}
.hx-tree .hx-tray .hx-w em{color:var(--warn);font-weight:600}
.hx-tree .hx-ctl{flex:none;display:flex;align-items:center;gap:12px;padding:4px 12px;border-top:1px solid var(--bd);font-size:12px;color:var(--tx2)}
.hx-tree .hx-ctl label{flex:1;min-width:0;display:flex;align-items:center;gap:10px}
.hx-tree .hx-ctl input{flex:1;min-width:0;height:36px;accent-color:var(--ac)}
.hx-tree .hx-now{min-height:36px;padding:0 16px;font-size:13px}
.hx-tree .hx-sheet{flex:none;background:var(--s1);border-top:1px solid var(--bd2);padding:8px 12px 10px;min-height:84px;max-height:30%;overflow-y:auto}
.hx-tree .hx-head{display:flex;align-items:flex-start;gap:10px}
.hx-tree .hx-t{flex:1;min-width:0;font-size:15px;font-weight:600;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}
.hx-tree .hx-t.hx-w,.hx-tree .hx-m .hx-w{color:#ffb4a8}
.hx-tree .hx-go{flex:none;min-height:40px;padding:0 16px;background:var(--ac);border-color:var(--ac);color:#fff;font-weight:600}
.hx-tree .hx-m{font-size:12px;color:var(--tx2);margin:2px 0 6px}
.hx-tree .hx-m b{color:var(--tx);font-weight:500}
.hx-tree .hx-k{display:flex;gap:6px;align-items:center;overflow-x:auto;scrollbar-width:none;padding-bottom:2px}
.hx-tree .hx-k::-webkit-scrollbar{display:none}
.hx-tree .hx-k button{flex:none;max-width:260px;min-height:36px;padding:4px 10px;font-size:12px;background:var(--bg);border-color:var(--bd);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.hx-tree .hx-k u{text-decoration:none;color:var(--tx2)}
.hx-tree .hx-none,.hx-tree .hx-sep{flex:none;font-size:12px;color:var(--tx2)}
@media (prefers-reduced-motion:reduce){.hx-tree .hx-pulse{animation:none}}
`;
