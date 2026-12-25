interface Watcher { onclose: (() => void) | null; destroy(): void }

/** Android's back button calls `close` first, until the returned function ends it. */
export function onBack(close: () => void): () => void {
  if (!('CloseWatcher' in window)) return () => {};
  const watcher = new (window as unknown as { CloseWatcher: new () => Watcher }).CloseWatcher();
  watcher.onclose = close;
  return () => { watcher.onclose = null; watcher.destroy(); };
}
