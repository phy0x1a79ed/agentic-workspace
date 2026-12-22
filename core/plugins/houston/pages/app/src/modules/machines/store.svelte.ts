import type { Api } from '../../lib/api';
import type { Fleet, NodeFigures } from '../../lib/types';
import { merge, silent } from './data';

export type Figures = NodeFigures & { err: string | null };

const FLEET_EVERY_MS = 30_000;

/**
 * The page's figures. They run only while `on` is true: the page is showing and the tab is visible. The roster is read
 * again every 30 s, which also restarts any node whose long poll stopped. Each node's figures hold at alcor until the
 * node sends more, so the long poll needs no timer.
 */
export class Store {
  fleet = $state.raw<Fleet | null>(null);
  figures = $state.raw(new Map<string, Figures>());
  failed = $state('');
  private following = new Set<string>();
  private on = false;
  private timer: ReturnType<typeof setInterval> | undefined;

  constructor(private api: Api) {}

  set(on: boolean): void {
    if (on === this.on) return;
    this.on = on;
    clearInterval(this.timer);
    if (!on) return;
    this.timer = setInterval(() => void this.loadFleet(), FLEET_EVERY_MS);
    void this.start();
  }

  stop(): void { this.set(false); }

  async loadFleet(): Promise<void> {
    try {
      this.fleet = await this.api.fleet();
      this.failed = '';
      this.followAll();
    } catch {
      this.failed = 'Could not read the roster';
    }
  }

  private async start(): Promise<void> {
    const first = this.api.machines().then((all) => { for (const [n, f] of Object.entries(all.nodes ?? {})) this.take(n, f); }).catch(() => {});
    await Promise.all([this.loadFleet(), first]);
  }

  private take(node: string, answer: NodeFigures): boolean {
    const held = this.figures.get(node);
    const samples = merge(held?.samples ?? [], answer.samples);
    const fresh = samples !== held?.samples;
    const next = new Map(this.figures);
    next.set(node, { samples, ssh: answer.ssh ?? null, err: null });
    this.figures = next;
    return fresh;
  }

  private fail(node: string, err: string): void {
    const next = new Map(this.figures);
    const held = this.figures.get(node);
    next.set(node, { samples: held?.samples ?? [], ssh: held?.ssh ?? null, err });
    this.figures = next;
  }

  private followAll(): void {
    for (const n of this.fleet?.nodes ?? []) if (!silent(n)) void this.follow(n.node);
  }

  private async follow(node: string): Promise<void> {
    if (this.following.has(node)) return;
    this.following.add(node);
    try {
      while (this.on) {
        const after = this.figures.get(node)?.samples.at(-1)?.ts;
        const answer = await this.api.machines(node, after);
        if (!this.take(node, answer)) return this.fail(node, 'the node sent nothing');
      }
    } catch (e) {
      this.fail(node, e instanceof Error ? e.message : 'failed');
    } finally {
      this.following.delete(node);
    }
  }
}
