/** Styles for the tree module. Every rule starts at `.hx-tree`, so nothing leaks into the page. */
export const CSS = `
.hx-tree{display:flex;flex-direction:column;height:100%;min-height:0;overflow:hidden;-webkit-tap-highlight-color:transparent}
.hx-tree *{box-sizing:border-box}
.hx-tree .hx-plot{flex:1;min-height:0;position:relative;overflow:hidden}
.hx-tree canvas{position:absolute;inset:0;width:100%;height:100%;display:block;touch-action:none;user-select:none}
.hx-tree .hx-sheet{flex:none;height:112px;overflow-y:auto;border-top:1px solid var(--bd);background:var(--s1);padding:8px 12px;font-size:13px;line-height:1.35}
.hx-tree .hx-states{display:flex;flex-wrap:wrap;gap:2px 14px;margin-bottom:4px;color:var(--tx2)}
.hx-tree .hx-states span{display:inline-flex;align-items:center;gap:6px}
.hx-tree .hx-states i{width:9px;height:9px;border-radius:50%;border:1.5px solid var(--tx3)}
.hx-tree .hx-head{display:flex;align-items:center;gap:10px}
.hx-tree .hx-t{flex:1;min-width:0;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.hx-tree .hx-go{flex:none;min-height:32px;padding:0 14px;background:var(--ac);border-color:var(--ac);color:var(--acx);font-weight:600}
.hx-tree .hx-m{font-size:12px;color:var(--tx2);margin:2px 0 6px;white-space:nowrap;overflow-x:auto;scrollbar-width:none}
.hx-tree .hx-states+.hx-m{white-space:normal}
.hx-tree .hx-m b{font-weight:500}
.hx-tree .hx-k{display:flex;gap:6px;align-items:center;overflow-x:auto;scrollbar-width:none;font-size:12px;color:var(--tx2)}
.hx-tree .hx-k button{flex:none;max-width:260px;min-height:34px;padding:2px 10px;font-size:12px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.hx-tree .hx-k u{text-decoration:none;color:var(--tx2)}
.hx-tree .hx-ctl{flex:none;display:flex;flex-wrap:wrap;align-items:center;gap:8px;padding:6px 10px;border-top:1px solid var(--bd)}
.hx-tree .hx-ctl button{min-height:40px;padding:0 10px;font-size:13px}
.hx-tree .hx-ctl button[aria-pressed=true]{background:var(--ac);border-color:var(--ac);color:var(--acx)}
.hx-tree .hx-ctl label{flex:1 1 110px;min-width:0;display:flex;align-items:center;gap:6px;font-size:12px;color:var(--tx2)}
.hx-tree .hx-ctl input{flex:1;min-width:40px;height:36px;padding:0;accent-color:var(--ac)}
@media (max-width:1099px){.hx-tree .hx-sheet{height:auto;max-height:112px}.hx-tree .hx-tip{display:none}.hx-tree .hx-states{margin:0}}
`;
