<script lang="ts">
  // Onglet de recherche : filtres, tri par colonne, liste virtualisée ou grille, volet de détails.
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { SvelteSet } from 'svelte/reactivity';
  import { copyFiles, copyPaths, openFile, openMany, rename, reveal, shellMenu, showProperties, startDrag, trash } from '../actions';
  import { api, type Category, type Row, type Settings, type SortKey } from '../api';
  import { matchKeys, store, type Tab } from '../app.svelte';
  import DetailsPane from '../components/DetailsPane.svelte';
  import Dropdown from '../components/Dropdown.svelte';
  import FileIcon from '../components/FileIcon.svelte';
  import FileMenu from '../components/FileMenu.svelte';
  import Icon from '../components/Icon.svelte';
  import Modal from '../components/Modal.svelte';
  import Thumb from '../components/Thumb.svelte';
  import { TYPE_GROUPS, typeStyle } from '../filetypes';
  import { fmtDate, fmtNum, fmtSize, prettyDir, splitHighlight } from '../format';
  import { ResultSet } from '../results.svelte';
  import { ALL_COLS, cellText, COLUMNS, DEFAULT_COLS, gridTemplate, minWidth, normalizeCols, type ColId, type ColState } from '../columns';
  import { save as saveDialog } from '@tauri-apps/plugin-dialog';

  let { tab }: { tab: Tab } = $props();

  // La vue est recréée pour chaque onglet : l'identifiant initial suffit.
  // svelte-ignore state_referenced_locally
  const rs = new ResultSet(tab.id);
  let sel = $state(0);
  let input: HTMLInputElement;
  let scroller = $state<HTMLDivElement>();
  let scrollTop = $state(0);
  let viewH = $state(600);
  let viewW = $state(800);
  let menu = $state<{ row: Row; rows?: Row[]; x: number; y: number } | null>(null);
  /** Sélection multiple (indices) ; vide = seulement l'élément sous le curseur `sel`. */
  const selected = new SvelteSet<number>();
  let anchor = 0;
  let renaming = $state<Row | null>(null);
  let saving = $state(false);

  const rowH = $derived(store.settings?.appearance.density === 'compact' ? 36 : 52);

  // ---------- Recherche ----------
  let debounceT: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const params = {
      query: tab.query,
      filters: $state.snapshot(tab.filters),
      sort: tab.sort,
      desc: tab.desc,
    };
    void store.indexVersion;
    clearTimeout(debounceT);
    debounceT = setTimeout(
      async () => {
        const keepSel = rs.ready;
        if (await rs.run(params)) {
          if (!keepSel) sel = 0;
          sel = Math.min(sel, Math.max(0, rs.total - 1));
        }
      },
      rs.delay(params, 35),
    );
    return () => clearTimeout(debounceT);
  });

  // Nouvelle requête : retour en haut de la liste.
  let lastKey = '';
  $effect(() => {
    const key = JSON.stringify([tab.query, tab.filters, tab.sort, tab.desc]);
    if (key !== lastKey) {
      lastKey = key;
      sel = 0;
      anchor = 0;
      selected.clear();
      setVirt(0);
    }
  });

  $effect(() => {
    const onFocus = () => {
      input?.focus();
      input?.select();
    };
    window.addEventListener('findwren:focus-search', onFocus);
    // Arrivée depuis le nouvel onglet : on garde le curseur en fin de saisie.
    input?.focus();
    input?.setSelectionRange(input.value.length, input.value.length);
    return () => window.removeEventListener('findwren:focus-search', onFocus);
  });

  const current = $derived((void rs.version, rs.row(sel)));

  // ---------- Virtualisation ----------
  const gridCols = $derived(Math.max(1, Math.floor((viewW - 28 + 12) / (150 + 12))));
  const gridRowH = 176;
  // Une page web ne peut pas dépasser ~33 millions de pixels de haut : au-delà de quelques
  // centaines de milliers de résultats, la zone de défilement est plafonnée et la position réelle
  // (« logique », `virt`) est mise à l'échelle. Les lignes sont placées par rapport à l'écran.
  const MAX_PX = 10_000_000;
  const fullH = $derived(tab.view === 'grid' ? Math.ceil(rs.total / gridCols) * gridRowH + 28 : rs.total * rowH);
  const physH = $derived(Math.min(fullH, MAX_PX));
  /** En-tête des colonnes (liste), au-dessus des lignes dans la zone de défilement. */
  const headH = $derived(tab.view === 'grid' ? 0 : 38);
  const scale = $derived(fullH > physH && physH + headH > viewH ? (fullH + headH - viewH) / (physH + headH - viewH) : 1);
  /** Position de défilement logique (en pixels de la liste complète). */
  let virt = $state(0);
  /** Décalage à retirer des positions logiques pour obtenir des positions dans la zone réelle. */
  const shift = $derived(virt - scrollTop);

  function setVirt(v: number) {
    virt = Math.max(0, Math.min(v, Math.max(0, fullH + headH - viewH)));
    if (scroller) {
      scroller.scrollTop = virt / scale;
      scrollTop = scroller.scrollTop;
    }
  }

  function onScroll(e: Event) {
    const st = (e.currentTarget as HTMLElement).scrollTop;
    scrollTop = st;
    // Défilement venu de la barre (et non de `setVirt`) : la position logique suit.
    if (scale === 1 || Math.abs(st - virt / scale) > 1) virt = st * scale;
  }

  /** Le focus va à la liste et non à la ligne cliquée : une ligne qui sort de l'écran est retirée
   *  de la page, et le clavier (flèches, Début, Fin) ne répondrait plus. */
  function keepFocus(e: FocusEvent) {
    if ((e.target as HTMLElement).matches?.('.row, .cell')) scroller?.focus({ preventScroll: true });
  }

  /** Molette : avec une zone mise à l'échelle, on avance d'autant de pixels logiques. */
  function onWheel(e: WheelEvent) {
    if (scale === 1 || e.ctrlKey) return;
    e.preventDefault();
    const unit = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? viewH : 1;
    setVirt(virt + e.deltaY * unit);
  }

  const range = $derived.by(() => {
    if (tab.view === 'grid') {
      const first = Math.max(0, Math.floor(virt / gridRowH) - 1);
      const last = Math.ceil((virt + viewH) / gridRowH) + 1;
      return { start: first * gridCols, end: Math.min(rs.total, last * gridCols) };
    }
    const start = Math.max(0, Math.floor(virt / rowH) - 8);
    const end = Math.min(rs.total, Math.ceil((virt + viewH) / rowH) + 8);
    return { start, end };
  });
  const indices = $derived(Array.from({ length: Math.max(0, range.end - range.start) }, (_, k) => range.start + k));

  function ensureVisible(i: number) {
    if (!scroller) return;
    const grid = tab.view === 'grid';
    const h = grid ? gridRowH : rowH;
    const top = grid ? Math.floor(i / gridCols) * gridRowH : i * rowH;
    const bottomPad = grid ? 0 : 38;
    if (top < virt) setVirt(top);
    else if (top + h > virt + viewH - bottomPad) setVirt(top + h - viewH + bottomPad);
  }

  // ---------- Sélection ----------
  const isOn = (i: number) => (selected.size ? selected.has(i) : i === sel);

  /** Indices sélectionnés (au moins l'élément sous le curseur). */
  function selIndices(): number[] {
    if (selected.size) return [...selected].sort((a, b) => a - b);
    return rs.total ? [sel] : [];
  }

  /** Lignes sélectionnées (chargées au besoin). */
  async function selRows(): Promise<Row[]> {
    return rs.collect(selIndices());
  }

  function selectRange(a: number, b: number, add: boolean) {
    if (!add) selected.clear();
    const [lo, hi] = a < b ? [a, b] : [b, a];
    // Garde-fou : au-delà, la sélection reste possible mais par Ctrl+A.
    for (let i = lo; i <= Math.min(hi, lo + 200_000); i++) selected.add(i);
  }

  /** Clic : seul, Ctrl+clic (ajoute/retire), Maj+clic (plage depuis l'ancre). */
  function onRowClick(e: MouseEvent, i: number) {
    if (e.shiftKey) {
      selectRange(anchor, i, e.ctrlKey);
    } else if (e.ctrlKey) {
      if (!selected.size) selected.add(sel);
      if (selected.has(i)) selected.delete(i);
      else selected.add(i);
      anchor = i;
    } else {
      selected.clear();
      anchor = i;
    }
    sel = i;
  }

  function move(delta: number, extend = false) {
    if (!rs.total) return;
    sel = Math.max(0, Math.min(rs.total - 1, sel + delta));
    if (extend) selectRange(anchor, sel, false);
    else {
      selected.clear();
      anchor = sel;
    }
    ensureVisible(sel);
  }

  // ---------- Glisser vers l'Explorateur ----------
  let press: { x: number; y: number; i: number } | null = null;

  function onPress(e: MouseEvent, i: number) {
    if (e.button !== 0 || e.shiftKey || e.ctrlKey) return;
    press = { x: e.clientX, y: e.clientY, i };
  }

  $effect(() => {
    const onMoveDoc = async (e: MouseEvent) => {
      if (!press || !(e.buttons & 1)) {
        press = null;
        return;
      }
      if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < 6) return;
      const i = press.i;
      press = null;
      // Glisser un élément hors de la sélection le sélectionne seul.
      if (!isOn(i)) {
        selected.clear();
        sel = anchor = i;
      }
      const rows = await selRows();
      startDrag(rows.map((r) => r.path));
    };
    const onUp = () => (press = null);
    document.addEventListener('mousemove', onMoveDoc);
    document.addEventListener('mouseup', onUp);
    return () => {
      document.removeEventListener('mousemove', onMoveDoc);
      document.removeEventListener('mouseup', onUp);
    };
  });

  // ---------- Clavier ----------
  function shortcut(action: string, e: KeyboardEvent) {
    const s = store.settings?.shortcuts.find((x) => x.action === action);
    return s ? matchKeys(e, s.keys) : false;
  }

  async function onKey(e: KeyboardEvent) {
    const step = tab.view === 'grid' ? gridCols : 1;
    const inText = e.target === input && !!tab.query;
    const page = Math.max(1, Math.floor(viewH / (tab.view === 'grid' ? gridRowH : rowH))) * step;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      move(step, e.shiftKey);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      move(-step, e.shiftKey);
    } else if (e.key === 'PageDown') {
      e.preventDefault();
      move(page, e.shiftKey);
    } else if (e.key === 'PageUp') {
      e.preventDefault();
      move(-page, e.shiftKey);
    } else if ((e.key === 'Home' || e.key === 'End') && e.target !== input) {
      e.preventDefault();
      move(e.key === 'Home' ? -rs.total : rs.total, e.shiftKey);
    } else if (tab.view === 'grid' && e.key === 'ArrowRight' && e.target !== input) {
      move(1, e.shiftKey);
    } else if (tab.view === 'grid' && e.key === 'ArrowLeft' && e.target !== input) {
      move(-1, e.shiftKey);
    } else if (e.ctrlKey && !e.shiftKey && !e.altKey && e.code === 'KeyA' && e.target !== input) {
      e.preventDefault();
      selectRange(0, rs.total - 1, false);
    } else if (e.key === 'Escape' && selected.size) {
      selected.clear();
    } else if (shortcut('reveal', e)) {
      e.preventDefault();
      if (current) reveal(current.path);
    } else if (e.key === 'Enter' && e.altKey && current) {
      // Alt+Entrée : propriétés, comme dans l'Explorateur.
      e.preventDefault();
      showProperties(current.path);
    } else if (e.key === 'Enter' && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      openMany((await selRows()).map((r) => r.path));
    } else if (shortcut('copyPath', e)) {
      e.preventDefault();
      copyPaths((await selRows()).map((r) => r.path));
    } else if (e.ctrlKey && !e.shiftKey && !e.altKey && (e.code === 'KeyC' || e.code === 'KeyX') && !inText && window.getSelection()?.isCollapsed !== false) {
      // Ctrl+C / Ctrl+X : les fichiers eux-mêmes, à coller dans l'Explorateur.
      e.preventDefault();
      copyFiles((await selRows()).map((r) => r.path), e.code === 'KeyX');
    } else if (shortcut('toggleDetails', e)) {
      e.preventDefault();
      store.update(tab.id, { details: !tab.details });
    } else if ((e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) && current) {
      // Touche Menu ou Maj+F10 : menu contextuel de la sélection.
      e.preventDefault();
      const el = scroller?.querySelector('.row.cur, .cell.cur')?.getBoundingClientRect();
      menu = { row: current, rows: await selRows(), x: el ? el.left + 40 : 200, y: el ? el.bottom : 200 };
    } else if (e.key === 'F2' && current && !current.managed && selIndices().length === 1) {
      e.preventDefault();
      renaming = current;
    } else if (e.key === 'Delete' && current && (e.target !== input || !tab.query)) {
      e.preventDefault();
      const rows = (await selRows()).filter((r) => !r.managed);
      // Maj+Suppr : suppression définitive, comme dans l'Explorateur.
      const done = await trash(
        rows.map((r) => r.path),
        rows.reduce((n, r) => n + (r.is_dir ? 0 : r.size), 0) || undefined,
        { permanent: e.shiftKey },
      );
      if (done.length) selected.clear();
    }
  }

  // ---------- Filtres ----------
  const typeLabel = $derived.by(() => {
    const groups = TYPE_GROUPS.filter((g) => g.cats.every((c) => tab.filters.types.includes(c)));
    if (!groups.length) return 'Tous';
    return groups.length === 1 ? groups[0].label : `${groups.length} types`;
  });

  function toggleGroup(cats: Category[]) {
    const on = cats.every((c) => tab.filters.types.includes(c));
    const types = on ? tab.filters.types.filter((t) => !cats.includes(t)) : [...new Set([...tab.filters.types, ...cats])];
    store.update(tab.id, { filters: { ...tab.filters, types } });
  }

  const SIZES = [
    { id: null, label: 'Toutes' },
    { id: 'vide', label: 'Vide (0 o)' },
    { id: 'minuscule', label: 'Minuscule (< 16 Ko)' },
    { id: 'petite', label: 'Petite (16 Ko – 1 Mo)' },
    { id: 'moyenne', label: 'Moyenne (1 – 128 Mo)' },
    { id: 'grande', label: 'Grande (128 Mo – 1 Go)' },
    { id: 'enorme', label: 'Énorme (1 – 4 Go)' },
    { id: 'gigantesque', label: 'Gigantesque (> 4 Go)' },
  ];
  const DATES = [
    { id: null, label: 'Toujours' },
    { id: 'aujourdhui', label: "Aujourd'hui" },
    { id: 'hier', label: 'Hier' },
    { id: 'semaine', label: '7 derniers jours' },
    { id: 'mois', label: '30 derniers jours' },
    { id: 'cetteannee', label: 'Cette année' },
  ];
  const sizeLabel = $derived(SIZES.find((s) => s.id === tab.filters.size)?.label.split(' (')[0] ?? 'Toutes');
  const dateLabel = $derived(DATES.find((s) => s.id === tab.filters.modified)?.label ?? 'Toujours');
  const withinLabel = $derived(
    tab.filters.within ? (store.volumes.find((v) => v.key === tab.filters.within)?.label ?? tab.filters.within) : 'Partout',
  );

  async function pickFolder(close: () => void) {
    close();
    const dir = await openDialog({ directory: true, title: 'Chercher dans…' });
    if (dir && !Array.isArray(dir)) store.update(tab.id, { filters: { ...tab.filters, within: dir } });
  }

  function typeCount(cats: Category[]) {
    return cats.reduce((n, c) => n + (rs.counts[c] ?? 0), 0);
  }

  // ---------- Tri ----------
  function sortBy(k: SortKey) {
    if (tab.sort === k) store.update(tab.id, { desc: !tab.desc });
    else store.update(tab.id, { sort: k, desc: k === 'size' || k === 'mtime' || k === 'ctime' });
  }

  // ---------- Colonnes ----------
  let cols = $state<ColState[]>(normalizeCols(store.settings?.ui?.columns));
  const template = $derived(gridTemplate(cols));
  let colMenu = $state<{ x: number; y: number } | null>(null);
  let dragCol = $state<ColId | null>(null);

  function saveCols(next: ColState[]) {
    cols = next;
    const s = store.settings;
    if (!s) return;
    const n = $state.snapshot(s) as Settings;
    n.ui = { ...(n.ui ?? {}), columns: $state.snapshot(next) };
    store.saveSettings(n);
  }

  function toggleCol(id: ColId) {
    if (id === 'name') return;
    saveCols(cols.some((c) => c.id === id) ? cols.filter((c) => c.id !== id) : [...cols, { id, width: COLUMNS[id].width }]);
  }

  /** Redimensionnement à la souris (poignée au bord droit de l'en-tête). */
  function startResize(e: PointerEvent, id: ColId) {
    e.preventDefault();
    e.stopPropagation();
    const start = e.clientX;
    const w0 = cols.find((c) => c.id === id)?.width ?? COLUMNS[id].width;
    const onMove = (ev: PointerEvent) => {
      const w = Math.max(COLUMNS[id].min, Math.round(w0 + ev.clientX - start));
      cols = cols.map((c) => (c.id === id ? { ...c, width: w } : c));
    };
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      saveCols(cols);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  }

  function dropCol(target: ColId) {
    if (!dragCol || dragCol === target) return;
    const next = cols.filter((c) => c.id !== dragCol);
    const at = next.findIndex((c) => c.id === target);
    next.splice(at, 0, cols.find((c) => c.id === dragCol)!);
    dragCol = null;
    saveCols(next);
  }

  $effect(() => {
    if (!colMenu) return;
    const close = (e: Event) => {
      if (e instanceof MouseEvent && (e.target as HTMLElement).closest('.colmenu')) return;
      if (e instanceof KeyboardEvent && e.key !== 'Escape') return;
      colMenu = null;
    };
    setTimeout(() => document.addEventListener('mousedown', close));
    document.addEventListener('keydown', close);
    return () => {
      document.removeEventListener('mousedown', close);
      document.removeEventListener('keydown', close);
    };
  });

  // ---------- Export ----------
  async function exportResults() {
    const many = selected.size > 1;
    const dest = await saveDialog({
      title: many ? 'Exporter la sélection' : 'Exporter les résultats',
      defaultPath: 'findwren-resultats.csv',
      filters: [
        { name: 'CSV (Excel)', extensions: ['csv'] },
        { name: 'Liste de chemins', extensions: ['txt'] },
        { name: 'Liste de fichiers Everything', extensions: ['efu'] },
      ],
    });
    if (!dest) return;
    try {
      const paths = many ? (await selRows()).map((r) => r.path) : null;
      const n = await api.exportResults(tab.id, paths, dest);
      store.toast(`${fmtNum(n)} élément${n > 1 ? 's' : ''} exporté${n > 1 ? 's' : ''}`);
    } catch (e) {
      store.toast(String(e), 'error');
    }
  }

  async function onContext(e: MouseEvent, i: number, r: Row | undefined) {
    if (!r) return;
    e.preventDefault();
    // Clic droit hors de la sélection : l'élément seul.
    if (!isOn(i)) {
      selected.clear();
      anchor = i;
    }
    sel = i;
    const rows = await selRows();
    // Maj+clic droit : directement le menu de l'Explorateur.
    if (e.shiftKey) shellMenu(rows.map((x) => x.path));
    else menu = { row: r, rows, x: e.clientX, y: e.clientY };
  }

  async function saveSearch(label: string) {
    saving = false;
    const s = store.settings;
    if (!s || !label.trim()) return;
    const next = $state.snapshot(s);
    next.saved.push({ id: `s${Date.now().toString(36)}`, label: label.trim(), query: tab.query, view: 'search' });
    await store.saveSettings(next);
    store.toast('Recherche enregistrée');
  }

  // Indexation en cours : les résultats sont encore partiels.
  const indexing = $derived.by(() => {
    const st = store.status;
    if (!st || st.state === 'ready') return '';
    if (st.state === 'loading') return "Chargement de l'index… les résultats arrivent dans un instant.";
    const v = st.volumes.find((x) => x.state === 'indexing');
    const what = v ? `${v.label} : ${fmtNum(v.progress)} éléments lus` : 'en cours';
    return `Indexation en cours (${what}) : les résultats sont encore incomplets.`;
  });

  // Taille totale de la sélection (calculée sur les lignes chargées, par lots).
  let selBytes = $state<number | null>(null);
  $effect(() => {
    const n = selected.size;
    void rs.version;
    if (n < 2) {
      selBytes = null;
      return;
    }
    let stale = false;
    const t = setTimeout(async () => {
      const rows = n <= 20_000 ? await selRows() : [];
      if (!stale) selBytes = n <= 20_000 ? rows.reduce((s, r) => s + (r.is_dir ? 0 : r.size), 0) : null;
    }, 120);
    return () => {
      stale = true;
      clearTimeout(t);
    };
  });

  const footerMsg = $derived(
    selected.size > 1
      ? `${fmtNum(selected.size)} éléments sélectionnés${selBytes !== null ? ` · ${fmtSize(selBytes)}` : ''}`
      : current
        ? `1 élément sélectionné · ${current.is_dir ? 'dossier' : fmtSize(current.size)}`
        : 'Aucune sélection',
  );

  $effect(() => {
    store.footer = footerMsg;
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="view" onkeydown={onKey}>
  <main class="main">
    <div class="search-box">
      <Icon name="search" size={18} stroke={2} color="var(--text-2)" />
      <label for="q-{tab.id}" class="sr">Rechercher</label>
      <input
        id="q-{tab.id}"
        bind:this={input}
        type="search"
        value={tab.query}
        oninput={(e) => store.update(tab.id, { query: e.currentTarget.value })}
        onkeydown={(e) => {
          if (e.key === 'Enter' && tab.query.trim()) api.recentQueryAdd(tab.query).catch(() => {});
        }}
        placeholder="Nom de fichier, extension, chemin…"
        autocomplete="off"
        spellcheck="false"
      />
      {#if store.keyLabel('focusSearch')}<kbd>{store.keyLabel('focusSearch', ' ')}</kbd>{/if}
      <button type="button" class="ghost save" disabled={!tab.query.trim()} onclick={() => (saving = true)}>
        <Icon name="star" size={15} />Enregistrer
      </button>
    </div>

    <div class="toolbar">
      <Dropdown icon="file" label="Type" value={typeLabel} active={tab.filters.types.length > 0}>
        {#snippet children(close)}
          {#each TYPE_GROUPS as g (g.id)}
            {@const on = g.cats.every((c) => tab.filters.types.includes(c))}
            <button type="button" class="menu-item" role="menuitemcheckbox" aria-checked={on} onclick={() => toggleGroup(g.cats)}>
              <span class="check" class:on>{#if on}<Icon name="check" size={11} stroke={3.4} color="#fff" />{/if}</span>
              {g.label}<span class="count">{fmtNum(typeCount(g.cats))}</span>
            </button>
          {/each}
          <div class="menu-sep"></div>
          <button
            type="button"
            class="menu-item"
            style="color: var(--accent); font-weight: 500"
            onclick={() => {
              store.update(tab.id, { filters: { ...tab.filters, types: [] } });
              close();
            }}>Réinitialiser</button
          >
        {/snippet}
      </Dropdown>
      <Dropdown icon="bars" label="Taille" value={sizeLabel} active={!!tab.filters.size} width={240}>
        {#snippet children(close)}
          {#each SIZES as s (s.id)}
            <button
              type="button"
              class="menu-item"
              role="menuitemradio"
              aria-checked={tab.filters.size === s.id}
              onclick={() => {
                store.update(tab.id, { filters: { ...tab.filters, size: s.id } });
                close();
              }}
            >
              <span class="radio" class:on={tab.filters.size === s.id}></span>{s.label}
            </button>
          {/each}
        {/snippet}
      </Dropdown>
      <Dropdown icon="calendar" label="Modifié" value={dateLabel} active={!!tab.filters.modified} width={220}>
        {#snippet children(close)}
          {#each DATES as d (d.id)}
            <button
              type="button"
              class="menu-item"
              role="menuitemradio"
              aria-checked={tab.filters.modified === d.id}
              onclick={() => {
                store.update(tab.id, { filters: { ...tab.filters, modified: d.id } });
                close();
              }}
            >
              <span class="radio" class:on={tab.filters.modified === d.id}></span>{d.label}
            </button>
          {/each}
        {/snippet}
      </Dropdown>
      <Dropdown icon="folder" label="Dans" value={withinLabel} active={!!tab.filters.within} width={260}>
        {#snippet children(close)}
          <button
            type="button"
            class="menu-item"
            onclick={() => {
              store.update(tab.id, { filters: { ...tab.filters, within: null } });
              close();
            }}><span class="radio" class:on={!tab.filters.within}></span>Partout</button
          >
          {#each store.volumes as v (v.key)}
            <button
              type="button"
              class="menu-item"
              onclick={() => {
                store.update(tab.id, { filters: { ...tab.filters, within: v.key } });
                close();
              }}><span class="radio" class:on={tab.filters.within === v.key}></span><span class="ellipsis">{v.label}</span></button
            >
          {/each}
          <div class="menu-sep"></div>
          <button type="button" class="menu-item" onclick={() => pickFolder(close)}><Icon name="folder" size={15} />Choisir un dossier…</button>
        {/snippet}
      </Dropdown>
      <span style="flex: 1"></span>
      <p class="count">
        <strong>{fmtNum(rs.total)} {rs.total > 1 ? 'résultats' : 'résultat'}</strong> · {rs.elapsed < 1 ? '< 1' : Math.round(rs.elapsed)} ms
      </p>
      <div class="seg" role="group" aria-label="Affichage">
        <button type="button" aria-pressed={tab.view === 'list'} aria-label="Liste" onclick={() => store.update(tab.id, { view: 'list' })}>
          <Icon name="list" size={15} stroke={2} />
        </button>
        <button type="button" aria-pressed={tab.view === 'grid'} aria-label="Grille" onclick={() => store.update(tab.id, { view: 'grid' })}>
          <Icon name="grid" size={15} stroke={2} />
        </button>
      </div>
      <button type="button" class="det-btn" aria-label="Exporter" title="Exporter les résultats (ou la sélection)" onclick={exportResults}>
        <Icon name="export" />
      </button>
      <button
        type="button"
        class="det-btn"
        class:on={tab.details}
        aria-pressed={tab.details}
        aria-label="Volet de détails"
        title="Volet de détails ({store.keyLabel('toggleDetails', '+')})"
        onclick={() => store.update(tab.id, { details: !tab.details })}
      >
        <Icon name="panel" />
      </button>
    </div>

    <div class="body">
      <section class="results card" aria-label="Résultats">
        {#if indexing}
          <div class="banner" role="status">
            <Icon name="refresh" size={15} />
            <span>{indexing}</span>
          </div>
        {/if}
        {#if rs.error}
          <div class="empty" role="alert">
            <p class="strong">La recherche a échoué</p>
            <p class="mono">{rs.error}</p>
            <button type="button" class="btn" onclick={() => store.indexVersion++}>Réessayer</button>
          </div>
        {:else if rs.contentUnavailable}
          <div class="empty">
            <p class="strong">Recherche dans le contenu désactivée</p>
            <p>Activez « Indexer le contenu des documents » dans les paramètres pour chercher dans le texte des fichiers.</p>
            <button type="button" class="btn" onclick={() => store.open('settings', { section: 'index' })}>Ouvrir les paramètres</button>
          </div>
        {:else if rs.ready && rs.total === 0}
          <div class="empty">
            {#if store.status && store.status.state !== 'ready'}
              <p class="strong">Aucun fichier trouvé pour l'instant</p>
              <p>L'index est en cours de construction : les résultats apparaîtront au fur et à mesure.</p>
            {:else}
              <p class="strong">Aucun fichier ne correspond</p>
              <p>Essayez un autre nom ou retirez un filtre.</p>
            {/if}
          </div>
        {:else if tab.view === 'list'}
          <div class="scroll" role="listbox" aria-label="Résultats" tabindex="-1" onfocusin={keepFocus} bind:this={scroller} bind:clientHeight={viewH} bind:clientWidth={viewW} onscroll={onScroll} onwheel={onWheel}>
            <div class="inner" style="min-width: {minWidth(cols)}px">
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div
                class="head"
                style="grid-template-columns: {template}"
                oncontextmenu={(e) => {
                  e.preventDefault();
                  colMenu = { x: e.clientX, y: e.clientY };
                }}
              >
                {#each cols as c (c.id)}
                  {@const d = COLUMNS[c.id]}
                  <div
                    class="hcell"
                    class:dragover={dragCol && dragCol !== c.id}
                    role="columnheader"
                    tabindex="-1"
                    draggable="true"
                    ondragstart={(e) => {
                      dragCol = c.id;
                      e.dataTransfer?.setData('text/plain', c.id);
                    }}
                    ondragover={(e) => dragCol && e.preventDefault()}
                    ondrop={(e) => {
                      e.preventDefault();
                      dropCol(c.id);
                    }}
                    ondragend={() => (dragCol = null)}
                  >
                    <button type="button" class:sorted={tab.sort === d.sort} style="justify-content: {d.right ? 'flex-end' : 'flex-start'}" onclick={() => sortBy(d.sort)}>
                      {d.label}<span class="arrow">{tab.sort === d.sort ? (tab.desc ? '↓' : '↑') : ''}</span>
                    </button>
                    {#if c.id !== 'name'}
                      <!-- svelte-ignore a11y_no_static_element_interactions -->
                      <span class="grip" title="Largeur de la colonne" onpointerdown={(e) => startResize(e, c.id)}></span>
                    {/if}
                  </div>
                {/each}
              </div>
              <div style="height: {physH}px; position: relative">
                {#each indices as i (i)}
                  {@const r = (void rs.version, rs.row(i))}
                  <!-- svelte-ignore a11y_click_events_have_key_events -->
                  <div
                    class="row"
                    class:on={isOn(i)}
                    class:cur={i === sel}
                    style="top: {i * rowH - shift}px; height: {rowH}px; grid-template-columns: {template}"
                    role="option"
                    tabindex="-1"
                    aria-selected={isOn(i)}
                    onclick={(e) => onRowClick(e, i)}
                    onmousedown={(e) => onPress(e, i)}
                    ondblclick={() => r && openFile(r.path)}
                    oncontextmenu={(e) => onContext(e, i, r)}
                  >
                    {#if r}
                      {@const [pre, hit, post] = splitHighlight(r.name, r.hl)}
                      {#each cols as c (c.id)}
                        {#if c.id === 'name'}
                          <span class="name">
                            <FileIcon row={r} />
                            <span class="name-txt">
                              <span class="ellipsis n">{pre}{#if hit}<mark>{hit}</mark>{/if}{post}</span>
                              {#if rowH > 40 && !cols.some((x) => x.id === 'type')}<span class="t">{typeStyle(r).label}</span>{/if}
                            </span>
                          </span>
                        {:else if c.id === 'path'}
                          <span class="ellipsis dir" title={r.dir}>{cellText(r, 'path')}</span>
                        {:else if c.id === 'size'}
                          <span class="mono size">{cellText(r, 'size')}</span>
                        {:else}
                          <span class="ellipsis dir" class:mono={c.id === 'attrs' || c.id === 'ext'}>{cellText(r, c.id)}</span>
                        {/if}
                      {/each}
                    {:else}
                      <span class="ph"></span>
                    {/if}
                  </div>
                {/each}
              </div>
            </div>
          </div>
        {:else}
          <div class="scroll" role="listbox" aria-label="Résultats" tabindex="-1" onfocusin={keepFocus} bind:this={scroller} bind:clientHeight={viewH} bind:clientWidth={viewW} onscroll={onScroll} onwheel={onWheel}>
            <div style="height: {physH}px; position: relative">
              {#each indices as i (i)}
                {@const r = (void rs.version, rs.row(i))}
                {@const col = i % gridCols}
                {@const line = Math.floor(i / gridCols)}
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <div
                  class="cell"
                  class:on={isOn(i)}
                  class:cur={i === sel}
                  role="option"
                  tabindex="-1"
                  aria-selected={isOn(i)}
                  onmousedown={(e) => onPress(e, i)}
                  style="top: {14 + line * gridRowH - shift}px; left: calc(14px + {col} * ((100% - 28px - {(gridCols - 1) * 12}px) / {gridCols} + 12px)); width: calc((100% - 28px - {(gridCols - 1) * 12}px) / {gridCols})"
                  onclick={(e) => onRowClick(e, i)}
                  ondblclick={() => r && openFile(r.path)}
                  oncontextmenu={(e) => onContext(e, i, r)}
                >
                  {#if r}
                    <span class="thumb" style="background: {typeStyle(r).soft}"><Thumb row={r} size={256} /></span>
                    <span class="ellipsis cname">{r.name}</span>
                    <span class="cmeta">{r.is_dir ? 'Dossier' : fmtSize(r.size)} · {fmtDate(r.mtime, false)}</span>
                  {/if}
                </div>
              {/each}
            </div>
          </div>
        {/if}
      </section>

      {#if tab.details && selected.size > 1}
        <aside class="card multi" aria-label="Sélection">
          <Icon name="copy" size={28} color="var(--accent)" />
          <strong>{fmtNum(selected.size)} éléments sélectionnés</strong>
          <span>{selBytes !== null ? fmtSize(selBytes) : 'Taille en cours de calcul…'}</span>
          <div class="mbtns">
            <button type="button" class="btn" onclick={async () => openMany((await selRows()).map((r) => r.path))}>Ouvrir</button>
            <button type="button" class="btn" onclick={async () => copyFiles((await selRows()).map((r) => r.path))}>Copier</button>
            <button
              type="button"
              class="btn"
              onclick={async (e) => {
                const rows = await selRows();
                if (current) menu = { row: current, rows, x: e.clientX - 260, y: e.clientY + 12 };
              }}>Plus…</button
            >
          </div>
          <p class="hint">Glissez la sélection vers l'Explorateur ou un e-mail pour la copier.</p>
        </aside>
      {:else if tab.details && current}
        <DetailsPane row={current} onmore={(e) => (menu = { row: current!, x: e.clientX - 260, y: e.clientY + 12 })} />
      {/if}
    </div>
  </main>
</div>

{#if colMenu}
  <div class="menu colmenu" role="menu" style="left: {Math.min(colMenu.x, innerWidth - 230)}px; top: {Math.min(colMenu.y, innerHeight - 340)}px">
    <p class="cm-head">Colonnes affichées</p>
    {#each ALL_COLS as id (id)}
      {@const on = cols.some((c) => c.id === id)}
      <button type="button" class="menu-item" role="menuitemcheckbox" aria-checked={on} disabled={id === 'name'} onclick={() => toggleCol(id)}>
        <span class="check" class:on>{#if on}<Icon name="check" size={11} stroke={3.4} color="#fff" />{/if}</span>{COLUMNS[id].label}
      </button>
    {/each}
    <div class="menu-sep"></div>
    <button
      type="button"
      class="menu-item"
      onclick={() => {
        saveCols(DEFAULT_COLS.map((c) => ({ ...c })));
        colMenu = null;
      }}>Rétablir les colonnes par défaut</button
    >
  </div>
{/if}
{#if menu}
  <FileMenu row={menu.row} rows={menu.rows} x={menu.x} y={menu.y} onclose={() => (menu = null)} onrename={(r) => (renaming = r)} ontrashed={() => selected.clear()} />
{/if}
{#if renaming}
  {@const r = renaming}
  <Modal
    title="Renommer"
    value={r.name}
    confirm="Renommer"
    onclose={() => (renaming = null)}
    onsubmit={async (v) => {
      renaming = null;
      if (v && v !== r.name) await rename(r, v);
    }}
  />
{/if}
{#if saving}
  <Modal title="Nom de la recherche enregistrée" value={tab.query} confirm="Enregistrer" onclose={() => (saving = false)} onsubmit={saveSearch} />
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
  .save {
    height: 34px;
    padding: 0 10px;
    color: var(--text-4);
    font-size: 13px;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .save:disabled {
    opacity: 0.45;
    cursor: default;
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
    white-space: nowrap;
  }
  .count strong {
    color: var(--text);
    font-weight: 600;
  }
  .det-btn {
    width: 36px;
    height: 34px;
    border: 1px solid var(--border-strong);
    border-radius: 10px;
    background: var(--surface);
    color: var(--text-4);
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }
  .det-btn.on {
    background: var(--accent-soft);
    color: var(--accent-strong);
  }
  .check {
    flex: none;
    width: 16px;
    height: 16px;
    border-radius: 4px;
    border: 1.5px solid var(--checkbox);
    background: var(--surface);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .check.on {
    border-color: var(--accent);
    background: var(--accent);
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
  .results {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow: auto;
    outline: none;
  }
  .colmenu {
    position: fixed;
    z-index: 80;
    width: 220px;
  }
  .cm-head {
    margin: 0;
    padding: 6px 12px 4px;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-3);
  }
  .hcell {
    position: relative;
    min-width: 0;
    display: flex;
  }
  .hcell > button {
    flex: 1;
    min-width: 0;
  }
  .hcell.dragover {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .grip {
    position: absolute;
    right: -9px;
    top: 8px;
    bottom: 8px;
    width: 6px;
    cursor: col-resize;
    border-right: 1px solid var(--border);
  }
  .grip:hover {
    border-right: 2px solid var(--accent);
  }
  .head {
    position: sticky;
    top: 0;
    z-index: 2;
    display: grid;
    gap: 14px;
    padding: 0 16px;
    border-bottom: 1px solid var(--border);
    background: var(--surface-2);
  }
  .head button {
    height: 38px;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--text-3);
    font-size: 12px;
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 4px;
    cursor: pointer;
  }
  .head button.sorted {
    color: var(--text);
  }
  .arrow {
    color: var(--accent);
  }
  .row {
    position: absolute;
    left: 0;
    right: 0;
    display: grid;
    gap: 14px;
    align-items: center;
    padding: 0 16px;
    border-bottom: 1px solid var(--sep);
    font-size: 13px;
    cursor: default;
    user-select: none;
  }
  .row:hover {
    background: var(--row-hover);
  }
  .row.on {
    background: var(--accent-soft);
  }
  .row.cur {
    box-shadow: inset 3px 0 0 var(--accent);
  }
  .multi {
    flex: 0 0 300px;
    padding: 24px 20px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    text-align: center;
    font-size: 13px;
    color: var(--text-3);
  }
  .multi strong {
    color: var(--text);
    font-size: 15px;
  }
  .mbtns {
    display: flex;
    gap: 6px;
    margin-top: 8px;
  }
  .multi .hint {
    margin: 10px 0 0;
    font-size: 12px;
  }
  .name {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }
  .name-txt {
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .n {
    font-weight: 500;
    font-size: 14px;
  }
  .t {
    font-size: 12px;
    color: var(--text-3);
  }
  .dir {
    color: var(--text-2);
    white-space: nowrap;
  }
  .size {
    text-align: right;
    font-size: 12px;
    color: var(--text-4);
  }
  .ph {
    grid-column: 1 / -1;
    height: 12px;
    width: 40%;
    border-radius: 6px;
    background: var(--sep);
  }
  .cell {
    position: absolute;
    height: 164px;
    padding: 10px;
    border: 1.5px solid var(--border);
    border-radius: 12px;
    background: var(--surface);
    display: flex;
    flex-direction: column;
    gap: 8px;
    cursor: default;
    user-select: none;
  }
  .cell:hover {
    background: var(--surface-2);
  }
  .cell.on {
    border-color: var(--accent);
  }
  .thumb {
    height: 96px;
    border-radius: 8px;
    overflow: hidden;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .cname {
    font-size: 13px;
    font-weight: 500;
  }
  .cmeta {
    margin-top: -4px;
    font-size: 12px;
    color: var(--text-3);
  }
  .banner {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 14px;
    border-bottom: 1px solid var(--border);
    background: var(--accent-soft);
    color: var(--accent-strong);
    font-size: 12.5px;
  }
  .empty {
    padding: 56px 16px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    text-align: center;
    color: var(--text-3);
    font-size: 13px;
  }
  .empty p {
    margin: 0;
  }
  .empty .strong {
    color: var(--text);
    font-weight: 600;
    font-size: 14px;
  }
</style>
