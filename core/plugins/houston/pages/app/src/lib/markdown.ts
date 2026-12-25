/**
 * A compact markdown renderer that builds DOM nodes. Text only ever reaches the page through
 * text nodes, so a message cannot inject markup. Covers what agents write: headings, lists,
 * quotes, tables, fenced code with a copy button, rules, TeX maths, and inline code, emphasis and links.
 */

const SAFE_HREF = /^(https?:|mailto:)/i;
const INLINE = new RegExp(
  [
    '(`+)([\\s\\S]*?[^`])\\1(?!`)', // 1,2 code
    '\\[([^\\]]+)\\]\\((x:[^)\\n]+|[^)\\s]+)(?:\\s+"[^"]*")?\\)', // 3,4 link
    '\\*\\*([\\s\\S]+?)\\*\\*', // 5 bold
    '__([\\s\\S]+?)__', // 6 bold
    '~~([\\s\\S]+?)~~', // 7 strike
    '\\*([^*\\s](?:[^*]*?[^*\\s])?)\\*', // 8 italic
    '(?<![\\w])_([^_\\s](?:[^_]*?[^_\\s])?)_(?![\\w])', // 9 italic
    '(https?://[^\\s<>]+)', // 10 bare url
    '\\$\\$([\\s\\S]+?)\\$\\$', // 11 display maths
    '\\\\\\[([\\s\\S]+?)\\\\\\]', // 12 display maths
    '\\\\\\(([\\s\\S]+?)\\\\\\)', // 13 maths
    '(?<![\\w$\\\\])\\$(?=[^\\s$])([^$\\n`]*[^\\s$\\\\`])\\$(?![\\w$])', // 14 maths, and no price or shell variable
  ].join('|'),
  'g',
);

function el<K extends keyof HTMLElementTagNameMap>(tag: K, parent?: Node, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (text !== undefined) e.textContent = text;
  parent?.appendChild(e);
  return e;
}

function link(parent: Node, href: string, label: string | null): void {
  if (href.startsWith('x:')) {
    // The page opens it, and says its current name under the pointer.
    // A button would not wrap within its sentence.
    const b = el('span', parent);
    b.className = 'xl';
    b.role = 'link';
    b.tabIndex = 0;
    b.dataset.x = href.slice(2).trim();
    b.onkeydown = (e) => { if (e.key === 'Enter') b.click(); };
    inline(label ?? href, b);
    return;
  }
  if (!SAFE_HREF.test(href)) {
    parent.appendChild(document.createTextNode(label ?? href));
    return;
  }
  const a = el('a', parent);
  a.href = href;
  a.target = '_blank';
  a.rel = 'noopener noreferrer';
  if (label === null) a.textContent = href;
  else inline(label, a);
}

let katex: typeof import('katex').default | undefined;

/** Shows the TeX as written until KaTeX is loaded, and for good when it does not load. */
function maths(parent: Node, tex: string, displayMode: boolean, written: string): void {
  const box = el(displayMode ? 'div' : 'span', parent, written);
  if (displayMode) box.className = 'scroll';
  const draw = () => katex!.render(tex, box, { displayMode, throwOnError: false });
  if (katex) return draw();
  void Promise.all([import('katex'), import('katex/dist/katex.min.css')]).then(([m]) => { katex = m.default; draw(); }, () => {});
}

function inline(text: string, parent: Node): void {
  let last = 0;
  for (const m of text.matchAll(INLINE)) {
    const at = m.index ?? 0;
    if (at > last) parent.appendChild(document.createTextNode(text.slice(last, at)));
    last = at + m[0].length;
    if (m[2] !== undefined) el('code', parent, m[2].trim());
    else if (m[3] !== undefined) link(parent, m[4], m[3]);
    else if (m[5] !== undefined || m[6] !== undefined) inline(m[5] ?? m[6], el('strong', parent));
    else if (m[7] !== undefined) inline(m[7], el('del', parent));
    else if (m[8] !== undefined || m[9] !== undefined) inline(m[8] ?? m[9], el('em', parent));
    else if (m[11] !== undefined || m[12] !== undefined) maths(parent, m[11] ?? m[12], true, m[0]);
    else if (m[13] !== undefined || m[14] !== undefined) maths(parent, m[13] ?? m[14], false, m[0]);
    else {
      const trail = /[.,;:!?)\]]+$/.exec(m[10])?.[0] ?? '';
      link(parent, m[10].slice(0, m[10].length - trail.length), null);
      if (trail) parent.appendChild(document.createTextNode(trail));
    }
  }
  if (last < text.length) parent.appendChild(document.createTextNode(text.slice(last)));
}

