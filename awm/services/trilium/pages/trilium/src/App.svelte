<script lang="ts">
  // The reception page for the shared vault: a way in, and the copies to
  // recover from.
  //
  // It reports rather than controls: every verb that acts on the vault is
  // refused for a caller arriving through an edge, because the vault is shared
  // and those are one person's button on everyone's work. Whether the vault is
  // up is its live check, which channel reads for the Trilium site; a vault
  // that is still starting answers the link with a waiting page of its own.
  import { onMount } from 'svelte';
  import * as api from './lib/api';

  let error = $state<string | null>(null);
  let copies = $state<api.SnapshotInfo[] | null>(null);
  let shown = $state(false);

  onMount(async () => {
    try {
      copies = (await api.snapshots()).snapshots;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  });

  const pinned = $derived(copies?.filter((s) => s.kind === 'snapshot').length ?? 0);
  const rolling = $derived(copies?.filter((s) => s.kind === 'rolling').length ?? 0);
</script>

<main>
  <header>
    <h1>Vault</h1>
  </header>

  <p class="hint">
    One knowledge base, shared by everyone who can sign in. There is no second
    password: you are already signed in, and the vault is served on this origin
    behind that same session.
  </p>

  {#if error}<p class="error">{error}</p>{/if}

  <section>
    <a class="primary" href={api.VAULT_PATH}>Open the vault</a>
    <p class="hint">
      Same origin, same session — no new tab and nothing further to sign in to.
    </p>

    {#if copies}
      <p class="steps" data-ok={pinned > 0}>
        {pinned} pinned snapshot(s)
        <span class="dim">· {rolling} rolling copy(ies), overwritten on a schedule</span>
      </p>

      <div class="row">
        <button onclick={() => (shown = !shown)}>{shown ? 'Hide copies' : 'Copies'}</button>
      </div>

      {#if shown}
        {#if copies.length === 0}
          <p class="hint">No copies yet.</p>
        {:else}
          <table>
            <tbody>
              {#each copies as s (s.file)}
                <tr>
                  <td>{s.kind === 'snapshot' ? 'pinned' : 'rolling'}</td>
                  <td class="dim">{s.modified}</td>
                  <td>{s.name}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        {/if}
        <p class="hint">
          Taking a copy is <code>awm trilium snapshot</code> and putting one back
          is <code>awm trilium restore --snapshot &lt;name&gt; --confirm</code>,
          both on the host. A restore replaces the whole vault and every note
          anyone has written since, which is why it is a verb and not a button.
        </p>
      {/if}
    {:else if !error}
      <p class="hint">Loading…</p>
    {/if}
  </section>

  <section>
    <h2>Recovery</h2>
    <p class="hint">
      Notes are stored as HTML, and the markdown tree in the vault's scope is
      an export of it. Read and diff that tree freely. Recover from a pinned
      snapshot, never from the markdown — the export is a conversion, and
      converting it back loses formatting.
    </p>
  </section>
</main>

<style>
  main {
    max-width: 44rem;
    margin: 0 auto;
    padding: 2rem 1.25rem 4rem;
    font: 15px/1.5 var(--font-sans, system-ui, sans-serif);
    color: var(--text, #e6e6e6);
  }
  header { display: flex; align-items: baseline; gap: 0.75rem; }
  h1 { font-size: 1.4rem; margin: 0 0 0.5rem; }
  h2 { font-size: 0.8rem; text-transform: uppercase; letter-spacing: 0.08em;
       color: var(--text-dim, #9a9a9a); margin: 2rem 0 0.5rem; }

  button {
    font: inherit; padding: 0.4rem 0.8rem; border-radius: 6px;
    border: 1px solid var(--border, #3a3a3a);
    background: var(--surface, #1e1e1e); color: inherit; cursor: pointer;
  }
  /* An anchor, not a button: the vault is a page on this origin, so it should
     middle-click, bookmark and open in a new tab like any other link. */
  .primary {
    display: block; text-align: center; text-decoration: none;
    width: 100%; padding: 0.7rem; font-weight: 600; border-radius: 6px;
    background: var(--accent, #2f6fed); border-color: transparent; color: #fff;
  }
  .row { display: flex; gap: 0.5rem; flex-wrap: wrap; margin-top: 0.75rem; }

  .steps { padding-left: 1.4rem; position: relative; margin: 0.75rem 0 0; }
  /* The marker carries the state, so a screenshot of this page is readable
     without colour vision: ✓ / ✗, not two shades of dot. */
  .steps::before { content: '✗'; position: absolute; left: 0; color: var(--warn, #fbbf24); }
  .steps[data-ok='true']::before { content: '✓'; color: var(--ok, #4ade80); }

  code { font-size: 0.85em; background: var(--surface, #1a1a1a); padding: 0.1em 0.3em;
         border-radius: 4px; }
  .dim { color: var(--text-dim, #9a9a9a); }
  .hint { color: var(--text-dim, #9a9a9a); font-size: 0.85rem; }
  .error { color: var(--error, #f87171); }
  table { width: 100%; border-collapse: collapse; font-size: 0.85rem; margin-top: 0.5rem; }
  td { padding: 0.15rem 0.5rem 0.15rem 0; vertical-align: top; }
  td:first-child { width: 5rem; color: var(--text-dim, #9a9a9a); }
</style>
