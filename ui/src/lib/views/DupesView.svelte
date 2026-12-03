<script lang="ts">
  // Onglet « Doublons » : groupes de copies, sélection automatique, corbeille ou déplacement.
  import { moveTo, reveal, trash } from '../actions';
  import { api, on, type DupesSnapshot, type DupGroup } from '../api';
  import { matchesSaved, store, updateSaved, type Tab } from '../app.svelte';
  import FileIcon from '../components/FileIcon.svelte';
  import Icon from '../components/Icon.svelte';
  import WithinPicker from '../components/WithinPicker.svelte';
  import { fmtDate, fmtNum, fmtSize, plural } from '../format';

  // Les doublons sont partagés par toute l'application ; l'onglet ne garde que le dossier cible.
  let { tab }: { tab: Tab } = $props();

  let snap = $state<DupesSnapshot | null>(null);
  /** Tous les groupes trouvés, et ceux affichés (au moins une copie dans le dossier cible). */
  let allGroups = $state<DupGroup[]>([]);
  let groups = $state<DupGroup[]>([]);
  /** Clé « groupe-copie » → cochée (à supprimer). */
  let checked = $state<Record<string, boolean>>({});
  let mode = $state<'hash' | 'name'>('hash');

  async function refresh(full: boolean) {
    const s = await api.dupesState();
    snap = s;
    mode = s.mode;
    if (full) {
      allGroups = s.groups;
      applyTarget();
    }
  }

  /** La copie est-elle dans le dossier cible (disque, partage ou dossier) ? */
  function inTarget(path: string, target: string): boolean {
    const p = path.toLowerCase().replaceAll('/', '\\');
    const t = target.toLowerCase().replaceAll('/', '\\').replace(/\\+$/, '');
    return p === t || p.startsWith(t + '\\');
  }

  /** Filtre les groupes selon le dossier cible et refait la présélection. */
  function applyTarget() {
    const t = tab.filters?.within;
    groups = t ? allGroups.filter((g) => g.copies.some((c) => inTarget(c.path, t))) : allGroups;
    // En mode « Nom et taille », rien ne prouve que les fichiers sont identiques : aucune
    // présélection, l'utilisateur coche lui-même.
    checked = mode === 'hash' ? autoSel('old') : {};
  }

  const saved = $derived(store.settings?.saved.find((s) => s.id === tab.savedId));
  const targetSaved = $derived(!saved || matchesSaved(saved, tab));

  let lastTarget: string | null | undefined = undefined;
  $effect(() => {
    const t = tab.filters?.within ?? null;
    if (lastTarget !== undefined && t !== lastTarget) applyTarget();
    lastTarget = t;
  });

  $effect(() => {
    refresh(true);
    const un = on<DupesSnapshot>('dupes', (s) => {
      const finished = snap?.running && !s.running;
      snap = { ...s, groups: [] };
      if (finished) refresh(true);
    });
    return () => {
      un.then((f) => f());
    };
  });

  function autoSel(keep: 'old' | 'new' | 'none'): Record<string, boolean> {
    const out: Record<string, boolean> = {};
    if (keep === 'none') return out;
    groups.forEach((g, gi) => {
      let k = 0;
      g.copies.forEach((c, ci) => {
        const best = g.copies[k];
        if (keep === 'old' ? c.mtime < best.mtime : c.mtime > best.mtime) k = ci;
      });
      g.copies.forEach((_, ci) => {
        if (ci !== k) out[`${gi}-${ci}`] = true;
      });
    });
    return out;
  }

  function toggle(gi: number, ci: number) {
    const key = `${gi}-${ci}`;
    const next = { ...checked, [key]: !checked[key] };
    // Garde-fou : au moins une copie conservée par groupe.
    const g = groups[gi];
    if (g.copies.every((_, k) => next[`${gi}-${k}`])) {
      store.toast('Au moins une copie de chaque fichier est conservée.', 'error');
      return;
    }
    checked = next;
  }

  const stats = $derived({
    groups: groups.length,
    extra: groups.reduce((n, g) => n + g.copies.length - 1, 0),
    wasted: groups.reduce((n, g) => n + g.size * (g.copies.length - 1), 0),
  });

  const selection = $derived.by(() => {
    const paths: string[] = [];
    let bytes = 0;
    groups.forEach((g, gi) =>
      g.copies.forEach((c, ci) => {
        if (checked[`${gi}-${ci}`]) {
          paths.push(c.path);
          bytes += g.size;
        }
      }),
    );
    return { paths, bytes };
  });

  function removeDone(done: string[]) {
    if (!done.length) return;
    const set = new Set(done);
    const prune = (l: DupGroup[]) =>
      l.map((g) => ({ ...g, copies: g.copies.filter((c) => !set.has(c.path)) })).filter((g) => g.copies.length > 1);
    allGroups = prune(allGroups);
    groups = prune(groups);
    checked = {};
  }

  async function doTrash() {
    removeDone(await trash(selection.paths, selection.bytes));
  }
  async function doMove() {
    removeDone(await moveTo(selection.paths));
  }

  function start(m: 'hash' | 'name') {
    mode = m;
    allGroups = [];
    groups = [];
    checked = {};
    api.dupesStart(m);
  }

  const progressPct = $derived(snap && snap.total ? Math.round((snap.done / snap.total) * 100) : 0);

  $effect(() => {
    store.footer = mode === 'hash' ? 'Comparaison par empreinte du contenu : fiable, calculée en arrière-plan' : 'Comparaison rapide par nom et taille : à vérifier avant suppression';
  });