const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([\w+-]*)/;
const HEADING = /^ {0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const DISPLAY = /^\s*(\$\$|\\\[)/;
const RULE = /^ {0,3}([-*_])(?:\s*\1){2,}\s*$/;
const ITEM = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;
const TABLE_SEP = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

/** `{#id .kind}` at the end of a block names it as a part of the document. parts.rs reads the same marks, and gives the same ids. */
const MARK = /\s*\{#([\p{L}\p{N}_][\p{L}\p{N}\p{M}_.:-]*)(?:\s+\.([\w-]+))?\}\s*$/u;
const LINKED = /\[([^\]]+)\]\((?:x:[^)\n]+|[^)\s]+)\)/g;
export const slug = (words: string): string => words.replace(LINKED, '$1').replace(/\s+/g, ' ').toLowerCase().replace(/[^\p{L}\p{N}\p{M}_ -]/gu, '').trim().replaceAll(' ', '-');
/** The ids given so far, while a document is drawn. A chat message has no parts. */
let taken: Set<string> | null = null;

/** Names `e` when its text ends with a mark, or when it is a heading. Returns the text without the mark. */
function named(e: HTMLElement, text: string, heading = false): string {
  const m = taken && MARK.exec(text);
  if (!taken || (!m && !heading)) return text;
  const body = m ? text.slice(0, m.index).replace(/\s+#+$/, '') : text, want = m?.[1] ?? slug(body);
  let id = want;
  for (let n = 1; taken.has(id); n++) id = `${want}-${n}`;
  taken.add(id);
  e.dataset.part = id;
  if (m?.[2]) e.dataset.kind = m[2];
  return body;
}

const cells = (line: string): string[] => line.trim().replace(/^\||\|$/g, '').split('|').map((c) => c.trim());
const indentOf = (line: string): number => line.length - line.trimStart().length;
const startsBlock = (line: string, next?: string): boolean =>
  FENCE.test(line) || DISPLAY.test(line) || HEADING.test(line) || RULE.test(line) || ITEM.test(line) || /^\s*>/.test(line) ||
  (line.includes('|') && next !== undefined && TABLE_SEP.test(next) && next.includes('-'));

function codeBlock(parent: Node, code: string): void {
  const box = el('div', parent);
  box.className = 'codeblock';
  const pre = el('pre', box);
  el('code', pre, code);
  const copy = el('button', box, 'Copy');
  copy.className = 'copy';
  copy.type = 'button';
  copy.addEventListener('click', () => {
    navigator.clipboard?.writeText(code).then(() => {
      copy.textContent = 'Copied';
      setTimeout(() => (copy.textContent = 'Copy'), 1500);
    }).catch(() => (copy.textContent = 'Not copied'));
  });
}

function table(parent: Node, lines: string[]): void {
  const wrap = el('div', parent);
  wrap.className = 'scroll';
  const t = el('table', wrap);
  const aligns = cells(lines[1]).map((c) => (c.startsWith(':') ? (c.endsWith(':') ? 'center' : 'left') : c.endsWith(':') ? 'right' : ''));
  const row = (parentEl: HTMLElement, line: string, tag: 'th' | 'td') => {
    const tr = el('tr', parentEl);
    const own = cells(line);
    own.push(named(tr, own.pop()!));
    own.forEach((c, i) => {
      const cell = el(tag, tr);
      if (aligns[i]) cell.style.textAlign = aligns[i];
      inline(c, cell);
    });
  };
  row(el('thead', t), lines[0], 'th');
  const body = el('tbody', t);
  for (const line of lines.slice(2)) row(body, line, 'td');
}

function list(parent: Node, lines: string[], from: number): number {
  const first = ITEM.exec(lines[from])!;
  const base = first[1].length;
  const ol = /\d/.test(first[2]);
  const root = el(ol ? 'ol' : 'ul', parent);
  if (ol && parseInt(first[2], 10) !== 1) (root as HTMLOListElement).start = parseInt(first[2], 10);
  let i = from;
  while (i < lines.length) {
    const m = ITEM.exec(lines[i]);
    if (!m || m[1].length !== base) break;
    const li = el('li', root);
    const body = [m[3]];
    i++;
    while (i < lines.length) {
      const line = lines[i];
      if (line.trim() === '') {
        const next = lines.slice(i + 1).find((l) => l.trim() !== '');
        if (next !== undefined && indentOf(next) > base) { body.push(''); i++; continue; }
        break;
      }
      if (indentOf(line) > base || (!startsBlock(line) && !ITEM.test(line))) { body.push(line); i++; continue; }
      break;
    }
    // The mark stands at the end of the item's own words, which may go on for more lines.
    const last = body.findIndex((_, n) => !body[n + 1]?.trim() || ITEM.test(body[n + 1]));
    body[last] = named(li, body[last]);
    const nested = body.slice(1);
    const pad = Math.min(...nested.filter((l) => l.trim()).map(indentOf), 99);
    const tight = nested.every((l) => l.trim() === '' || ITEM.test(l));
    inline(body[0], li);
    if (nested.some((l) => l.trim())) blocks(li, nested.map((l) => l.slice(Math.min(pad, indentOf(l)))), tight);
    while (i < lines.length && lines[i].trim() === '' && ITEM.test(lines.slice(i + 1).find((l) => l.trim()) ?? '')) i++;
  }
  return i;
}

function blocks(parent: Node, lines: string[], tight = false): void {
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (line.trim() === '') { i++; continue; }
    const fence = FENCE.exec(line);
    if (fence) {
      const code: string[] = [];
      i++;
      while (i < lines.length && !lines[i].trimStart().startsWith(fence[1])) code.push(lines[i++]);
      i++;
      codeBlock(parent, code.join('\n'));
      continue;
    }
    const display = DISPLAY.exec(line);
    if (display) {
      const close = display[1] === '$$' ? '$$' : '\\]';
      const rest = lines.slice(i).join('\n').trimStart().slice(2);
      const end = rest.indexOf(close);
      if (end > 0) {
        const tex = rest.slice(0, end);
        maths(parent, tex, true, display[1] + tex + close);
        lines = rest.slice(end + 2).split('\n');
        i = 0;
        continue;
      }
    }
    const h = HEADING.exec(line);
    if (h) { const e = el(`h${h[1].length}` as 'h1', parent); inline(named(e, h[2], true), e); i++; continue; }
    if (RULE.test(line)) { el('hr', parent); i++; continue; }
    if (line.includes('|') && i + 1 < lines.length && TABLE_SEP.test(lines[i + 1]) && lines[i + 1].includes('-')) {
      const rows = [line, lines[i + 1]];
      i += 2;
      while (i < lines.length && lines[i].includes('|') && lines[i].trim()) rows.push(lines[i++]);
      table(parent, rows);
      continue;
    }
    if (/^\s*>/.test(line)) {
      const quote: string[] = [];
      while (i < lines.length && /^\s*>/.test(lines[i])) quote.push(lines[i++].replace(/^\s*> ?/, ''));
      blocks(el('blockquote', parent), quote);
      continue;
    }
    if (ITEM.test(line)) { i = list(parent, lines, i); continue; }
    const para = [line];
    i++;
    while (i < lines.length && lines[i].trim() !== '' && !startsBlock(lines[i], lines[i + 1])) para.push(lines[i++]);
    const target = tight ? parent : el('p', parent);
    if (tight && parent.childNodes.length) parent.appendChild(document.createTextNode(' '));
    inline(tight ? para.join('\n') : named(target as HTMLElement, para.join('\n')), target);
  }
}

/** Draws markdown. `parts` is for a document, whose headings and marked blocks can be linked to. */
export function renderMarkdown(source: string, into: HTMLElement, parts = false): void {
  into.replaceChildren();
  taken = parts ? new Set() : null;
  blocks(into, source.replace(/\r\n?/g, '\n').split('\n'));
}

/** Svelte action: keep the node's content in step with the markdown text. `ondrawn` makes it a document, and hears each time it is drawn. */
export function markdown(node: HTMLElement, { text, ondrawn }: { text: string; ondrawn?: () => void }) {
  let shown: string;
  const update = (next: { text: string }) => {
    if (next.text === shown) return;
    shown = next.text;
    renderMarkdown(shown, node, !!ondrawn);
    ondrawn?.();
  };
  update({ text });
  return { update };
}
