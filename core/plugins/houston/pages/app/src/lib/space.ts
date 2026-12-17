/**
 * The message board the modules talk over. A standing fact keeps its latest value and replays to a
 * module that subscribes late. A message is a one-off: the poster waits until every listener has
 * dealt with it. Modules never import each other, only this board.
 */
import type { Facts } from './types';

/** One-off messages, by name, with the argument each carries. */
export interface Messages {
  /** Ask for the passkey tap. The listener settles when the dialog closes; `lock` tells the outcome. */
  unlock: void;
  /** Show this file in the Files module. */
  open_file: { node: string; path: string };
}

export class Space {
  private facts = new Map<keyof Facts, unknown>();
  private watchers = new Map<keyof Facts, Set<(value: never) => void>>();
  private listeners = new Map<keyof Messages, Set<(arg: never) => void | Promise<void>>>();

  set<K extends keyof Facts>(key: K, value: Facts[K]): void {
    this.facts.set(key, value);
    for (const fn of this.watchers.get(key) ?? []) (fn as (v: Facts[K]) => void)(value);
  }

  get<K extends keyof Facts>(key: K): Facts[K] | undefined {
    return this.facts.get(key) as Facts[K] | undefined;
  }

  /** Call `fn` with the current value at once if there is one, then on each change. Returns the unsubscribe. */
  watch<K extends keyof Facts>(key: K, fn: (value: Facts[K]) => void): () => void {
    let set = this.watchers.get(key);
    if (!set) this.watchers.set(key, (set = new Set()));
    set.add(fn as (value: never) => void);
    if (this.facts.has(key)) fn(this.facts.get(key) as Facts[K]);
    return () => set.delete(fn as (value: never) => void);
  }

  /** Send a one-off message. Resolves once every listener has settled. */
  async post<M extends keyof Messages>(name: M, ...arg: Messages[M] extends void ? [] : [Messages[M]]): Promise<void> {
    const fns = [...(this.listeners.get(name) ?? [])];
    await Promise.all(fns.map((fn) => (fn as (a: unknown) => void | Promise<void>)(arg[0])));
  }

  listen<M extends keyof Messages>(name: M, fn: (arg: Messages[M]) => void | Promise<void>): () => void {
    let set = this.listeners.get(name);
    if (!set) this.listeners.set(name, (set = new Set()));
    set.add(fn as (arg: never) => void | Promise<void>);
    return () => set.delete(fn as (arg: never) => void | Promise<void>);
  }
}
