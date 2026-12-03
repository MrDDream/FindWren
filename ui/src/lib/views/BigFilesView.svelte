<script lang="ts">
  // Onglet « Gros fichiers » : répartition par famille et tableau trié par taille.
  import { openFile, reveal, trash } from '../actions';
  import { api, type BigCategory, type Row } from '../api';
  import { emptyFilters, matchesSaved, store, updateSaved, type Tab } from '../app.svelte';
  import FileIcon from '../components/FileIcon.svelte';
  import FileMenu from '../components/FileMenu.svelte';
  import Icon from '../components/Icon.svelte';
  import WithinPicker from '../components/WithinPicker.svelte';
  import { BIG_CATS } from '../filetypes';
  import { fmtDate, fmtSize, plural, prettyDir } from '../format';
  import { ResultSet } from '../results.svelte';

  let { tab }: { tab: Tab } = $props();
  // La vue est recréée pour chaque onglet : l'identifiant initial suffit.
  // svelte-ignore state_referenced_locally
  const rs = new ResultSet(tab.id);
  let all = $state<Row[]>([]);
  let cat = $state<BigCategory | null>(null);
  let selId = $state<number | null>(null);
  let menu = $state<{ row: Row; x: number; y: number } | null>(null);

  /** Lignes affichées (le tableau n'est pas virtualisé : on en ajoute à la demande). */
  let limit = $state(2000);
  const MAX_LOADED = 200_000;

  $effect(() => {
    const params = { query: tab.query, filters: { ...emptyFilters(), within: tab.filters.within ?? null }, sort: 'size' as const, desc: true };
    void store.indexVersion;
    let stale = false;
    const t = setTimeout(async () => {
      const t0 = performance.now();
      if (!(await rs.run(params)) || stale) return;
      // Chargement par tranches : la répartition porte sur tous les fichiers trouvés.
      const out: Row[] = [];
      while (out.length < Math.min(rs.total, MAX_LOADED) && !stale) {
        const part = await api.rows(tab.id, out.length, 10_000);
        if (!part.length) break;
        out.push(...part);
      }
      if (!stale) all = out;
      // Le coût du chargement compte pour espacer les relances dues aux changements de l'index.
      rs.lastMs = performance.now() - t0;
    }, rs.delay(params, 60));
    return () => {
      stale = true;
      clearTimeout(t);
    };
  });

  const savedSearch = $derived(store.settings?.saved.find((x) => x.id === tab.savedId));
  const isSaved = $derived(matchesSaved(savedSearch, tab));
  const saveQuery = () => updateSaved(tab);
  const where = $derived.by(() => {
    const w = tab.filters.within;
    if (!w) return "sur l'ensemble des volumes";
    return `dans ${store.volumes.find((v) => v.key === w)?.label ?? w}`;
  });

  const grand = $derived(all.reduce((n, r) => n + r.size, 0));
  const breakdown = $derived(
    BIG_CATS.map((c) => {
      const bytes = all.filter((r) => r.big === c.id).reduce((n, r) => n + r.size, 0);
      return { ...c, bytes, pct: grand ? (bytes / grand) * 100 : 0 };
    }).filter((c) => c.bytes > 0),
  );
  const rows = $derived(cat ? all.filter((r) => r.big === cat) : all);
  const shown = $derived(rows.reduce((n, r) => n + r.size, 0));
  const max = $derived(rows[0]?.size ?? 1);
  const current = $derived(rows.find((r) => r.id === selId) ?? null);
  const color = (b: BigCategory) => BIG_CATS.find((c) => c.id === b)?.color ?? '#9AA2AE';
  const catLabel = (b: BigCategory) => BIG_CATS.find((c) => c.id === b)?.label ?? 'Autres';

  function analyse(r: Row) {
    store.open('search', { query: '', filters: { ...emptyFilters(), within: r.dir }, sort: 'size', desc: true });
  }

  async function del(r: Row) {
    const done = await trash([r.path], r.size);
    if (done.length) {
      all = all.filter((x) => !done.includes(x.path));
      selId = null;
    }
  }

  function onKey(e: KeyboardEvent) {
    if ((e.target as HTMLElement).tagName === 'INPUT') return;
    const i = rows.findIndex((r) => r.id === selId);
    if (e.key === 'ArrowDown') selId = rows[Math.min(rows.length - 1, i + 1)]?.id ?? null;
    else if (e.key === 'ArrowUp') selId = rows[Math.max(0, i - 1)]?.id ?? null;
    else if (e.key === 'Enter' && current) openFile(current.path);
    else return;
    e.preventDefault();
  }

  $effect(() => {
    store.footer = isSaved ? `Recherche enregistrée · ${tab.query}` : `Requête modifiée · ${tab.query}`;
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="view" onkeydown={onKey}>
  <main class="main">
    <div class="search-box">
      <Icon name="search" size={18} stroke={2} color="var(--text-2)" />
      <label for="q-big" class="sr">Requête de la recherche enregistrée</label>
      <input
        id="q-big"
        class="mono"
        style="font-size: 14px"
        value={tab.query}
        oninput={(e) => store.update(tab.id, { query: e.currentTarget.value })}
        spellcheck="false"
      />
      <WithinPicker value={tab.filters.within} onchange={(w) => store.update(tab.id, { filters: { ...tab.filters, within: w } })} />
      {#if isSaved}
        <span class="saved"><Icon name="star" size={13} fill="currentColor" />Enregistrée</span>
      {:else if tab.savedId}
        <button type="button" class="ghost save-q" onclick={saveQuery}><Icon name="star" size={13} />Enregistrer</button>
      {/if}
    </div>

    <section class="card rep" aria-label="Répartition">
      <div class="sum">
        <span class="total">{fmtSize(cat ? shown : grand)}</span>
        <span class="desc">
          {#if cat}
            {plural(rows.length, 'fichier', 'fichiers')} · {catLabel(cat).toLowerCase()}
          {:else}
            {plural(rs.total, 'fichier', 'fichiers')} correspondant{rs.total > 1 ? 's' : ''} {where}{rs.total > all.length
              ? ` (répartition calculée sur les ${all.length.toLocaleString('fr-FR')} plus gros)`
              : ''}
          {/if}
        </span>
        <span style="flex: 1"></span>
        {#if cat}<button type="button" class="link-btn" onclick={() => (cat = null)}>Tout afficher</button>{/if}
      </div>
      <div class="stack" aria-hidden="true">
        {#each breakdown as c (c.id)}
          <span style="width: {c.pct.toFixed(2)}%; background: {c.color}; opacity: {cat && cat !== c.id ? 0.25 : 1}"></span>
        {/each}
      </div>
      <div class="legend">
        {#each breakdown as c (c.id)}
          <button type="button" class="chip" class:on={cat === c.id} aria-pressed={cat === c.id} onclick={() => ((cat = cat === c.id ? null : c.id), (selId = null))}>
            <span class="sw" style="background: {c.color}"></span>{c.label}<span class="mono v">{fmtSize(c.bytes)}</span>
          </button>
        {/each}
      </div>
    </section>

    <section class="card table" aria-label="Fichiers">
      <div class="scroll">
        <div style="min-width: 660px">
          <div class="head">
            <span>Nom</span><span>Emplacement</span><span class="sorted">Taille <span style="color: var(--accent)">↓</span></span><span>Modifié</span>
          </div>
          {#each rows.slice(0, limit) as r (r.id)}
            <!-- svelte-ignore a11y_click_events_have_key_events -->
            <div
              class="row"
              class:on={selId === r.id}
              role="option"
              tabindex="-1"
              aria-selected={selId === r.id}
              onclick={() => (selId = r.id)}
              ondblclick={() => openFile(r.path)}
              oncontextmenu={(e) => {
                e.preventDefault();
                selId = r.id;
                menu = { row: r, x: e.clientX, y: e.clientY };
              }}
            >
              <span class="name">
                <FileIcon row={r} />
                <span class="ellipsis" style="font-weight: 500">{r.name}</span>
                {#if r.big === 'sys'}<span class="sysb">Système</span>{/if}
              </span>
              <span class="ellipsis dir" title={r.dir}>{prettyDir(r.dir)}</span>
              <span class="sz">
                <span class="bar"><span style="width: {Math.max(2, Math.round((r.size / max) * 100))}%; background: {color(r.big)}"></span></span>
                <span class="mono">{fmtSize(r.size)}</span>
              </span>
              <span class="dir">{fmtDate(r.mtime, false)}</span>
            </div>
          {:else}
            {#if rs.ready}<p class="none">Aucun fichier ne correspond à cette recherche.</p>{/if}
          {/each}
          {#if rows.length > limit}
            <button type="button" class="ghost more" onclick={() => (limit += 2000)}>
              Afficher {Math.min(2000, rows.length - limit).toLocaleString('fr-FR')} fichiers de plus ({(rows.length - limit).toLocaleString('fr-FR')} restants)
            </button>
          {/if}
        </div>
      </div>
      {#if current}
        <div class="actionbar">
          <span class="ellipsis" style="flex: 1"><strong>{current.name}</strong> · {fmtSize(current.size)} · {catLabel(current.big)}</span>
          <button type="button" class="btn" onclick={() => reveal(current.path)}><Icon name="folder" />Ouvrir le dossier</button>
          <button type="button" class="btn" onclick={() => analyse(current)}><Icon name="bars" />Analyser le dossier</button>
          {#if current.managed}
            <span class="managed">Géré par Windows : à régler dans les paramètres système.</span>
          {:else}
            <button type="button" class="btn danger" onclick={() => del(current)}><Icon name="trash" />Mettre à la corbeille</button>
          {/if}
        </div>
      {/if}
    </section>
  </main>
</div>

{#if menu}
  <FileMenu row={menu.row} x={menu.x} y={menu.y} onclose={() => (menu = null)} ontrashed={(p) => (all = all.filter((x) => !p.includes(x.path)))} />
{/if}

<style>
  .more {
    width: 100%;
    height: 40px;
    color: var(--accent-strong);
    font-size: 13px;
  }
  .save-q {
    height: 28px;
    padding: 0 10px;
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
    color: var(--accent-strong);
  }
  .view {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .main {
    flex: 1;
    min-height: 0;
    padding: 16px 20px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .saved {
    height: 30px;
    padding: 0 10px;
    border-radius: 8px;
    background: var(--saved-soft);
    color: var(--saved-text);
    font-size: 12px;
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .rep {
    padding: 16px 18px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .sum {
    display: flex;
    align-items: baseline;
    gap: 12px;
    flex-wrap: wrap;
  }
  .total {
    font-size: 26px;
    font-weight: 700;
    letter-spacing: -0.02em;
  }
  .desc {
    font-size: 13px;
    color: var(--text-2);
  }
  .stack {
    display: flex;
    gap: 2px;
    height: 14px;
    border-radius: 7px;
    overflow: hidden;
    background: var(--sep);
  }
  .stack span {
    height: 100%;
  }
  .legend {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .chip {
    height: 32px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface);
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    cursor: pointer;
  }
  .chip:hover {
    background: var(--hover-2);
  }
  .chip.on {
    background: var(--accent-soft);
    border-color: var(--accent-border);
  }
  .sw {
    width: 10px;
    height: 10px;
    border-radius: 3px;
  }
  .v {
    font-size: 12px;
    color: var(--text-2);
  }
  .table {
    flex: 1;
    min-height: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow: auto;
  }
  .head,
  .row {
    display: grid;
    grid-template-columns: minmax(0, 2.2fr) minmax(0, 1.8fr) 200px 100px;
    gap: 14px;
    padding: 0 16px;
    align-items: center;
  }
  .head {
    position: sticky;
    top: 0;
    height: 36px;
    background: var(--surface-2);
    border-bottom: 1px solid var(--border);
    font-size: 12px;
    font-weight: 600;
    color: var(--text-3);
    z-index: 1;
  }
  .head .sorted {
    color: var(--text);
  }
  .row {
    min-height: var(--row-h-small);
    border-bottom: 1px solid var(--sep);
    font-size: 13px;
  }
  .row:hover {
    background: var(--row-hover);
  }
  .row.on {
    background: var(--accent-soft);
  }
  .name {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }
  .sysb {
    flex: none;
    padding: 1px 6px;
    border-radius: 5px;
    background: var(--surface-3);
    color: var(--text-2);
    font-size: 11px;
    font-weight: 600;
  }
  .dir {
    color: var(--text-2);
    white-space: nowrap;
  }
  .sz {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .bar {
    flex: 1;
    height: 8px;
    border-radius: 4px;
    background: var(--sep);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    border-radius: 4px;
  }
  .sz .mono {
    width: 64px;
    text-align: right;
    font-size: 12px;
    font-weight: 500;
  }
  .actionbar {
    flex: none;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    padding: 12px 16px;
    border-top: 1px solid var(--border);
    background: var(--surface-2);
    font-size: 13px;
  }
  .actionbar .btn {
    height: 36px;
  }
  .managed {
    font-size: 12px;
    color: var(--text-2);
  }
  .none {
    margin: 0;
    padding: 40px 16px;
    text-align: center;
    color: var(--text-3);
  }
</style>
