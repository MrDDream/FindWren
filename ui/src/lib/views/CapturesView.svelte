<script lang="ts">
  // Onglet « Captures d'écran » : galerie groupée par période, taille des vignettes réglable.
  import { copyImage, openFile, reveal } from '../actions';
  import { api, type Row, type SortKey } from '../api';
  import { store, type Tab } from '../app.svelte';
  import Dropdown from '../components/Dropdown.svelte';
  import FileMenu from '../components/FileMenu.svelte';
  import Icon from '../components/Icon.svelte';
  import Thumb from '../components/Thumb.svelte';
  import { typeStyle } from '../filetypes';
  import { fmtDate, fmtSize, plural } from '../format';
  import { ResultSet } from '../results.svelte';

  let { tab }: { tab: Tab } = $props();
  // La vue est recréée pour chaque onglet : l'identifiant initial suffit.
  // svelte-ignore state_referenced_locally
  const rs = new ResultSet(tab.id);
  let rows = $state<Row[]>([]);
  let selId = $state<number | null>(null);
  let group = $state<'jour' | 'mois' | 'aucun'>('jour');
  let menu = $state<{ row: Row; x: number; y: number } | null>(null);
  let dims = $state<{ width: number; height: number } | null>(null);
  const zoom = $derived(tab.zoom ?? 150);

  const saved = $derived(store.settings?.saved.find((s) => s.id === tab.savedId));
  const isSaved = $derived(!!saved && saved.query === tab.query);

  $effect(() => {
    const params = { query: tab.query, filters: { types: [], size: null, modified: null, within: null }, sort: tab.sort, desc: tab.desc };
    void store.indexVersion;
    const t = setTimeout(async () => {
      const t0 = performance.now();
      if (await rs.run(params)) {
        rows = await rs.all(3000);
        rs.lastMs = performance.now() - t0;
      }
    }, rs.delay(params, 60));
    return () => clearTimeout(t);
  });

  const current = $derived(rows.find((r) => r.id === selId) ?? rows[0]);
  $effect(() => {
    dims = null;
    if (current) api.imageInfo(current.path).then((d) => (dims = d)).catch(() => {});
  });

  const totalBytes = $derived(rows.reduce((n, r) => n + r.size, 0));

  const MONTHS = ['janvier', 'février', 'mars', 'avril', 'mai', 'juin', 'juillet', 'août', 'septembre', 'octobre', 'novembre', 'décembre'];
  function period(r: Row): string {
    const d = new Date(r.mtime * 1000);
    if (group === 'mois') return `${MONTHS[d.getMonth()][0].toUpperCase()}${MONTHS[d.getMonth()].slice(1)} ${d.getFullYear()}`;
    const now = new Date();
    const today = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
    const t = d.getTime();
    if (t >= today) return "Aujourd'hui";
    if (t >= today - 86_400_000) return 'Hier';
    if (t >= today - 6 * 86_400_000) return 'Cette semaine';
    if (d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth()) return `Plus tôt en ${MONTHS[d.getMonth()]}`;
    return `${MONTHS[d.getMonth()][0].toUpperCase()}${MONTHS[d.getMonth()].slice(1)} ${d.getFullYear()}`;
  }

  const groups = $derived.by(() => {
    if (group === 'aucun' || (tab.sort !== 'mtime' && tab.sort !== 'ctime')) return [{ label: '', rows }];
    const out: { label: string; rows: Row[] }[] = [];
    for (const r of rows) {
      const p = period(r);
      const last = out[out.length - 1];
      if (last && last.label === p) last.rows.push(r);
      else out.push({ label: p, rows: [r] });
    }
    return out;
  });

  const SORTS: { id: string; label: string; sort: SortKey; desc: boolean }[] = [
    { id: 'recent', label: 'plus récentes', sort: 'mtime', desc: true },
    { id: 'old', label: 'plus anciennes', sort: 'mtime', desc: false },
    { id: 'name', label: 'nom', sort: 'name', desc: false },
    { id: 'size', label: 'taille', sort: 'size', desc: true },
  ];
  const sortLabel = $derived(SORTS.find((s) => s.sort === tab.sort && s.desc === tab.desc)?.label ?? 'plus récentes');
  const GROUPS = [
    { id: 'jour', label: 'par jour' },
    { id: 'mois', label: 'par mois' },
    { id: 'aucun', label: 'aucun' },
  ] as const;

  function short(r: Row) {
    const d = new Date(r.mtime * 1000);
    const p = (n: number) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
  }

  async function saveQuery() {
    const s = store.settings;
    if (!s || !tab.savedId) return;
    const next = $state.snapshot(s);
    const item = next.saved.find((x) => x.id === tab.savedId);
    if (item) item.query = tab.query;
    await store.saveSettings(next);
    store.toast('Recherche enregistrée mise à jour');
  }

  function onKey(e: KeyboardEvent) {
    if ((e.target as HTMLElement).tagName === 'INPUT') return;
    const i = rows.findIndex((r) => r.id === current?.id);
    const cols = Math.max(1, Math.floor((galleryW - 32 + 10) / (zoom + 10)));
    const go = (k: number) => {
      const n = rows[Math.max(0, Math.min(rows.length - 1, k))];
      if (n) selId = n.id;
    };
    if (e.key === 'ArrowRight') go(i + 1);
    else if (e.key === 'ArrowLeft') go(i - 1);
    else if (e.key === 'ArrowDown') go(i + cols);
    else if (e.key === 'ArrowUp') go(i - cols);
    else if (e.key === 'Enter' && current) openFile(current.path);
    else return;
    e.preventDefault();
  }
  let galleryW = $state(800);

  $effect(() => {
    store.footer = 'Recherche enregistrée · mise à jour en direct';
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="view" onkeydown={onKey}>
  <main class="main">
    <div class="search-box">
      <Icon name="search" size={18} stroke={2} color="var(--text-2)" />
      <label for="q-cap" class="sr">Requête de la recherche enregistrée</label>
      <input
        id="q-cap"
        class="mono"
        style="font-size: 14px"
        value={tab.query}
        oninput={(e) => store.update(tab.id, { query: e.currentTarget.value })}
        spellcheck="false"
        autocomplete="off"
      />
      {#if isSaved}
        <span class="saved"><Icon name="star" size={13} fill="currentColor" />Enregistrée</span>
      {:else if saved}
        <button type="button" class="btn small" onclick={saveQuery}><Icon name="star" size={14} />Enregistrer</button>
      {/if}
    </div>

    <div class="toolbar">
      <Dropdown label="Grouper" value={GROUPS.find((g) => g.id === group)?.label ?? ''} width={180}>
        {#snippet children(close)}
          {#each GROUPS as g (g.id)}
            <button
              type="button"
              class="menu-item"
              onclick={() => {
                group = g.id;
                close();
              }}><span class="radio" class:on={group === g.id}></span>{g.label}</button
            >
          {/each}
        {/snippet}
      </Dropdown>
      <Dropdown label="Trier" value={sortLabel} width={200}>
        {#snippet children(close)}
          {#each SORTS as s (s.id)}
            <button
              type="button"
              class="menu-item"
              onclick={() => {
                store.update(tab.id, { sort: s.sort, desc: s.desc });
                close();
              }}><span class="radio" class:on={s.sort === tab.sort && s.desc === tab.desc}></span>{s.label}</button
            >
          {/each}
        {/snippet}
      </Dropdown>
      <span style="flex: 1"></span>
      <p class="count"><strong>{plural(rs.total, 'image', 'images')}</strong> · {fmtSize(totalBytes)}</p>
      <div class="zoom">
        <Icon name="size-small" size={14} color="var(--text-3)" />
        <input
          type="range"
          min="130"
          max="260"
          step="10"
          value={zoom}
          aria-label="Taille des vignettes"
          oninput={(e) => store.update(tab.id, { zoom: +e.currentTarget.value })}
        />
        <Icon name="size-large" size={16} color="var(--text-3)" />
      </div>
    </div>

    <div class="body">
      <section class="gallery card" aria-label="Galerie" bind:clientWidth={galleryW}>
        {#if rs.ready && !rows.length}
          <div class="empty">
            <p class="strong">Aucune capture trouvée</p>
            <p>La requête cherche les images situées dans un dossier « Captures ». Modifiez-la ci-dessus si vos captures sont ailleurs.</p>
          </div>
        {/if}
        {#each groups as g, gi (gi)}
          {#if g.label}
            <h2 class="ghead">{g.label} <span>{plural(g.rows.length, 'image', 'images')}</span></h2>
          {/if}
          <div class="grid" style="grid-template-columns: repeat(auto-fill, minmax({zoom}px, 1fr))">
            {#each g.rows as r (r.id)}
              <button
                type="button"
                class="tile"
                class:on={current?.id === r.id}
                aria-pressed={current?.id === r.id}
                onclick={() => (selId = r.id)}
                ondblclick={() => openFile(r.path)}
                oncontextmenu={(e) => {
                  e.preventDefault();
                  selId = r.id;
                  menu = { row: r, x: e.clientX, y: e.clientY };
                }}
              >
                <span class="img"><Thumb row={r} size={zoom > 190 ? 480 : 320} /></span>
                <span class="ellipsis label">{short(r)}</span>
                <span class="meta">{fmtSize(r.size)}</span>
              </button>
            {/each}
          </div>
        {/each}
      </section>

      {#if current}
        <aside class="details card" aria-label="Aperçu">
          <div class="preview"><Thumb row={current} size={640} icon="large" fit="contain" /></div>
          <div class="dbody">
            <div>
              <h2 class="selectable">{current.name}</h2>
              <p class="sub">{typeStyle(current).label}{dims ? ` · ${dims.width} × ${dims.height}` : ''} · {fmtSize(current.size)}</p>
            </div>
            <div class="actions">
              <button type="button" class="btn primary" style="flex: 1" onclick={() => openFile(current.path)}>Ouvrir</button>
              <button type="button" class="btn" onclick={() => copyImage(current.path)}>Copier l'image</button>
              <button type="button" class="btn icon" aria-label="Ouvrir le dossier" onclick={() => reveal(current.path)}><Icon name="folder" /></button>
            </div>
            <div class="sep"></div>
            <dl>
              <dt>Prise le</dt>
              <dd>{fmtDate(current.mtime)}</dd>
              {#if dims}<dt>Dimensions</dt>
                <dd>{dims.width} × {dims.height} px</dd>{/if}
              <dt>Chemin</dt>
              <dd class="mono path selectable">{current.path}</dd>
            </dl>
          </div>
        </aside>
      {/if}
    </div>
  </main>
</div>

{#if menu}
  <FileMenu row={menu.row} x={menu.x} y={menu.y} onclose={() => (menu = null)} />
{/if}

<style>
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
    white-space: nowrap;
  }
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .count {
    margin: 0;
    font-size: 13px;
    color: var(--text-2);
  }
  .count strong {
    color: var(--text);
  }
  .zoom {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .zoom input {
    width: 120px;
    accent-color: var(--accent);
  }
  .radio {
    flex: none;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    border: 1.5px solid var(--checkbox);
  }
  .radio.on {
    border: 5px solid var(--accent);
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
    gap: 12px;
  }
  .gallery {
    flex: 1;
    min-width: 0;
    overflow-y: auto;
    padding: 6px 16px 16px;
  }
  .ghead {
    margin: 12px 0 8px;
    font-size: 13px;
    font-weight: 600;
  }
  .ghead span {
    font-size: 12px;
    font-weight: 400;
    color: var(--text-3);
    margin-left: 4px;
  }
  .grid {
    display: grid;
    gap: 10px;
  }
  .tile {
    padding: 6px;
    border: 2px solid transparent;
    border-radius: 12px;
    background: transparent;
    display: flex;
    flex-direction: column;
    gap: 6px;
    text-align: left;
    cursor: pointer;
    min-width: 0;
  }
  .tile:hover {
    background: var(--hover-2);
  }
  .tile.on {
    border-color: var(--accent);
  }
  .img {
    aspect-ratio: 16 / 10;
    border-radius: 7px;
    overflow: hidden;
    background: var(--surface-3);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .label {
    font-size: 12px;
    font-weight: 500;
  }
  .meta {
    margin-top: -4px;
    font-size: 11px;
    color: var(--text-3);
  }
  .details {
    flex: 0 0 300px;
    min-width: 0;
    overflow: hidden auto;
  }
  .preview {
    height: 190px;
    padding: 16px;
    background: var(--surface-3);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .dbody {
    padding: 16px 18px 18px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    word-break: break-word;
  }
  .sub {
    margin: 4px 0 0;
    font-size: 13px;
    color: var(--text-3);
  }
  .actions {
    display: flex;
    gap: 8px;
  }
  .sep {
    height: 1px;
    background: var(--sep);
  }
  dl {
    margin: 0;
    display: grid;
    grid-template-columns: 84px minmax(0, 1fr);
    row-gap: 9px;
    column-gap: 10px;
    font-size: 13px;
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
  }
  .path {
    font-size: 12px;
    word-break: break-all;
    color: var(--text-4);
  }
  .empty {
    padding: 56px 16px;
    text-align: center;
    color: var(--text-3);
    font-size: 13px;
  }
  .empty p {
    margin: 4px 0;
  }
  .empty .strong {
    color: var(--text);
    font-weight: 600;
  }
</style>