</script>

<div class="view">
  <main class="main">
    <div class="stats">
      <div class="card stat"><span>Groupes de doublons</span><strong>{fmtNum(stats.groups)}</strong></div>
      <div class="card stat"><span>Copies en trop</span><strong>{fmtNum(stats.extra)}</strong></div>
      <div class="card stat"><span>Espace récupérable</span><strong style="color: var(--ok-strong)">{fmtSize(stats.wasted)}</strong></div>
    </div>

    <div class="toolbar">
      <span class="lbl">Comparer par</span>
      <div class="seg" role="group" aria-label="Méthode de comparaison">
        <button type="button" aria-pressed={mode === 'hash'} onclick={() => start('hash')}>Contenu (empreinte)</button>
        <button type="button" aria-pressed={mode === 'name'} onclick={() => start('name')}>Nom et taille</button>
      </div>
      {#if snap?.running}
        <button type="button" class="btn small" onclick={() => api.dupesCancel()}>Arrêter</button>
      {:else}
        <button type="button" class="btn small" onclick={() => start(mode)}><Icon name="refresh" size={15} />Relancer</button>
      {/if}
      <WithinPicker value={tab.filters?.within} onchange={(w) => store.update(tab.id, { filters: { ...tab.filters, within: w } })} />
      {#if !targetSaved}
        <button type="button" class="btn small" title="Retenir ce dossier dans la recherche enregistrée" onclick={() => updateSaved(tab)}
          ><Icon name="star" size={14} />Enregistrer</button
        >
      {/if}
      <span style="flex: 1"></span>
      <span class="auto">
        <span class="lbl">Sélection auto :</span>
        <button type="button" class="pill" onclick={() => (checked = autoSel('old'))}>Garder le plus ancien</button>
        <button type="button" class="pill" onclick={() => (checked = autoSel('new'))}>Garder le plus récent</button>
        <button type="button" class="pill" onclick={() => (checked = {})}>Tout désélectionner</button>
      </span>
    </div>

    {#if snap?.running}
      <div class="card progress">
        <span class="ptitle">
          {#if snap.paused}
            <Icon name="pause" size={15} />Analyse en pause : l'ordinateur est sur batterie
          {:else}
            Analyse des fichiers de même taille… {fmtNum(snap.done)} / {fmtNum(snap.total)}
          {/if}
        </span>
        <span class="pbar"><span style="width: {progressPct}%"></span></span>
      </div>
    {/if}

    <div class="groups">
      {#each groups as g, gi (gi + g.name + g.size)}
        <section class="card group">
          <header>
            <FileIcon row={{ ext: g.ext, cat: 'other', is_dir: false }} />
            <div class="gt">
              <h2 class="ellipsis">{g.name}</h2>
              <span>{g.copies.length} copies identiques · {fmtSize(g.size)} chacune</span>
            </div>
            <span class="gain">{fmtSize(g.size * (g.copies.length - 1))} récupérables</span>
          </header>
          {#each g.copies as c, ci (c.path)}
            {@const on = !!checked[`${gi}-${ci}`]}
            <div class="copy" class:on>
              <button type="button" role="checkbox" aria-checked={on} aria-label="Sélectionner {c.path}" class="cb" onclick={() => toggle(gi, ci)}>
                <span class="box" class:on>{#if on}<Icon name="check" size={12} stroke={3.4} color="#fff" />{/if}</span>
              </button>
              <button type="button" class="mono path ellipsis" title="Afficher dans l'Explorateur" ondblclick={() => reveal(c.path)} onclick={() => toggle(gi, ci)}>{c.path}</button>
              <span class="date">{fmtDate(c.mtime, false)}</span>
              <span class="tag" class:del={on}>{on ? 'À supprimer' : 'Conservé'}</span>
            </div>
          {/each}
        </section>
      {:else}
        {#if !snap?.running}
          <div class="card empty">
            {#if snap?.finishedAt}
              <p class="strong">Aucun doublon trouvé</p>
              <p>Chaque fichier analysé est unique.</p>
            {:else}
              <p class="strong">Recherche de doublons</p>
              <p>L'analyse compare d'abord les tailles, puis le contenu des fichiers candidats.</p>
              <button type="button" class="btn primary" onclick={() => start(mode)}>Lancer l'analyse</button>
            {/if}
          </div>
        {/if}
      {/each}

      {#if groups.length}
        <div class="bar">
          <span class="ellipsis" style="flex: 1">
            <strong>{plural(selection.paths.length, 'fichier sélectionné', 'fichiers sélectionnés')}</strong>
            <span class="freed"> · {fmtSize(selection.bytes)} libérés</span>
          </span>
          <button type="button" class="btn outline" disabled={!selection.paths.length} onclick={doMove}><Icon name="move" />Déplacer vers…</button>
          <button type="button" class="btn danger-fill" disabled={!selection.paths.length} onclick={doTrash}><Icon name="trash" />Mettre à la corbeille</button>
        </div>
      {/if}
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
  .main {
    flex: 1;
    min-height: 0;
    padding: 16px 20px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    overflow-y: auto;
  }
  .stats {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 12px;
  }
  .stat {
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .stat span {
    font-size: 12px;
    color: var(--text-3);
  }
  .stat strong {
    font-size: 24px;
    font-weight: 700;
    letter-spacing: -0.02em;
  }
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .lbl {
    font-size: 13px;
    color: var(--text-2);
  }
  .progress {
    padding: 12px 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    font-size: 13px;
  }
  .ptitle {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .pbar {
    height: 6px;
    border-radius: 3px;
    background: var(--sep);
    overflow: hidden;
  }
  .pbar span {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width 0.25s;
  }
  .groups {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .group {
    overflow: hidden;
  }
  header {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 16px;
    background: var(--surface-2);
    border-bottom: 1px solid var(--sep);
  }
  .gt {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .gt h2 {
    margin: 0;
    font-size: 14px;
    font-weight: 600;
  }
  .gt span {
    font-size: 12px;
    color: var(--text-3);
  }
  .gain {
    padding: 3px 10px;
    border-radius: 999px;
    background: var(--ok-soft);
    color: var(--ok-text);
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
  }
  .copy {
    display: grid;
    grid-template-columns: 28px minmax(0, 1fr) 100px 110px;
    align-items: center;
    gap: 8px;
    min-height: 40px;
    padding: 0 16px 0 10px;
    border-bottom: 1px solid var(--sep-2);
  }
  .copy:last-child {
    border-bottom: 0;
  }
  .copy:hover {
    background: var(--row-hover);
  }
  .copy.on {
    background: var(--danger-row);
  }
  .cb {
    width: 28px;
    height: 28px;
    padding: 0;
    border: 0;
    background: transparent;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }
  .box {
    width: 18px;
    height: 18px;
    border-radius: 5px;
    border: 1.5px solid var(--checkbox);
    background: var(--surface);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .box.on {
    background: var(--danger);
    border-color: var(--danger);
  }
  .path {
    border: 0;
    background: transparent;
    padding: 0;
    text-align: left;
    font-size: 12px;
    color: var(--text-4);
    cursor: pointer;
  }
  .copy.on .path {
    color: var(--danger-row-text);
    text-decoration: line-through;
  }
  .date {
    font-size: 12px;
    color: var(--text-2);
  }
  .tag {
    justify-self: end;
    padding: 2px 8px;
    border-radius: 6px;
    background: var(--accent-soft);
    color: var(--accent-strong);
    font-size: 11px;
    font-weight: 600;
  }
  .tag.del {
    background: var(--danger-soft);
    color: var(--danger-text);
  }
  .bar {
    position: sticky;
    bottom: 0;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 12px 16px;
    border-radius: 14px;
    background: var(--dark-bar);
    color: #fff;
    box-shadow: 0 12px 30px rgba(18, 21, 26, 0.25);
    font-size: 13px;
  }
  .freed {
    color: #c3c9d2;
  }
  .btn.outline {
    background: transparent;
    color: #fff;
    border-color: #4a5361;
  }
  .btn.outline:hover {
    background: rgba(255, 255, 255, 0.08);
  }
  .empty {
    padding: 48px 16px;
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
  .empty .btn {
    margin-top: 10px;
  }
  .auto {
    display: flex;
    align-items: center;
    gap: 8px;
  }
</style>
