/** The page furniture around the tree: the bar of buttons and the details of the selected session. */
import { STATE, esc } from './look.ts';

export interface Chip { id: string; word: string; label: string }
export interface Details { title: string; project: string; color: string; scope: string | null; machine: string; state: string; started: string; last: string; links: Chip[] }

export interface PanelHandlers {
  running(on: boolean): void;
  find(): void;
  zoom(v: number): void;
  go(id: string): void;
  open(): void;
}

export class Panel {
  readonly plot: HTMLElement;
  private slider: HTMLInputElement;
  private runner: HTMLButtonElement;
  private finder: HTMLButtonElement;
  private sheet: HTMLElement;

  constructor(root: HTMLElement, on: PanelHandlers) {
    root.innerHTML = `
      <div class="hx-plot"></div>
      <div class="hx-sheet"></div>
      <div class="hx-ctl"><button class="hx-run" type="button" aria-pressed="false">Running only</button><button class="hx-find" type="button" disabled>Find my chat</button>
        <label>Ring<input type="range" min="0" max="1" step="0.005" value="1" aria-label="Bend the rows into a ring">Rows</label></div>`;
    const q = <T extends HTMLElement>(s: string) => root.querySelector<T>(s)!;
    this.plot = q('.hx-plot');
    this.slider = q('input');
    this.finder = q('.hx-find');
    this.sheet = q('.hx-sheet');
    this.slider.oninput = () => on.zoom(+this.slider.value);
    this.finder.onclick = () => on.find();
    this.runner = q('.hx-run');
    this.runner.onclick = () => on.running(this.runner.ariaPressed !== 'true');
    this.sheet.onclick = (e) => {
      const el = (e.target as HTMLElement).closest<HTMLElement>('[data-go],[data-open]');
      if (el?.dataset.go) on.go(el.dataset.go);
      else if (el) on.open();
    };
    this.hint();
  }

  setZoom(v: number) { this.slider.value = String(v); }
  setRunning(on: boolean) { this.runner.ariaPressed = String(on); }
  setFind(on: boolean) { this.finder.disabled = !on; }

  hint(text = '') {
    const states = [STATE.waiting, STATE.busy, STATE.idle, STATE.stopped];
    this.sheet.innerHTML = `<div class="hx-states">${states.map((s) => `<span><i style="${s.color ? `background:${s.color};border-color:${s.color}` : ''}"></i>${s.word}</span>`).join('')}</div>${text ? `<div class="hx-m">${esc(text)}</div>` : '<div class="hx-m hx-tip">Tap a session to open its chat. Pinch or slide to bend the rows into the ring.</div>'}`;
  }

  details(s: Details) {
    this.sheet.innerHTML = `
      <div class="hx-head"><div class="hx-t">${esc(s.title)}</div><button class="hx-go" type="button" data-open>Open</button></div>
      <div class="hx-m"><b style="color:${s.color}">${esc(s.project)}</b>${s.scope ? ' / ' + esc(s.scope) : ''} · ${esc(s.machine)} · ${esc(s.state)} · ${esc(s.started)} to ${esc(s.last)}</div>
      <div class="hx-k">${s.links.map((c) => `<button type="button" data-go="${esc(c.id)}"><u>${esc(c.word)}</u> ${esc(c.label)}</button>`).join('') || '<span>No links to other sessions</span>'}</div>`;
  }
}
