import { onDestroy } from 'svelte';
import type { Space } from './space';
import type { Facts } from './types';

/** A standing fact of the board as a reactive value, for use in a component's setup. */
export function fact<K extends keyof Facts>(space: Space, key: K): { readonly value: Facts[K] | undefined } {
  let value = $state.raw<Facts[K] | undefined>(space.get(key));
  onDestroy(space.watch(key, (v) => { value = v; }));
  return { get value() { return value; } };
}
