<script lang="ts">
  // Pied de page : état de l'index, message propre à la vue, rappel du raccourci global.
  import { prettyKeys, store } from '../app.svelte';

  const message = $derived(store.footer);
  const launcherKeys = $derived(prettyKeys(store.settings?.shortcuts.find((s) => s.action === 'launcher')?.keys ?? 'Alt+Space'));
  const st = $derived(store.status?.state ?? 'loading');
  const label = $derived(st === 'ready' ? 'Index à jour' : st === 'indexing' ? 'Indexation en cours…' : "Chargement de l'index…");
</script>

<footer class="foot">
  <span class="st"><span class="dot" style="background: {st === 'ready' ? 'var(--ok)' : 'var(--warn-text)'}"></span>{label}</span>
  {#if message}<span class="ellipsis">{message}</span>{/if}
  <span style="flex: 1"></span>
  <span class="quick">Recherche rapide : <kbd>{launcherKeys.join(' + ')}</kbd></span>
</footer>

<style>
  .foot {
    flex: none;
    display: flex;
    align-items: center;
    gap: 16px;
    min-height: 30px;
    padding: 0 16px;
    border-top: 1px solid var(--border);
    background: var(--chrome);
    color: var(--text-2);
    font-size: 12px;
  }
  .st {
    display: flex;
    align-items: center;
    gap: 6px;
    white-space: nowrap;
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
  }
  .quick {
    white-space: nowrap;
  }
  kbd {
    padding: 0 6px;
    border: 1px solid var(--border-strong);
    border-radius: 4px;
    background: var(--surface);
    color: var(--text-4);
  }
</style>
