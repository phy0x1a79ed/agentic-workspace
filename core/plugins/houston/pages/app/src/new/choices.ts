import { app, type Choice } from '../lib/state.svelte';
import type { HarnessRow, ModelRow } from '../lib/types';

const EFFORTS: Record<string, string> = { xhigh: 'Extra high' };
export const effortName = (e: string): string => EFFORTS[e] ?? `${e[0].toUpperCase()}${e.slice(1)}`;
export const familyName = (m: ModelRow): string => m.family ?? m.label;

const rowOf = (c: Choice): { harness?: HarnessRow; model?: ModelRow } => {
  const harness = app.catalogue(c.node)?.harnesses.find((h) => h.platform === c.platform);
  return { harness, model: harness?.models.find((m) => m.id === c.model) };
};
export const modelOf = (c: Choice): ModelRow | undefined => rowOf(c).model;
export const familyOf = (c: Choice): string => { const m = modelOf(c); return m ? familyName(m) : c.model || 'The default model'; };

export function pickModel(h: HarnessRow, m: ModelRow): void {
  const c = app.choice;
  c.platform = h.platform;
  c.model = m.id;
  if (!m.efforts.includes(c.effort)) c.effort = m.default_effort ?? m.efforts[0] ?? '';
}

/** Moves a choice that the machine cannot run to the nearest one that it can. */
export function settleChoice(): void {
  const rows = app.catalogue(app.choice.node)?.harnesses;
  if (!rows || modelOf(app.choice)?.available) return;
  const ready = (h: HarnessRow) => h.models.find((m) => m.available && !m.named_only) ?? h.models.find((m) => m.available);
  const harness = [...rows].sort((a, b) => Number(b.platform === app.choice.platform) - Number(a.platform === app.choice.platform)).find(ready);
  if (harness) pickModel(harness, ready(harness)!);
}
