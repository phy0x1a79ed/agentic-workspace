/**
 * Typed view of the trilium service's verb surface.
 *
 * Everything goes through `tool('trilium').call(...)` — the standard gateway
 * client — so the awm_session cookie and the caller identity header travel
 * uniformly, and the page never hand-rolls a fetch.
 *
 * There is one vault, shared by everyone who can sign in, so nothing here takes
 * a user: the verbs act on the vault and the session says who is asking.
 *
 * The vault's state is not here: it is the plugin's live check, which channel
 * reads for the Trilium site, and no page or agent calls it.
 *
 * **Only a read verb is here, and that is enforced elsewhere.** The service
 * refuses `start`, `stop`, `restart`, `restore`, `snapshot`, `export`, `logs`
 * and `init` for any caller arriving through an edge, because the vault is
 * shared: each of those is one person acting on everyone's work, and `restore`
 * discards it. They are operator verbs, run on the host. Leaving them out of
 * this module is the second line of that, not the first.
 */

import { tool } from '@awm/client';

const trilium = tool('trilium');

/** One database copy. `snapshot` is named, pinned and durable; `rolling` is
 *  Trilium's own rotation and is overwritten without warning. */
export interface SnapshotInfo {
  name: string;
  file: string;
  kind: 'snapshot' | 'rolling';
  bytes: number;
  modified: string;
  restorable: boolean;
}

export const snapshots = () =>
  trilium.call<{ snapshots: SnapshotInfo[] }>('snapshots');

/** Where the vault is served. A path, not a URL: it is the same origin as this
 *  page, behind the same session, so there is no host or port to get wrong. */
export const VAULT_PATH = '/trilium/';
