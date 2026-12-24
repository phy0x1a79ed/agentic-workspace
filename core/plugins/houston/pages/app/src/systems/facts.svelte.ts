import { problem } from '../lib/api';
import { app } from '../lib/state.svelte';
import type { Group, History, Job, Settings } from '../lib/types';
import { mergeHistory } from './data';

const HISTORY_MS = 30_000;
const FACTS_MS = 15_000;

/** What only Systems needs. It is read as the page starts, and again while Systems shows. */
class Facts {
  history = $state.raw<History | null>(null);
  historyError = $state('');
  jobs = $state.raw<Job[]>([]);
  settings = $state.raw<Settings>({ version: 0, groups: {}, hidden: [] });
  now = $state(Date.now());

  private async loadHistory(): Promise<void> {
    try {
      this.history = mergeHistory(this.history, await this.api.history(this.history?.at ? this.history.at - 90_000 : undefined));
      this.historyError = '';
    } catch (e) { this.historyError = problem(e); }
  }
  private api = app.api;

  private async loadRest(): Promise<void> {
    this.now = Date.now();
    await Promise.all([app.loadFacts(), this.api.jobs().then((j) => { this.jobs = j.jobs; }).catch(() => {}), this.api.settings().then((s) => { this.settings = s; }).catch(() => {})]);
  }

  private load(): void {
    void this.loadHistory();
    void this.loadRest();
  }

  /** Reads all of it as the page starts, so that Systems opens with its figures. The server first gives what it holds, and reads anew once a page is there. */
  early(): void {
    this.load();
    setTimeout(() => this.load(), 6000);
  }

  /** Reads now and then again at an interval, because the server offers no event for these. */
  run(): () => void {
    this.load();
    const go = (fn: () => void) => () => { if (!document.hidden) fn(); };
    const a = setInterval(go(() => void this.loadHistory()), HISTORY_MS), b = setInterval(go(() => void this.loadRest()), FACTS_MS);
    return () => { clearInterval(a); clearInterval(b); };
  }

  private async save(change: { groups?: Record<string, Group>; hidden?: string[] }): Promise<void> {
    const before = this.settings;
    this.settings = { ...before, ...change };
    try { this.settings = await this.api.saveSettings({ version: before.version, ...change }); } catch (e) {
      app.toast(problem(e));
      this.settings = await this.api.settings().catch(() => before);
    }
  }
  move(machine: string, group: Group): void { void this.save({ groups: { ...this.settings.groups, [machine]: group } }); }
  toggle(service: string): void {
    const { hidden } = this.settings;
    void this.save({ hidden: hidden.includes(service) ? hidden.filter((s) => s !== service) : [...hidden, service] });
  }
}
export const facts = new Facts();

/** A session by name. One that ended long ago has only its id. */
export function sessionName(id: string): string {
  return app.sessions.find((s) => s.id === id)?.name ?? app.titles.get(id) ?? `ended session ${id.replace(/^(cc|cx|ds)/, '').slice(0, 6)}`;
}
