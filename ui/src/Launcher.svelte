<script lang="ts">
  // Lanceur rapide (Alt + Espace) : recherche instantanée depuis n'importe quelle application.
  import { writeText } from '@tauri-apps/plugin-clipboard-manager';
  import { api, on, type Row, type Settings } from './lib/api';
  import { emptyFilters } from './lib/app.svelte';
  import FileIcon from './lib/components/FileIcon.svelte';
  import Icon from './lib/components/Icon.svelte';
  import Logo from './lib/components/Logo.svelte';
  import Thumb from './lib/components/Thumb.svelte';
  import { ACCENTS, typeStyle } from './lib/filetypes';
  import { fmtDate, fmtSize, prettyDir, splitHighlight } from './lib/format';

  type Scope = 'all' | 'files' | 'dirs' | 'recent';
  const SCOPES: { id: Scope; label: string; key: string }[] = [
    { id: 'all', label: 'Tout', key: 'Alt 1' },
    { id: 'files', label: 'Fichiers', key: 'Alt 2' },
    { id: 'dirs', label: 'Dossiers', key: 'Alt 3' },
    { id: 'recent', label: 'Récents', key: 'Alt 4' },
  ];

  interface Item {
    kind: 'file' | 'action';
    row?: Row;
    title: string;
    sub: string;
    help?: string;
    run?: () => void;
  }

  let q = $state('');
  let scope = $state<Scope>('all');
  let sel = $state(0);
  let results = $state<Row[]>([]);
  let recents = $state<Row[]>([]);
  let input: HTMLInputElement;
  let gen = 0;
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);
  let contentEnabled = $state(false);
  let noticeT: ReturnType<typeof setTimeout> | undefined;

  function flash(msg: string) {
    notice = msg;
    clearTimeout(noticeT);
    noticeT = setTimeout(() => (notice = null), 1800);
  }

  function loadSettings() {
    api
      .settingsGet()
      .then((s) => {
        applyAppearance(s.appearance);
        contentEnabled = s.options.index_content;
      })
      .catch(() => {});
  }

  function applyAppearance(a: Settings['appearance']) {
    const dark = a.theme === 'dark' || (a.theme === 'system' && matchMedia('(prefers-color-scheme: dark)').matches);
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
    const acc = ACCENTS[a.accent] ?? ACCENTS[0];
    document.documentElement.style.setProperty('--accent', dark ? acc.dark : acc.light);
  }

  async function loadRecents() {
    recents = await api.recentFiles().catch(() => []);
  }

  $effect(() => {
    loadSettings();
    loadRecents();
    const subs = [
      on<Settings['appearance']>('appearance', applyAppearance),
      on('launcher-open', () => {
        sel = 0;
        error = null;
        loadSettings();
        loadRecents();
        input?.focus();
        input?.select();
      }),
    ];
    input?.focus();
    return () => subs.forEach((p) => p.then((f) => f()));
  });

  // Recherche à chaque frappe ou changement de portée.
  $effect(() => {
    const query = q.trim();
    const sc = scope;
    const g = ++gen;
    if (!query || sc === 'recent') {
      results = [];
      return;
    }
    const filters = { ...emptyFilters(), kind: sc === 'files' ? 'files' : sc === 'dirs' ? 'dirs' : null };
    const t = setTimeout(async () => {
      try {
        const r = await api.search({ tab: 'launcher', query, filters, sort: 'relevance', desc: false });
        if (g !== gen || r.cancelled) return;
        if (r.error) throw new Error(r.error);
        const rows = await api.rows('launcher', 0, 24);
        if (g === gen) {
          results = rows;
          error = null;
          sel = 0;
        }
      } catch (e) {
        if (g === gen) {
          results = [];
          error = e instanceof Error ? e.message : String(e);
        }
      }
    }, 20);
    return () => clearTimeout(t);
  });

  const groups = $derived.by(() => {
    const query = q.trim();
    const out: { title: string; big?: boolean; items: Item[] }[] = [];
    const asItem = (r: Row): Item => ({ kind: 'file', row: r, title: r.name, sub: prettyDir(r.dir) });
    if (scope === 'recent' || !query) {
      const list = recents.filter((r) => !query || r.name.toLowerCase().includes(query.toLowerCase())).slice(0, 8);
      if (list.length) out.push({ title: scope === 'recent' ? 'Ouverts récemment' : 'Récents', items: list.map(asItem) });
    } else if (scope === 'all') {
      const [best, ...rest] = results;
      if (best) out.push({ title: 'Meilleur résultat', big: true, items: [asItem(best)] });
      const files = rest.filter((r) => !r.is_dir).slice(0, 4);
      const dirs = rest.filter((r) => r.is_dir).slice(0, 2);
      if (files.length) out.push({ title: 'Fichiers', items: files.map(asItem) });
      if (dirs.length) out.push({ title: 'Dossiers', items: dirs.map(asItem) });
    } else {
      const list = results.slice(0, 8);
      if (list.length) out.push({ title: scope === 'files' ? 'Fichiers' : 'Dossiers', items: list.map(asItem) });
    }
    if (query) {
      out.push({
        title: 'Actions',
        items: [
          ...(contentEnabled
            ? [
                {
                  kind: 'action' as const,
                  title: `Chercher « ${query} » dans le contenu`,
                  sub: 'Recherche plein texte (PDF, Word, Markdown)',
                  help: 'Lance une recherche dans le texte des documents indexés. Plus lente que la recherche par nom.',
                  run: () => openMain(`contenu:"${query.replace(/"/g, '')}"`),
                },
              ]
            : []),
          {
            kind: 'action',
            title: 'Ouvrir les résultats dans FindWren',
            sub: 'Filtres, tri et volet de détails',
            help: 'Ouvre un nouvel onglet dans la fenêtre complète avec cette recherche.',
            run: () => openMain(query),
          },
        ],
      });
    }
    return out;
  });

  const flat = $derived(groups.flatMap((g) => g.items));
  const current = $derived(flat[Math.min(sel, flat.length - 1)]);

  function hide() {
    api.launcherHide();
  }

  function openMain(query: string) {
    api.showMain(query);
    hide();
  }

  async function activate(it: Item | undefined, revealIt = false) {
    if (!it) return;
    if (it.kind === 'action') return it.run?.();
    if (!it.row) return;
    try {
      if (revealIt) await api.reveal(it.row.path);
      else await api.open(it.row.path);
      hide();
    } catch (e) {
      error = `Ouverture impossible : ${e instanceof Error ? e.message : String(e)}`;
    }
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      if (q) q = '';
      else hide();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      sel = Math.min(flat.length - 1, sel + 1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      sel = Math.max(0, sel - 1);
    } else if (e.key === 'Tab' && document.activeElement === input) {
      // Depuis le champ de saisie, Tab change de portée ; ailleurs il garde son rôle habituel.
      e.preventDefault();
      const i = SCOPES.findIndex((s) => s.id === scope);
      scope = SCOPES[(i + (e.shiftKey ? SCOPES.length - 1 : 1)) % SCOPES.length].id;
      sel = 0;
    } else if (e.altKey && /^(Digit|Numpad)[1-4]$/.test(e.code)) {
      // Position de la touche : Alt+1 fonctionne aussi en AZERTY (où la touche produit « & »).
      e.preventDefault();
      scope = SCOPES[+e.code.slice(-1) - 1].id;
      sel = 0;
    } else if (e.key === 'Enter') {
      e.preventDefault();
      activate(current, e.ctrlKey);
    } else if (e.ctrlKey && e.shiftKey && e.code === 'KeyC') {
      e.preventDefault();
      copy(current?.row);
    }
  }

  async function copy(r: Row | undefined) {
    if (!r) return;
    try {
      await writeText(r.path);
      flash('Chemin copié');
    } catch (e) {
      error = String(e);
    }
  }

  function indexOf(it: Item) {
    return flat.indexOf(it);
  }
