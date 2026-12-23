import assert from 'node:assert/strict';
import { test } from 'node:test';
import { forecast } from './quota.ts';

test('a quota that runs out says when, and how long before the reset', () => {
  // Wednesday 09:00 UTC-7, four days before the reset, with 60% used and a week that would take 140%.
  const at = Date.UTC(2026, 11, 23, 16);
  const row = { service: 's', label: 'l', at_ms: at, resets_at_ms: at + 96 * 3600e3, used_percent: 60, projected_percent: 140, ratio: null, basis: 'pace' as const, advice: 'slower' as const, typical_percent: null };
  const f = forecast(row)!;
  assert.equal(f.pace, "At this pace it runs out Friday 9 am, 2 days before the reset, Sunday 9 am. The week would take 140% of the quota.");
  assert.equal(f.outlook, "Quota 60% used, runs out 2 days before Sunday's reset");
  assert.equal(forecast({ ...row, projected_percent: 98 })!.pace, 'At this pace you reach 98% by the reset, Sunday 9 am.');
});
