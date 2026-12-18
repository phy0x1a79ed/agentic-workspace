/** The page furniture around the ring: legend, tray, fold slider, now button and the sheet. */
import { esc } from './look.ts';

export interface Chip { id: string; label: string; word?: string }
export interface SheetSession {
  title: string; project: string; color: string; scope: string; machine: string;
  state: string; waiting: boolean; started: string; last: string;
  links: Chip[]; near: Chip[];
}
export interface SheetGroup { count: number; name: string; parts: { project: string; color: string; n: number }[]; members: Chip[] }
export interface TrayRow { id: string; title: string; color: string; state: string; waiting: boolean }
export interface LegendData { waiting: number; projects: { name: string; color: string; n: number }[] }

export interface PanelHandlers {
  fold(v: number): void;
  now(): void;
  go(id: string): void;
  open(): void;
}

export class Panel {
  readonly plot: HTMLElement;
  private legend: HTMLElement;
  private trayButton: HTMLButtonElement;
  private tray: HTMLElement;
  private sheet: HTMLElement;

  constructor(root: HTMLElement, foldValue: number, private on: PanelHandlers) {
    root.innerHTML = `
      <div class="hx-top"><div class="hx-legend"></div><button class="hx-loose" type="button"></button></div>
      <div class="hx-plot"><div class="hx-tray"></div></div>
      <div class="hx-ctl"><label>Fold<input type="range" min="0" max="100" value="${Math.round(foldValue * 100)}" aria-label="Fold sessions that sit close together"></label><button class="hx-now" type="button">Now</button></div>
      <div class="hx-sheet"></div>`;
    const q = (s: string) => root.querySelector<HTMLElement>(s)!;
    this.legend = q('.hx-legend');
    this.trayButton = q('.hx-loose') as HTMLButtonElement;
    this.plot = q('.hx-plot');
    this.tray = q('.hx-tray');
    this.sheet = q('.hx-sheet');
    this.trayButton.onclick = () => this.tray.classList.toggle('open');
    q('input').oninput = (e) => on.fold(+(e.target as HTMLInputElement).value / 100);
    q('.hx-now').onclick = () => on.now();
    root.addEventListener('click', (e) => {
      const el = (e.target as HTMLElement).closest<HTMLElement>('[data-go],[data-open]');
      if (!el) return;
      if (el.dataset.go) { this.tray.classList.remove('open'); on.go(el.dataset.go); } else on.open();
    });
    this.hint();
  }

  setLegend(d: LegendData) {
    this.legend.innerHTML = (d.waiting ? `<span class="hx-w"><i></i>${d.waiting} waiting</span>` : '')
      + d.projects.map((p) => `<span><i style="background:${p.color}"></i>${esc(p.name)} ${p.n}</span>`).join('');
  }

  setTray(rows: TrayRow[]) {
    const waiting = rows.filter((r) => r.waiting).length;
    this.trayButton.textContent = `${rows.length} loose${waiting ? ` · ${waiting} waiting` : ''}`;
    this.trayButton.classList.toggle('hx-w', waiting > 0);
    this.trayButton.hidden = rows.length === 0;
    this.tray.innerHTML = `<h3>${rows.length} ended sessions with no link to another</h3>`
      + rows.map((r) => `<button type="button" data-go="${esc(r.id)}"${r.waiting ? ' class="hx-w"' : ''}><i style="background:${r.color}"></i><span>${esc(r.title)}</span><em>${esc(r.state)}</em></button>`).join('');
  }

  hint(title = 'Time runs outwards, the rim is now', text = 'Sessions next to each other are related. Drag to turn, pinch to zoom, tap a session.') {
    this.sheet.innerHTML = `<div class="hx-t">${esc(title)}</div><div class="hx-m">${esc(text)}</div>`;
  }

  session(s: SheetSession) {
    const chips = (list: Chip[]) => list.map((c) => `<button type="button" data-go="${esc(c.id)}">${c.word ? `<u>${esc(c.word)}</u> ` : ''}${esc(c.label)}</button>`).join('');
    this.sheet.innerHTML = `
      <div class="hx-head"><div class="hx-t${s.waiting ? ' hx-w' : ''}">${esc(s.title)}</div><button class="hx-go" type="button" data-open>Open</button></div>
      <div class="hx-m"><b style="color:${s.color}">${esc(s.project)}</b>${s.scope ? '/' + esc(s.scope) : ''} · ${esc(s.machine)} · <b${s.waiting ? ' class="hx-w"' : ''}>${esc(s.state)}</b> · ${esc(s.started)} to ${esc(s.last)}</div>
      <div class="hx-k">${chips(s.links) || '<span class="hx-none">No links. Placed by time only.</span>'}${s.near.length ? `<span class="hx-sep">Also near</span>${chips(s.near)}` : ''}</div>`;
  }

  group(g: SheetGroup) {
    this.sheet.innerHTML = `
      <div class="hx-head"><div class="hx-t">${g.count} sessions · ${esc(g.name)}</div></div>
      <div class="hx-m">${g.parts.map((p) => `<b style="color:${p.color}">${esc(p.project)}</b> ${p.n}`).join(' · ')} · tap again to unfold</div>
      <div class="hx-k">${g.members.map((c) => `<button type="button" data-go="${esc(c.id)}">${esc(c.label)}</button>`).join('')}</div>`;
  }
}
