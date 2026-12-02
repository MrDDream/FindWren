<script lang="ts">
  // Nouvel onglet : grande barre de recherche, filtres rapides, recherches récentes, astuces.
  import { api, type Category } from '../api';
  import { emptyFilters, prettyKeys, store, type Tab } from '../app.svelte';
  import Icon from '../components/Icon.svelte';
  import { fmtRelative } from '../format';

  let { tab }: { tab: Tab } = $props();
  let q = $state('');
  let input: HTMLInputElement;

  $effect(() => {
    input?.focus();
    const onFocus = () => input?.focus();
    window.addEventListener('findwren:focus-search', onFocus);
    return () => window.removeEventListener('findwren:focus-search', onFocus);
  });

  const launcherKeys = $derived(prettyKeys(store.settings?.shortcuts.find((s) => s.action === 'launcher')?.keys ?? 'Alt+Space').join(' + '));
  const recents = $derived(store.settings?.recent_queries.slice(0, 6) ?? []);

  function go(query: string) {
    store.openSearch(query);
  }

  // Taper dans le champ bascule directement sur l'onglet de recherche (résultats pendant la frappe).
  function onInput(v: string) {
    q = v;
    if (v.trim()) store.update(tab.id, { kind: 'search', query: v, sort: 'mtime', desc: true });
  }

  const QUICK: { label: string; icon: string; bg: string; fg: string; types?: Category[]; modified?: string; grid?: boolean }[] = [
    { label: 'Documents', icon: 'doc', bg: '#FDECEC', fg: '#C0262D', types: ['doc'] },
    { label: 'Images', icon: 'image', bg: '#F3EBFD', fg: '#7E22CE', types: ['img'], grid: true },
    { label: 'Vidéos', icon: 'video', bg: '#FCEAF3', fg: '#BE185D', types: ['video'] },
    { label: 'Musique', icon: 'music', bg: '#E3F5F2', fg: '#0F766E', types: ['audio'] },
    { label: 'Archives', icon: 'archive', bg: '#FFF0E6', fg: '#B4400A', types: ['arc'] },
    { label: 'Applications', icon: 'app', bg: '#EAF0FF', fg: '#2B57D9', types: ['app'] },
    { label: 'Dossiers', icon: 'folder', bg: '#FDF4E1', fg: '#9A5306', types: ['dir'] },
    { label: "Modifiés aujourd'hui", icon: 'today', bg: '#EFF1F4', fg: '#4B5563', modified: 'aujourdhui' },
  ];

  function quick(f: (typeof QUICK)[number]) {
    store.openSearch('', false, {
      filters: { ...emptyFilters(), types: f.types ?? [], modified: f.modified ?? null },
      view: f.grid ? 'grid' : 'list',
      sort: 'mtime',
      desc: true,
    });
  }

  const TIPS = [
    { code: 'ext:pdf;docx', text: 'Limiter à certaines extensions' },
    { code: 'taille:>500mo', text: 'Filtrer par taille (ko, mo, go)' },
    { code: 'modif:semaine', text: 'aujourdhui, hier, semaine, mois, annee' },
    { code: 'dans:D:\\Archives', text: 'Chercher dans un dossier précis' },
    { code: '"rapport final"', text: 'Expression exacte' },
    { code: '*.iso  !brouillon', text: 'Jokers et exclusion' },
    { code: 'contenu:"budget"', text: 'Dans le texte des documents' },
    { code: 'facture | devis', text: 'L\'un ou l\'autre (groupes : <a b> | c)' },
    { code: 'regex:^IMG_\\d+', text: 'Expression régulière (ou /motif/)' },
    { code: 'casse:Rapport  mot:test', text: 'Respecter les majuscules, mot entier' },
    { code: 'attrib:H', text: 'Attributs : H caché, S système, D dossier' },
  ];

  $effect(() => {
    store.footer = '';
  });
</script>