</script>

<svelte:window onkeydown={onKey} oncontextmenu={(e) => e.preventDefault()} />

<div class="launcher" role="dialog" aria-label="Recherche rapide">
  <div class="input-row">
    <Logo size={28} />
    <label for="lq" class="sr">Rechercher</label>
    <input id="lq" bind:this={input} bind:value={q} placeholder="Rechercher un fichier, un dossier…" autocomplete="off" spellcheck="false" />
    <kbd>Échap</kbd>
  </div>
  <div class="scopes" role="tablist" aria-label="Portée">
    {#each SCOPES as s (s.id)}
      <button
        type="button"
        role="tab"
        aria-selected={scope === s.id}
        class:on={scope === s.id}
        onclick={() => {
          scope = s.id;
          sel = 0;
          input.focus();
        }}>{s.label}<span class="k">{s.key}</span></button
      >
    {/each}
  </div>

  {#if error}
    <p class="lerr" role="alert">{error}</p>
  {/if}
  <div class="body">
    <div class="results">
      {#each groups as g (g.title)}
        <h2 class="section-title">{g.title}</h2>
        {#each g.items as it (it.title + (it.row?.id ?? ''))}
          {@const i = indexOf(it)}
          <button
            type="button"
            class="item"
            class:on={i === sel}
            class:big={g.big}
            onmouseenter={() => (sel = i)}
            onclick={() => activate(it)}
          >
            {#if it.kind === 'action'}
              <span class="act"><Icon name="external" size={16} color="var(--accent)" /></span>
            {:else if it.row}
              <FileIcon row={it.row} />
            {/if}
            <span class="txt">
              {#if it.row && it.row.hl}
                {@const [a, b, c] = splitHighlight(it.row.name, it.row.hl)}
                <span class="ellipsis t">{a}<mark>{b}</mark>{c}</span>
              {:else}
                <span class="ellipsis t">{it.title}</span>
              {/if}
              <span class="ellipsis s">{it.sub}</span>
            </span>
            {#if i === sel}
              <kbd class="enter">Entrée</kbd>
            {:else if it.row}
              <span class="d">{fmtDate(it.row.mtime, false)}</span>
            {/if}
          </button>
        {/each}
      {:else}
        <p class="none">{q.trim() ? `Aucun résultat pour « ${q.trim()} ».` : 'Tapez quelques lettres pour chercher sur tous les volumes.'}</p>
      {/each}
    </div>

    <aside class="preview">
      {#if current?.row}
        {@const r = current.row}
        <div class="pv" style="background: {typeStyle(r).soft}">{#key r.path}<Thumb row={r} size={256} icon="large" fit="contain" />{/key}</div>
        <strong class="pn">{r.name}</strong>
        {#if r.is_dir}
          <span class="mono pp">{r.path}</span>
          <span class="ps">Entrée ouvre le dossier dans l'Explorateur.</span>
        {:else}
          <span class="ps">{fmtSize(r.size)} · modifié {fmtDate(r.mtime).replace(/^./, (c) => c.toLowerCase())}</span>
          <span class="mono pp">{r.path}</span>
        {/if}
        <div class="pbtns">
          <button type="button" onclick={() => activate(current)}>Ouvrir<kbd>Entrée</kbd></button>
          <button type="button" onclick={() => activate(current, true)}>Ouvrir l'emplacement<kbd>Ctrl Entrée</kbd></button>
          <button type="button" onclick={() => copy(r)}>Copier le chemin<kbd>Ctrl Maj C</kbd></button>
        </div>
      {:else if current}
        <strong class="pn">{current.title}</strong>
        <span class="ps">{current.help}</span>
      {/if}
    </aside>
  </div>

  <footer>
    <span><kbd>↑↓</kbd> naviguer</span>
    <span><kbd>Tab</kbd> changer de portée</span>
    <span><kbd>Ctrl Entrée</kbd> ouvrir le dossier</span>
    <span style="flex: 1"></span>
    {#if notice}<span class="notice" role="status">{notice}</span>{/if}
    <button type="button" class="link-btn full" onclick={() => openMain(q.trim())}>Ouvrir dans la fenêtre complète ↗</button>
  </footer>
</div>

<style>
  .lerr {
    margin: 0;
    padding: 8px 18px;
    background: var(--danger-soft, rgba(217, 45, 32, 0.08));
    color: var(--danger-text);
    font-size: 12.5px;
  }
  .notice {
    color: var(--accent-strong);
    font-weight: 500;
  }
  :global(html),
  :global(body) {
    background: transparent;
  }
  .launcher {
    margin: 10px;
    height: calc(100vh - 20px);
    border-radius: 18px;
    background: var(--surface);
    box-shadow:
      0 12px 40px rgba(18, 21, 26, 0.28),
      0 0 0 1px rgba(18, 21, 26, 0.08);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .input-row {
    flex: none;
    height: 64px;
    padding: 0 18px;
    display: flex;
    align-items: center;
    gap: 14px;
  }
  .input-row input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 20px;
  }
  .scopes {
    flex: none;
    padding: 0 18px 12px;
    display: flex;
    gap: 6px;
  }
  .scopes button {
    height: 30px;
    padding: 0 12px;
    border: 1px solid var(--border-strong);
    border-radius: 999px;
    background: transparent;
    color: var(--text-4);
    font-size: 12px;
    font-weight: 500;
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
  }
  .scopes button:hover {
    background: var(--hover-2);
  }
  .scopes button.on {
    background: var(--text);
    border-color: var(--text);
    color: var(--surface);
  }
  .k {
    font-family: var(--mono);
    font-size: 10px;
    color: var(--text-5);
  }
  .scopes button.on .k {
    color: var(--border-strong);
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
    border-top: 1px solid var(--sep);
  }
  .results {
    flex: 1 1 420px;
    min-width: 0;
    overflow-y: auto;
    padding: 6px 8px 10px;
  }
  .results h2 {
    padding: 10px 12px 4px;
  }
  .item {
    width: 100%;
    height: 48px;
    padding: 6px 12px;
    border: 0;
    border-radius: 10px;
    background: transparent;
    display: flex;
    align-items: center;
    gap: 12px;
    text-align: left;
    cursor: pointer;
  }
  .item.big {
    height: 60px;
  }
  .item.big .t {
    font-size: 16px;
  }
  .item.on {
    background: var(--accent-soft);
  }
  .act {
    flex: none;
    width: 30px;
    height: 30px;
    border-radius: 8px;
    background: var(--accent-soft);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .txt {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .t {
    font-size: 14px;
    font-weight: 500;
  }
  .s {
    font-size: 12px;
    color: var(--text-3);
  }
  .d {
    font-size: 12px;
    color: var(--text-3);
    white-space: nowrap;
  }
  .enter {
    background: var(--surface);
    border: 1px solid var(--accent-border);
    color: var(--accent-strong);
  }
  .none {
    margin: 0;
    padding: 40px 16px;
    text-align: center;
    color: var(--text-3);
  }
  .preview {
    flex: 0 0 280px;
    padding: 18px;
    border-left: 1px solid var(--sep);
    background: var(--surface-2);
    display: flex;
    flex-direction: column;
    gap: 6px;
    overflow-y: auto;
  }
  .pv {
    height: 120px;
    overflow: hidden;
    border-radius: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    margin-bottom: 8px;
  }
  .pn {
    font-size: 15px;
    font-weight: 600;
    word-break: break-word;
  }
  .ps {
    font-size: 12px;
    color: var(--text-3);
  }
  .pp {
    font-size: 11px;
    color: var(--text-4);
    word-break: break-all;
  }
  .pbtns {
    margin-top: 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .pbtns button {
    height: 36px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: 9px;
    background: var(--surface);
    font-size: 13px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    cursor: pointer;
  }
  .pbtns button:hover {
    background: var(--hover-2);
  }
  footer {
    flex: none;
    min-height: 42px;
    padding: 0 18px;
    border-top: 1px solid var(--sep);
    background: var(--surface-2);
    display: flex;
    align-items: center;
    gap: 16px;
    font-size: 12px;
    color: var(--text-3);
  }
  .full {
    font-size: 12px;
    font-weight: 600;
  }
</style>
