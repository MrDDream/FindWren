<script lang="ts">
  // Barre latérale : nouvelle recherche, recherches enregistrées, emplacements, état de l'index.
  import { store } from '../app.svelte';
  import { fmtNum, fmtSize } from '../format';
  import Icon from './Icon.svelte';

  const saved = $derived(store.settings?.saved ?? []);
  const status = $derived(store.status);

  function openSaved(s: { id: string; view: string; query: string; label: string }) {
    if (s.view === 'captures') store.open('captures', { savedId: s.id, query: s.query });
    else if (s.view === 'big') store.open('big', { savedId: s.id, query: s.query });
    else if (s.view === 'dupes') store.open('dupes', { savedId: s.id });
    else store.open('search', { savedId: s.id, query: s.query });
  }

  function isCurrent(s: { id: string; view: string }) {
    const t = store.active;
    if (!t) return false;
    if (s.view === 'dupes') return t.kind === 'dupes';
    return t.savedId === s.id;
  }

  const summary = $derived.by(() => {
    if (!status) return { title: 'Chargement…', text: '', color: 'var(--text-3)' };
    if (status.state === 'loading') return { title: "Chargement de l'index…", text: '', color: 'var(--warn-text)' };
    const indexing = status.volumes.filter((v) => v.state === 'indexing' || v.state === 'waiting');
    if (indexing.length) {
      const v = indexing[0];
      return {
        title: 'Indexation en cours',
        text: `${v.label} · ${fmtNum(v.progress)} éléments lus`,
        color: 'var(--warn-text)',
      };
    }
    const live = status.volumes.filter((v) => v.state === 'live').map((v) => v.key);
    const periodic = status.volumes.filter((v) => v.state === 'periodic').map((v) => v.label);
    const errors = status.volumes.filter((v) => v.state === 'error');
    const parts: string[] = [];
    if (live.length) parts.push(`${live.join(', ').replace(/, ([^,]*)$/, ' et $1')} suivi${live.length > 1 ? 's' : ''} en temps réel.`);
    if (periodic.length) parts.push(`${periodic.join(', ')} analysé${periodic.length > 1 ? 's' : ''} périodiquement.`);
    if (errors.length) parts.push(`${errors[0].label} : ${errors[0].error ?? 'erreur'}.`);
    return {
      title: errors.length ? 'Index partiel' : 'Index à jour',
      text: parts.join(' ') || `${fmtNum(status.entries)} éléments indexés.`,
      color: errors.length ? 'var(--danger)' : 'var(--ok)',
    };
  });
</script>

<nav aria-label="Navigation" class="side">
  <button type="button" class="new" onclick={() => store.open('home')}>
    <Icon name="plus" size={16} stroke={2.2} />
    <span class="ellipsis" style="flex: 1; text-align: left">Nouvelle recherche</span>
    {#if store.keyLabel('newTab')}<span class="keys">{#each store.keyLabel('newTab', '|').split('|') as k (k)}<kbd>{k}</kbd>{/each}</span>{/if}
  </button>

  <div class="group">
    <h2 class="section-title">Recherches enregistrées</h2>
    {#each saved as s (s.id)}
      <button type="button" class="item" class:on={isCurrent(s)} onclick={() => openSaved(s)}>
        <Icon name="star" size={16} />
        <span class="ellipsis">{s.label}</span>
      </button>
    {/each}
  </div>

  <div class="group">
    <h2 class="section-title">Emplacements</h2>
    {#each store.volumes as v (v.key)}
      <button
        type="button"
        class="vol"
        title="Chercher dans {v.label}"
        onclick={() => store.openSearch('', true, { filters: { types: [], size: null, modified: null, within: v.key, kind: null } })}
      >
        <div class="vol-head">
          <Icon name={v.network ? 'server' : v.removable ? 'usb' : 'drive'} size={16} color="var(--text-2)" />
          <span class="ellipsis" style="flex: 1; font-weight: 500">{v.label}</span>
          {#if v.total}<span class="mono pct">{v.pct} %</span>{/if}
        </div>
        {#if v.total}
          <div class="vol-body">
            <span class="bar"><span style="width: {v.pct}%; background: {v.network ? '#0E7490' : 'var(--accent)'}"></span></span>
            <span class="info ellipsis">{v.network ? 'Partage réseau · ' : ''}{fmtSize(v.used)} utilisés sur {fmtSize(v.total)}</span>
          </div>
        {/if}
      </button>
    {/each}
  </div>

  <span style="flex: 1"></span>

  <div class="state card">
    <span class="state-title"><span class="dot" style="background: {summary.color}"></span>{summary.title}</span>
    {#if summary.text}<span class="state-text">{summary.text}</span>{/if}
  </div>
  <button type="button" class="item" class:on={store.active?.kind === 'settings'} onclick={() => store.open('settings')}>
    <Icon name="sliders" size={16} />Paramètres
  </button>
</nav>

<style>
  .side {
    flex: 0 0 260px;
    min-width: 0;
    padding: 16px 12px;
    display: flex;
    flex-direction: column;
    gap: 20px;
    border-right: 1px solid var(--border);
    overflow-y: auto;
  }
  .new {
    flex: none;
    height: 40px;
    padding: 0 10px 0 12px;
    border: 0;
    border-radius: 10px;
    background: var(--accent);
    color: var(--on-accent);
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    font-weight: 600;
    box-shadow: 0 1px 2px color-mix(in srgb, var(--accent) 35%, transparent);
    cursor: pointer;
  }
  .new:hover {
    background: var(--accent-strong);
  }
  .keys {
    display: flex;
    gap: 3px;
  }
  .keys kbd {
    font-size: 10px;
    line-height: 18px;
    padding: 0 5px;
    border-radius: 4px;
    background: var(--accent-kbd);
    color: var(--on-accent);
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .group h2 {
    margin-bottom: 4px;
    padding: 0 10px;
  }
  .item {
    flex: none;
    height: 36px;
    padding: 0 10px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: var(--text-4);
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
    text-align: left;
  }
  .item:hover {
    background: var(--hover);
  }
  .item.on {
    background: var(--accent-side);
    color: var(--accent-strong);
    font-weight: 600;
  }
  .vol {
    padding: 7px 10px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    display: flex;
    flex-direction: column;
    gap: 6px;
    text-align: left;
    cursor: pointer;
  }
  .vol:hover {
    background: var(--hover);
  }
  .vol-head {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 13px;
    min-width: 0;
  }
  .pct {
    flex: none;
    font-size: 11px;
    color: var(--text-2);
  }
  .vol-body {
    margin-left: 26px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .bar {
    display: block;
    height: 4px;
    border-radius: 4px;
    background: var(--border);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    border-radius: 4px;
  }
  .info {
    font-size: 11px;
    color: var(--text-3);
  }
  .state {
    flex: none;
    padding: 12px;
    border-radius: 12px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
  }
  .state-title {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 600;
    font-size: 13px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
  }
  .state-text {
    color: var(--text-3);
  }
</style>