<div class="view">
  <main class="home">
    <h1>Que cherchez-vous ?</h1>
    <form
      class="big-search"
      onsubmit={(e) => {
        e.preventDefault();
        go(q);
      }}
    >
      <Icon name="search" size={20} stroke={2} color="var(--text-2)" />
      <label for="q-home-{tab.id}" class="sr">Rechercher</label>
      <input
        id="q-home-{tab.id}"
        bind:this={input}
        type="search"
        value={q}
        oninput={(e) => onInput(e.currentTarget.value)}
        placeholder="Nom de fichier, extension, chemin…"
        autocomplete="off"
        spellcheck="false"
      />
      <button type="submit" class="go">Rechercher<kbd>Entrée</kbd></button>
    </form>
    <p class="help">
      {#if q.trim()}
        Entrée pour chercher « {q.trim()} » sur tous les volumes
      {:else}
        Les résultats s'affichent pendant la frappe. Astuce : {launcherKeys} ouvre la recherche rapide depuis n'importe où.
      {/if}
    </p>

    <section aria-labelledby="qf-title" class="quick">
      <h2 id="qf-title" class="section-title">Filtres rapides</h2>
      <div class="qgrid">
        {#each QUICK as f (f.label)}
          <button type="button" class="qcard" onclick={() => quick(f)}>
            <span class="qi" style="background: {f.bg}; color: {f.fg}"><Icon name={f.icon} size={18} /></span>
            {f.label}
          </button>
        {/each}
      </div>
    </section>

    <div class="cards">
      <section class="card recents" aria-labelledby="rec-title">
        <header>
          <h2 id="rec-title">Recherches récentes</h2>
          {#if recents.length}
            <button
              type="button"
              class="link-btn"
              style="font-size: 12px"
              onclick={async () => {
                await api.recentQueriesClear();
                if (store.settings) store.settings.recent_queries = [];
              }}>Effacer</button
            >
          {/if}
        </header>
        {#each recents as r (r.query)}
          <button type="button" class="recent" onclick={() => go(r.query)}>
            <Icon name="clock" size={16} color="var(--text-3)" />
            <span class="mono ellipsis" style="flex: 1">{r.query}</span>
            <span class="when">{fmtRelative(r.at)}</span>
          </button>
        {:else}
          <p class="none">Vos dernières recherches apparaîtront ici.</p>
        {/each}
      </section>
      <section class="card tips" aria-labelledby="tips-title">
        <header><h2 id="tips-title">Astuces de recherche</h2></header>
        <ul>
          {#each TIPS as t (t.code)}
            <li><code>{t.code}</code><span>{t.text}</span></li>
          {/each}
        </ul>
      </section>
    </div>
  </main>
</div>

<style>
  .view {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .home {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 56px 28px 32px;
    display: flex;
    flex-direction: column;
    gap: 22px;
    align-items: center;
  }
  .home > * {
    /* Sans cela, quand la page dépasse la hauteur de la fenêtre, la colonne flexible écrase ses
       blocs (barre de recherche aplatie, bouton qui déborde) au lieu de faire défiler. */
    flex-shrink: 0;
    width: 100%;
    max-width: 760px;
  }
  h1 {
    margin: 0;
    text-align: center;
    font-size: 28px;
    font-weight: 700;
    letter-spacing: -0.02em;
  }
  .big-search {
    display: flex;
    align-items: center;
    gap: 12px;
    height: 58px;
    padding: 0 8px 0 20px;
    border: 1px solid var(--border-strong);
    border-radius: 16px;
    background: var(--surface);
    box-shadow: 0 4px 16px rgba(18, 21, 26, 0.06);
  }
  .big-search:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 4px var(--focus-ring);
  }
  .big-search input {
    flex: 1;
    min-width: 0;
    height: 100%;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 17px;
  }
  .go {
    height: 42px;
    padding: 0 10px 0 16px;
    border: 0;
    border-radius: 11px;
    background: var(--accent);
    color: var(--on-accent);
    font-weight: 600;
    font-size: 14px;
    display: flex;
    align-items: center;
    gap: 10px;
    cursor: pointer;
  }
  .go kbd {
    background: var(--accent-kbd);
    color: var(--on-accent);
    font-size: 10px;
  }
  .help {
    margin: -10px 0 0;
    text-align: center;
    font-size: 13px;
    color: var(--text-2);
  }
  .quick {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .qgrid {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 10px;
  }
  .qcard {
    padding: 14px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--surface);
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 13px;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
  }
  .qcard:hover {
    background: var(--surface-2);
    border-color: var(--accent-border);
  }
  .qi {
    flex: none;
    width: 34px;
    height: 34px;
    border-radius: 9px;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  :global([data-theme='dark']) .qi {
    filter: brightness(0.35) saturate(1.4);
  }
  .cards {
    display: flex;
    flex-wrap: wrap;
    gap: 14px;
    align-items: flex-start;
  }
  .card header {
    display: flex;
    align-items: center;
    padding: 14px 16px 8px;
  }
  .card h2 {
    flex: 1;
    margin: 0;
    font-size: 14px;
    font-weight: 600;
  }
  .recents {
    flex: 3 1 320px;
    padding-bottom: 8px;
  }
  .recent {
    width: 100%;
    height: 40px;
    padding: 0 16px;
    border: 0;
    background: transparent;
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 13px;
    cursor: pointer;
    text-align: left;
  }
  .recent:hover {
    background: var(--row-hover);
  }
  .when {
    font-size: 12px;
    color: var(--text-3);
    white-space: nowrap;
  }
  .none {
    margin: 0;
    padding: 6px 16px 10px;
    font-size: 13px;
    color: var(--text-3);
  }
  .tips {
    flex: 2 1 240px;
  }
  ul {
    margin: 0;
    padding: 0 16px 14px;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  li {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 12px;
    color: var(--text-2);
  }
  code {
    align-self: flex-start;
    padding: 1px 6px;
    border-radius: 5px;
    background: var(--accent-soft);
    color: var(--accent-strong);
    font-family: var(--mono);
    font-size: 12px;
  }
</style>
