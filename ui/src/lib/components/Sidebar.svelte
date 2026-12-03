<script lang="ts">
  // Barre latérale : nouvelle recherche, recherches enregistrées, emplacements, état de l'index.
  import { ask } from '@tauri-apps/plugin-dialog';
  import type { SavedSearch, Settings } from '../api';
  import { emptyFilters, store } from '../app.svelte';
  import { fmtNum, fmtSize } from '../format';
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';

  const saved = $derived(store.settings?.saved ?? []);
  const status = $derived(store.status);

  function openSaved(s: SavedSearch) {
    // Les filtres enregistrés (dont le dossier cible) sont rétablis avec la requête.
    const filters = { ...emptyFilters(), ...(s.filters ?? {}) };
    if (s.view === 'captures') store.open('captures', { savedId: s.id, query: s.query, filters });
    else if (s.view === 'big') store.open('big', { savedId: s.id, query: s.query, filters });
    else if (s.view === 'dupes') store.open('dupes', { savedId: s.id, filters });
    else store.open('search', { savedId: s.id, query: s.query, filters });
  }

  // ---------- Gestion des recherches enregistrées ----------
  let smenu = $state<{ s: SavedSearch; x: number; y: number } | null>(null);
  let editing = $state<{ s: SavedSearch; field: 'label' | 'query' } | null>(null);

  function editSaved(f: (list: SavedSearch[]) => void) {
    if (!store.settings) return;
    const next = $state.snapshot(store.settings) as Settings;
    f(next.saved);
    store.saveSettings(next);
  }

  function moveSaved(id: string, d: -1 | 1) {
    editSaved((l) => {
      const i = l.findIndex((x) => x.id === id);
      const j = i + d;
      if (i < 0 || j < 0 || j >= l.length) return;
      [l[i], l[j]] = [l[j], l[i]];
    });
  }

  async function removeSaved(s: SavedSearch) {
    const ok = await ask(`Supprimer la recherche enregistrée « ${s.label} » ?`, {
      title: 'FindWren',
      kind: 'warning',
      okLabel: 'Supprimer',
      cancelLabel: 'Annuler',
    });
    if (ok) editSaved((l) => l.splice(l.findIndex((x) => x.id === s.id), 1));
  }

  $effect(() => {
    if (!smenu) return;
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent && e.key !== 'Escape') return;
      if (e instanceof MouseEvent && (e.target as HTMLElement).closest('.smenu')) return;
      smenu = null;
    };
    setTimeout(() => document.addEventListener('mousedown', close));
    document.addEventListener('keydown', close);
    return () => {
      document.removeEventListener('mousedown', close);
      document.removeEventListener('keydown', close);
    };
  });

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
    // L'index des noms est complet ; le contenu des documents peut encore être en cours de lecture.
    const c = store.content;
    if (c?.enabled && c.running) {
      parts.push(c.total ? `Contenu des documents : ${fmtNum(c.done)} / ${fmtNum(c.total)}.` : 'Lecture du contenu des documents…');
    }
    return {
      title: errors.length ? 'Index partiel' : 'Index à jour',
      text: [`${fmtNum(status.entries)} éléments indexés.`, ...parts].join(' '),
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
      <div class="saved-row">
        <button
          type="button"
          class="item"
          class:on={isCurrent(s)}
          onclick={() => openSaved(s)}
          oncontextmenu={(e) => {
            e.preventDefault();
            smenu = { s, x: e.clientX, y: e.clientY };
          }}
        >
          <Icon name="star" size={16} />
          <span class="ellipsis">{s.label}</span>
        </button>
        <button
          type="button"
          class="more"
          aria-label="Gérer « {s.label} »"
          onclick={(e) => {
            const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
            smenu = { s, x: r.left, y: r.bottom + 4 };
          }}><Icon name="more" size={14} /></button
        >
      </div>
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
          {#if v.total}<span class="mono pct" title="Espace disque occupé">{v.pct} % occupé</span>{/if}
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

{#if smenu}
  {@const s = smenu.s}
  {@const i = saved.findIndex((x) => x.id === s.id)}
  <div class="menu smenu" role="menu" style="left: {Math.min(smenu.x, innerWidth - 230)}px; top: {Math.min(smenu.y, innerHeight - 220)}px">
    <button type="button" class="menu-item" role="menuitem" onclick={() => ((editing = { s, field: 'label' }), (smenu = null))}>
      <Icon name="pencil" size={15} />Renommer…
    </button>
    {#if s.view !== 'dupes'}
      <button type="button" class="menu-item" role="menuitem" onclick={() => ((editing = { s, field: 'query' }), (smenu = null))}>
        <Icon name="search" size={15} />Modifier la requête…
      </button>
    {/if}
    <button type="button" class="menu-item" role="menuitem" disabled={i <= 0} onclick={() => (moveSaved(s.id, -1), (smenu = null))}>
      <Icon name="chevron-up" size={15} />Monter
    </button>
    <button type="button" class="menu-item" role="menuitem" disabled={i >= saved.length - 1} onclick={() => (moveSaved(s.id, 1), (smenu = null))}>
      <Icon name="chevron-down" size={15} />Descendre
    </button>
    <div class="menu-sep"></div>
    <button type="button" class="menu-item danger" role="menuitem" onclick={() => ((smenu = null), removeSaved(s))}>
      <Icon name="trash" size={15} />Supprimer
    </button>
  </div>
{/if}
{#if editing}
  {@const e = editing}
  <Modal
    title={e.field === 'label' ? 'Nom de la recherche enregistrée' : 'Requête de la recherche enregistrée'}
    value={e.field === 'label' ? e.s.label : e.s.query}
    confirm="Enregistrer"
    onclose={() => (editing = null)}
    onsubmit={(v) => {
      editing = null;
      const val = v.trim();
      if (e.field === 'label' && !val) return;
      editSaved((l) => {
        const x = l.find((y) => y.id === e.s.id);
        if (x) x[e.field] = val;
      });
    }}
  />
{/if}

<style>
  .saved-row {
    position: relative;
    display: flex;
  }
  .saved-row .item {
    flex: 1;
    min-width: 0;
  }
  .more {
    position: absolute;
    right: 4px;
    top: 50%;
    transform: translateY(-50%);
    width: 26px;
    height: 26px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-3);
    display: none;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }
  .saved-row:hover .more,
  .more:focus-visible {
    display: flex;
  }
  .more:hover {
    background: var(--hover);
  }
  .smenu {
    position: fixed;
    z-index: 80;
    width: 220px;
  }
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
