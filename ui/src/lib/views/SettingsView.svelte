<script lang="ts">
  // Paramètres : indexation, exclusions, raccourcis, apparence, à propos. Enregistrement automatique.
  import { openUrl } from '@tauri-apps/plugin-opener';
  import { ask, open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
  import { api, on, type ContentStatus, type Settings, type ShareCred, type VolumeConfig } from '../api';
  import { emptyFilters, store, type Tab } from '../app.svelte';
  import { BUILTIN_KEYS, captureKeys, DEFAULT_SHORTCUTS, prettyKeys } from '../keys';
  import { updates } from '../updates.svelte';
  import Icon from '../components/Icon.svelte';
  import Logo from '../components/Logo.svelte';
  import ShareDialog from '../components/ShareDialog.svelte';
  import Switch from '../components/Switch.svelte';
  import { ACCENTS } from '../filetypes';
  import { fmtAgo, fmtNum, fmtSize, plural } from '../format';

  let { tab }: { tab: Tab } = $props();

  const SECTIONS = [
    { id: 'index', label: 'Indexation', icon: 'database' },
    { id: 'excl', label: 'Exclusions', icon: 'ban' },
    { id: 'keys', label: 'Raccourcis clavier', icon: 'keyboard' },
    { id: 'look', label: 'Apparence', icon: 'palette' },
    { id: 'about', label: 'À propos', icon: 'info' },
  ];
  const sec = $derived(tab.section ?? 'index');
  const s = $derived(store.settings);
  const status = $derived(store.status);

  let draft = $state('');
  let capturing = $state<string | null>(null);
  let info = $state<{ version: string; platform: string; repository: string } | null>(null);
  let content = $state<ContentStatus | null>(null);
  let tick = $state(0);
  /** Partages ayant un identifiant enregistré. */
  let shares = $state<ShareCred[]>([]);
  /** Boîte « emplacement réseau » ouverte. */
  let shareDlg = $state<{ path: string; user: string; label: string; editing: boolean } | null>(null);

  $effect(() => {
    api.appInfo().then((i) => (info = i)).catch(() => {});
    api.contentStatus().then((c) => (content = c)).catch(() => {});
    loadShares();
    const un = on<ContentStatus>('content-status', (c) => (content = c));
    const t = setInterval(() => tick++, 1000);
    return () => {
      clearInterval(t);
      un.then((f) => f());
    };
  });

  function edit(f: (n: Settings) => void) {
    if (!s) return;
    const next = $state.snapshot(s) as Settings;
    f(next);
    store.saveSettings(next);
  }

  // ---------- Indexation ----------
  function loadShares() {
    api.sharesList().then((l) => (shares = l)).catch(() => {});
  }
  /** `\\serveur\partage` d'un chemin réseau, ou `\\serveur` pour un serveur entier. */
  const shareRoot = (key: string) => key.match(/^\\\\[^\\]+\\[^\\]+/)?.[0] ?? key.match(/^\\\\[^\\]+$/)?.[0] ?? null;
  const serverOf = (key: string) => key.match(/^\\\\[^\\]+/)?.[0] ?? null;
  const isNetwork = (v: VolumeConfig) => v.kind === 'network' || v.key.startsWith('\\\\');
  /** Identifiant utilisé : celui du partage, sinon celui du serveur entier. */
  function shareUser(v: VolumeConfig): string {
    const find = (k: string | null) => (k ? shares.find((x) => x.share.toLowerCase() === k.toLowerCase())?.user : undefined);
    return find(shareRoot(v.key)) ?? find(serverOf(v.key)) ?? '';
  }

  /** Intervalles proposés entre deux analyses (minutes ; 0 = jamais en dehors du démarrage). */
  const INTERVALS = [
    { m: 5, label: '5 min' },
    { m: 15, label: '15 min' },
    { m: 30, label: '30 min' },
    { m: 60, label: '1 h' },
    { m: 180, label: '3 h' },
    { m: 360, label: '6 h' },
    { m: 720, label: '12 h' },
    { m: 1440, label: '24 h' },
    { m: 0, label: 'Jamais' },
  ];
  function intervalLabel(m: number): string {
    return INTERVALS.find((x) => x.m === m)?.label ?? (m >= 60 && m % 60 === 0 ? `${m / 60} h` : `${m} min`);
  }
  /** Le volume est-il réanalysé périodiquement (pas de suivi en temps réel) ? */
  function periodic(v: VolumeConfig): boolean {
    if (v.kind === 'removable') return false;
    const st = volStatus(v);
    if (st?.mode === 'usn') return false;
    return isNetwork(v) || !isDrive(v) || st?.mode === 'scan' || !v.fs.toUpperCase().includes('NTFS');
  }
  function rescanText(v: VolumeConfig): string {
    return v.rescan_minutes === 0 ? 'Analyse au démarrage seulement' : `Analyse toutes les ${intervalLabel(v.rescan_minutes)}`;
  }

  function removeVolume(i: number) {
    const v = s?.volumes[i];
    edit((n) => n.volumes.splice(i, 1));
    const root = v && isNetwork(v) ? shareRoot(v.key) : null;
    // Identifiant oublié si plus aucun emplacement n'utilise ce partage.
    if (root && !s?.volumes.some((x, j) => j !== i && shareRoot(x.key)?.toLowerCase() === root.toLowerCase())) {
      api.shareForget(root).then(loadShares).catch(() => {});
    }
  }

  function addNetwork(path: string, user: string, label: string) {
    const d = shareDlg;
    shareDlg = null;
    loadShares();
    if (d?.editing) {
      edit((n) => {
        const v = n.volumes.find((x) => x.key === d.path);
        if (v) v.label = label;
      });
      store.toast(user !== d.user ? "Emplacement enregistré : le partage sera relu d'ici une minute" : 'Emplacement enregistré');
      return;
    }
    if (s?.volumes.some((v) => v.key.toLowerCase() === path.toLowerCase())) {
      store.toast('Cet emplacement est déjà indexé', 'error');
      return;
    }
    edit((n) => n.volumes.push({ key: path, label: label || path, enabled: true, kind: 'network', fs: 'SMB', rescan_minutes: 60 }));
    store.toast(user ? `${path} ajouté (connexion en tant que ${user})` : `${path} ajouté`);
  }
  function volStatus(v: VolumeConfig) {
    return status?.volumes.find((x) => x.key === v.key);
  }
  function volSubtitle(v: VolumeConfig): string {
    if (!v.enabled) return 'Non indexé';
    const st = volStatus(v);
    if (st?.state === 'indexing') return `Indexation… ${fmtNum(st.progress)} éléments lus`;
    if (st?.state === 'error') return `Erreur : ${st.error ?? 'inconnue'}`;
    if (st?.state === 'offline') return 'Déconnecté';
    const count = st?.entries ? ` · ${fmtNum(st.entries)} éléments` : '';
    if (st?.mode === 'usn') return `Journal USN · mises à jour en temps réel${count}`;
    if (v.kind === 'removable') return `Analyse complète à chaque branchement${count}`;
    if (isNetwork(v)) {
      const u = shareUser(v);
      return `${rescanText(v)} · ${v.key}${u ? ` · ${u}` : ''}${count}`;
    }
    return `${rescanText(v)}${count}`;
  }
  const isDrive = (v: VolumeConfig) => /^[A-Za-z]:$/.test(v.key);

  async function addLocation() {
    const dir = await openDialog({ directory: true, title: 'Ajouter un emplacement à indexer' });
    if (!dir || Array.isArray(dir)) return;
    // Partage réseau ou lecteur mappé (Z:) : le service a besoin du chemin \\serveur\partage et,
    // souvent, d'un identifiant.
    const net = await api.networkLocation(dir).catch(() => null);
    if (net) {
      shareDlg = { path: net, user: '', label: '', editing: false };
      return;
    }
    if (s?.volumes.some((v) => v.key.toLowerCase() === dir.toLowerCase())) {
      store.toast('Cet emplacement est déjà indexé', 'error');
      return;
    }
    const name = dir.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || dir;
    edit((n) => n.volumes.push({ key: dir, label: name, enabled: true, kind: 'fixed', fs: '', rescan_minutes: 15 }));
  }

  async function rebuild() {
    const ok = await ask("Reconstruire entièrement l'index ? La recherche sera incomplète pendant quelques instants.", {
      title: 'FindWren',
      kind: 'warning',
      okLabel: 'Reconstruire',
      cancelLabel: 'Annuler',
    });
    if (ok) await api.rebuildIndex();
  }

  async function exportList() {
    const dest = await saveDialog({ title: 'Exporter la liste des fichiers', defaultPath: 'findwren-index.csv', filters: [{ name: 'CSV', extensions: ['csv'] }] });
    if (!dest) return;
    const exportTab = `export-${Date.now()}`;
    await api.search({ tab: exportTab, query: '', filters: emptyFilters(), sort: 'path', desc: false });
    try {
      const n = await api.exportCsv(exportTab, dest);
      store.toast(`${plural(n, 'élément exporté', 'éléments exportés')}`);
    } catch (e) {
      store.toast(String(e), 'error');
    } finally {
      api.closeTab(exportTab);
    }
  }

  const OPTIONS: { key: keyof Settings['options']; label: string; desc: string }[] = [
    { key: 'start_with_windows', label: 'Démarrer avec Windows', desc: "Lance FindWren en arrière-plan à l'ouverture de session." },
    { key: 'include_hidden', label: 'Inclure les fichiers cachés et système', desc: 'Affiche aussi pagefile.sys, AppData, $Recycle.Bin…' },
    { key: 'index_content', label: 'Indexer le contenu des documents', desc: 'Recherche dans le texte des PDF, Word et Markdown. Plus lent, index plus lourd.' },
    { key: 'compute_hashes', label: 'Calculer les empreintes pour les doublons', desc: 'Tâche de fond à faible priorité, uniquement sur secteur.' },
    { key: 'close_to_tray', label: 'Garder FindWren dans la zone de notification', desc: 'Fermer la fenêtre la masque ; la recherche rapide reste disponible.' },
    { key: 'index_new_drives', label: 'Indexer automatiquement les nouveaux disques', desc: 'Clés USB et disques externes branchés plus tard sont indexés dès leur arrivée.' },
    {
      key: 'allow_system_changes',
      label: 'Autoriser la modification des fichiers de Windows',
      desc: 'Permet corbeille, déplacement et renommage dans Windows et Program Files. Déconseillé.',
    },
  ];

  // ---------- Exclusions ----------
  function addExclusion() {
    const v = draft.trim();
    if (!v) return;
    if (s?.exclusions.some((e) => e.value.toLowerCase() === v.toLowerCase())) {
      draft = '';
      return;
    }
    edit((n) => n.exclusions.push({ kind: /[*?]/.test(v) ? 'pattern' : 'folder', value: v }));
    draft = '';
  }

  // ---------- Raccourcis ----------
  $effect(() => {
    store.capturingKeys = capturing !== null;
    return () => (store.capturingKeys = false);
  });

  const norm = (k: string) => k.toLowerCase().split('+').sort().join('+');

  // Écoute en phase de capture : la combinaison ne déclenche rien d'autre (Ctrl+W ne ferme pas l'onglet).
  $effect(() => {
    if (!capturing) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (e.key === 'Escape') {
        capturing = null;
        return;
      }
      const action = capturing;
      const sc = s?.shortcuts.find((x) => x.action === action);
      if (!sc) return;
      const got = captureKeys(e, sc.global);
      if (!got) return;
      if ('error' in got) {
        store.toast(got.error, 'error');
        return;
      }
      const clash =
        s?.shortcuts.find((x) => x.action !== action && x.keys && norm(x.keys) === norm(got.keys))?.label ??
        BUILTIN_KEYS.find((b) => norm(b.keys) === norm(got.keys))?.label;
      if (clash) {
        store.toast(`Cette combinaison sert déjà à « ${clash} ».`, 'error');
        return;
      }
      capturing = null;
      edit((n) => {
        const x = n.shortcuts.find((y) => y.action === action);
        if (x) x.keys = got.keys;
      });
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });

  function resetShortcuts() {
    edit((n) => {
      n.shortcuts = n.shortcuts.map((x) => ({ ...x, keys: DEFAULT_SHORTCUTS.find((d) => d.action === x.action)?.keys ?? x.keys }));
    });
  }

  const shortcutError = (action: string) => store.shortcutErrors.find((e) => e.action === action);

  const THEMES = [
    { id: 'light', label: 'Clair', a: ['#FFFFFF', '#F6F7F9', '#E3E6EB'], b: ['#FFFFFF', '#F6F7F9', '#E3E6EB'] },
    { id: 'dark', label: 'Sombre', a: ['#16181D', '#0E0F12', '#2A2F38'], b: ['#16181D', '#0E0F12', '#2A2F38'] },
    { id: 'system', label: 'Selon Windows', a: ['#FFFFFF', '#F6F7F9', '#E3E6EB'], b: ['#16181D', '#0E0F12', '#2A2F38'] },
  ] as const;

  $effect(() => {
    store.footer = 'Les modifications sont enregistrées automatiquement';
  });
</script>

<div class="wrap">
  <nav class="snav" aria-label="Sections des paramètres">
    <button type="button" class="back" onclick={() => store.close(tab.id)}><Icon name="chevron-left" size={16} />Retour à la recherche</button>
    <h1>Paramètres</h1>
    {#each SECTIONS as x (x.id)}
      <button type="button" class="sbtn" class:on={sec === x.id} aria-current={sec === x.id ? 'page' : undefined} onclick={() => store.update(tab.id, { section: x.id })}>
        <Icon name={x.icon} size={18} />{x.label}
      </button>
    {/each}
  </nav>

  <div class="col">
    <main class="content">
      {#if s}
        <div class="inner">
          {#if sec === 'index'}
            <header>
              <h2>Indexation</h2>
              <p>Ce que FindWren surveille et comment l'index reste à jour.</p>
            </header>

            <section class="card state">
              {#key tick}
                {@const ready = status?.state === 'ready'}
                <span class="badge" class:busy={!ready}><Icon name={ready ? 'check' : 'refresh'} size={22} stroke={2.4} /></span>
                <div class="st-txt">
                  <strong>{ready ? 'Index à jour' : status?.state === 'loading' ? "Chargement de l'index…" : 'Indexation en cours…'}</strong>
                  <span>
                    {fmtNum(status?.entries ?? 0)} éléments · dernière modification prise en compte {fmtAgo(status?.lastChange ?? 0)} · base d'index : {fmtSize(status?.dbBytes ?? 0)}
                  </span>
                </div>
              {/key}
              <div class="st-btns">
                <button type="button" class="btn" onclick={exportList}><Icon name="export" />Exporter la liste…</button>
                <button type="button" class="btn" onclick={rebuild}><Icon name="refresh" />Reconstruire l'index</button>
              </div>
            </section>

            {#if store.service?.mode === 'service' && !store.service.connected}
              <div class="warn">
                <Icon name="shield" size={18} />
                <span style="flex: 1">Le service FindWren est arrêté : l'index n'est plus tenu à jour et la recherche est indisponible.</span>
                <button type="button" class="btn" onclick={() => store.startService()}>Démarrer le service</button>
              </div>
            {:else if store.service?.mode === 'local' && status && !status.admin}
              <div class="warn">
                <Icon name="shield" size={18} />
                <span>
                  Le service FindWren n'est pas installé : les volumes sont analysés de façon classique (plus lent, sans suivi en temps réel). Réinstallez FindWren pour
                  profiter de la lecture directe NTFS.
                </span>
              </div>
            {/if}

            <section class="card">
              <div class="chead">
                <h3>Emplacements indexés</h3>
                <button type="button" class="ghost add" onclick={() => (shareDlg = { path: '', user: '', label: '', editing: false })}
                  ><Icon name="server" size={16} />Emplacement réseau</button
                >
                <button type="button" class="ghost add" onclick={addLocation}><Icon name="plus" size={16} stroke={2} />Ajouter un emplacement</button>
              </div>
              {#each s.volumes as v, i (v.key)}
                <div class="line">
                  <span class="vicon"><Icon name={v.kind === 'network' || v.key.startsWith('\\\\') ? 'server' : v.kind === 'removable' ? 'usb' : isDrive(v) ? 'drive' : 'folder'} size={18} /></span>
                  <div class="ltxt">
                    <span class="lt"><strong class="ellipsis">{v.label}</strong>{#if v.fs}<span class="mono fs">{v.fs}</span>{/if}</span>
                    <span class="ld" class:off={!v.enabled} class:err={volStatus(v)?.state === 'error'}>{volSubtitle(v)}</span>
                  </div>
                  {#if periodic(v) && v.enabled}
                    <select
                      class="interval"
                      aria-label="Intervalle entre deux analyses de {v.label}"
                      title="Intervalle entre deux analyses"
                      value={v.rescan_minutes}
                      onchange={(e) => {
                        const m = Number(e.currentTarget.value);
                        edit((n) => (n.volumes[i].rescan_minutes = m));
                      }}
                    >
                      {#each INTERVALS as o (o.m)}<option value={o.m}>{o.m ? `Toutes les ${o.label}` : 'Au démarrage seulement'}</option>{/each}
                      {#if !INTERVALS.some((o) => o.m === v.rescan_minutes)}<option value={v.rescan_minutes}>Toutes les {intervalLabel(v.rescan_minutes)}</option>{/if}
                    </select>
                  {/if}
                  {#if isNetwork(v) && shareRoot(v.key)}
                    <button
                      type="button"
                      class="btn icon small"
                      aria-label="Modifier {v.label}"
                      title="Nom et identifiants"
                      onclick={() => (shareDlg = { path: v.key, user: shareUser(v), label: v.label, editing: true })}><Icon name="shield" /></button
                    >
                  {/if}
                  {#if !isDrive(v)}
                    <button type="button" class="btn icon small" aria-label="Retirer {v.label}" onclick={() => removeVolume(i)}><Icon name="trash" /></button>
                  {/if}
                  <Switch checked={v.enabled} label="Indexer {v.label}" onchange={(c) => edit((n) => (n.volumes[i].enabled = c))} />
                </div>
              {/each}
            </section>

            <section class="card">
              <div class="chead"><h3>Options</h3></div>
              {#each OPTIONS as o (o.key)}
                <div class="line opt">
                  <div class="ltxt">
                    <span class="lt" style="font-weight: 500">{o.label}</span>
                    <span class="ld">{o.desc}</span>
                    {#if o.key === 'index_content' && s.options.index_content && content}
                      <span class="ld" style="color: var(--accent-strong)">
                        {content.running ? `Indexation du contenu… ${fmtNum(content.done)} / ${fmtNum(content.total)}` : `${plural(content.documents, 'document indexé', 'documents indexés')}`}
                        {content.error ? ` · ${content.error}` : ''}
                      </span>
                    {/if}
                  </div>
                  <Switch checked={s.options[o.key]} label={o.label} onchange={(c) => edit((n) => (n.options[o.key] = c))} />
                </div>
              {/each}
            </section>
          {:else if sec === 'excl'}
            <header>
              <h2>Exclusions</h2>
              <p>Les dossiers et motifs listés ici n'apparaissent jamais dans les résultats.</p>
            </header>
            <section class="card">
              <form
                class="add-row"
                onsubmit={(e) => {
                  e.preventDefault();
                  addExclusion();
                }}
              >
                <input class="text-input mono" style="flex: 1" bind:value={draft} placeholder={'Ex. **\\node_modules ou D:\\Temp'} aria-label="Dossier ou motif à exclure" spellcheck="false" />
                <button type="submit" class="btn primary" style="height: 40px">Ajouter</button>
              </form>
              {#each s.exclusions as x, i (x.value)}
                <div class="line ex">
                  <span class="etag" class:pat={x.kind === 'pattern'}>{x.kind === 'pattern' ? 'Motif' : 'Dossier'}</span>
                  <span class="mono ellipsis" style="flex: 1; font-size: 13px">{x.value}</span>
                  <button type="button" class="btn icon" aria-label="Retirer {x.value}" onclick={() => edit((n) => n.exclusions.splice(i, 1))}><Icon name="trash" /></button>
                </div>
              {:else}
                <p class="none">Aucune exclusion.</p>
              {/each}
            </section>
          {:else if sec === 'keys'}
            <header>
              <h2>Raccourcis clavier</h2>
              <p>Le raccourci global fonctionne même quand FindWren est en arrière-plan.</p>
            </header>
            <section class="card">
              {#each s.shortcuts as k (k.action)}
                {@const err = shortcutError(k.action)}
                <div class="line" class:bad={!!err}>
                  <span class="sc-label">
                    <span style="display: flex; align-items: center; gap: 10px">
                      {k.label}
                      {#if k.global}<span class="global">Global</span>{/if}
                    </span>
                    {#if err}<span class="ld err">Indisponible : {err.message}. Choisissez une autre combinaison.</span>{/if}
                  </span>
                  {#if capturing === k.action}
                    <span class="capturing" aria-live="polite">Appuyez sur la combinaison… (Échap pour annuler)</span>
                  {:else}
                    <span class="keys">
                      {#key store.layoutReady}
                        {#each prettyKeys(k.keys, k.global) as p, j (j)}{#if j > 0}<span class="plus">+</span>{/if}<kbd class="key">{p}</kbd>{/each}
                      {/key}
                    </span>
                  {/if}
                  <button type="button" class="ghost mod" onclick={() => (capturing = capturing === k.action ? null : k.action)}>
                    {capturing === k.action ? 'Annuler' : 'Modifier'}
                  </button>
                </div>
              {/each}
            </section>
            <button type="button" class="btn" style="align-self: flex-start" onclick={resetShortcuts}><Icon name="refresh" />Rétablir les raccourcis par défaut</button>
          {:else if sec === 'look'}
            <header>
              <h2>Apparence</h2>
              <p>Thème, couleur d'accent et densité de la liste.</p>
            </header>
            <section class="card pad">
              <h3>Thème</h3>
              <div class="themes" role="radiogroup" aria-label="Thème">
                {#each THEMES as t (t.id)}
                  <button type="button" role="radio" aria-checked={s.appearance.theme === t.id} class="theme" class:on={s.appearance.theme === t.id} onclick={() => edit((n) => (n.appearance.theme = t.id))}>
                    <span class="mini">
                      {#each [t.a, t.b] as half, h (h)}
                        <span class="half" style="background: {half[1]}">
                          <span style="background: {half[2]}"></span>
                          <span style="background: {half[2]}; width: 70%"></span>
                          <span style="background: {h === 0 ? '#2F5BEA' : '#7C9CFF'}; width: 45%"></span>
                        </span>
                      {/each}
                    </span>
                    {t.label}
                  </button>
                {/each}
              </div>
            </section>
            <section class="card pad">
              <h3>Couleur d'accent <span class="sub">{ACCENTS[s.appearance.accent]?.name}</span></h3>
              <div class="swatches" role="radiogroup" aria-label="Couleur d'accent">
                {#each ACCENTS as a, i (a.name)}
                  <button
                    type="button"
                    role="radio"
                    aria-checked={s.appearance.accent === i}
                    aria-label={a.name}
                    class="swatch"
                    style="border-color: {s.appearance.accent === i ? a.light : 'transparent'}"
                    onclick={() => edit((n) => (n.appearance.accent = i))}
                  >
                    <span style="background: {a.light}"></span>
                  </button>
                {/each}
              </div>
            </section>
            <section class="card pad">
              <h3>Densité de la liste</h3>
              <div class="seg" role="radiogroup" aria-label="Densité">
                <button type="button" role="radio" aria-checked={s.appearance.density === 'comfy'} onclick={() => edit((n) => (n.appearance.density = 'comfy'))} style="height: 32px">Confortable</button>
                <button type="button" role="radio" aria-checked={s.appearance.density === 'compact'} onclick={() => edit((n) => (n.appearance.density = 'compact'))} style="height: 32px">Compacte</button>
              </div>
              <p class="hint">Compacte affiche environ 40 % de lignes en plus.</p>
            </section>
          {:else}
            <header><h2>À propos</h2></header>
            <section class="card about">
              <Logo size={56} />
              <div class="ab">
                <strong class="name">FindWren</strong>
                <span class="sub">Version {info?.version ?? '…'}</span>
                <p>
                  Recherche instantanée de fichiers pour Windows : l'index est construit à partir de la table MFT des volumes NTFS, puis tenu à jour grâce au journal USN. Les
                  partages réseau et les clés USB sont analysés à intervalle régulier.
                </p>
                <div class="update" aria-live="polite">
                  {#if updates.progress}
                    <span>
                      Téléchargement de la version {updates.available?.version}…
                      {updates.progress.total ? `${Math.round((updates.progress.done / updates.progress.total) * 100)} %` : fmtSize(updates.progress.done)}
                    </span>
                  {:else if updates.available}
                    <span><strong>Version {updates.available.version} disponible.</strong> L'installation relance FindWren (Windows demandera une autorisation).</span>
                    <button type="button" class="btn primary" onclick={() => updates.install()}><Icon name="export" />Installer la mise à jour</button>
                  {:else if updates.checking}
                    <span>Recherche de mises à jour…</span>
                  {:else if updates.error}
                    <span class="err-txt">Vérification impossible : {updates.error}</span>
                  {:else if updates.lastCheck}
                    <span>FindWren est à jour.</span>
                  {/if}
                </div>
                <div class="row">
                  <button type="button" class="btn" disabled={updates.checking || !!updates.progress} onclick={() => updates.check()}>
                    <Icon name="refresh" />Rechercher des mises à jour
                  </button>
                  <span class="src">Code source : <button type="button" class="link-btn" onclick={() => openUrl(info?.repository ?? 'https://github.com/MrDDream/FindWren')}>github.com/MrDDream/FindWren</button></span>
                </div>
              </div>
            </section>
            <button type="button" class="btn danger" style="align-self: flex-start" onclick={() => api.quit()}>Quitter FindWren</button>
          {/if}
        </div>
      {/if}
    </main>
  </div>
</div>

{#if shareDlg}
  <ShareDialog
    path={shareDlg.path}
    user={shareDlg.user}
    label={shareDlg.label}
    editing={shareDlg.editing}
    onclose={() => (shareDlg = null)}
    ondone={addNetwork}
  />
{/if}

<style>
  .update {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
    font-size: 13px;
    color: var(--text-2);
  }
  .update:empty {
    display: none;
  }
  .err-txt {
    color: var(--danger-text);
  }
  .sc-label {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .ld.err {
    color: var(--danger-text);
    font-size: 12px;
  }
  .wrap {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .snav {
    flex: 0 0 232px;
    padding: 18px 12px;
    border-right: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .back {
    height: 34px;
    padding: 0 8px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: var(--text-2);
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    cursor: pointer;
  }
  .back:hover {
    background: var(--hover);
  }
  h1 {
    margin: 12px 10px 14px;
    font-size: 20px;
    font-weight: 700;
  }
  .sbtn {
    height: 40px;
    padding: 0 10px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: var(--text-4);
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 14px;
    font-weight: 500;
    cursor: pointer;
    text-align: left;
  }
  .sbtn:hover {
    background: var(--hover);
  }
  .sbtn.on {
    background: var(--accent-side);
    color: var(--accent-strong);
    font-weight: 600;
  }
  .col {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .content {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 24px 28px 28px;
  }
  .inner {
    max-width: 820px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  header h2 {
    margin: 0;
    font-size: 22px;
    font-weight: 700;
    letter-spacing: -0.01em;
  }
  header p {
    margin: 4px 0 0;
    color: var(--text-2);
  }
  .state {
    padding: 16px 20px;
    display: flex;
    align-items: center;
    gap: 14px;
    flex-wrap: wrap;
  }
  .badge {
    width: 44px;
    height: 44px;
    border-radius: 12px;
    background: var(--ok-soft);
    color: var(--ok-strong);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .badge.busy {
    background: var(--warn-soft);
    color: var(--warn-text);
  }
  .st-txt {
    flex: 1;
    min-width: 240px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .st-txt span {
    font-size: 13px;
    color: var(--text-3);
  }
  .st-btns {
    display: flex;
    gap: 8px;
  }
  .warn {
    padding: 12px 16px;
    border-radius: 12px;
    background: var(--warn-soft);
    color: var(--warn-text);
    display: flex;
    gap: 10px;
    font-size: 13px;
  }
  .chead {
    display: flex;
    align-items: center;
    padding: 14px 20px;
    border-bottom: 1px solid var(--sep);
  }
  .chead h3,
  .pad h3 {
    flex: 1;
    margin: 0;
    font-size: 15px;
    font-weight: 600;
  }
  .interval {
    height: 32px;
    padding: 0 8px;
    border: 1px solid var(--border-strong);
    border-radius: 8px;
    background: var(--surface);
    color: var(--text-2);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }
  .add {
    height: 34px;
    padding: 0 10px;
    color: var(--accent);
    font-weight: 600;
    font-size: 13px;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .line {
    min-height: 64px;
    padding: 10px 20px;
    display: flex;
    align-items: center;
    gap: 14px;
    border-bottom: 1px solid var(--sep);
  }
  .line:last-child {
    border-bottom: 0;
  }
  .line.opt {
    min-height: 62px;
  }
  .line.ex {
    min-height: 50px;
  }
  .vicon {
    flex: none;
    width: 36px;
    height: 36px;
    border-radius: 10px;
    background: var(--surface-3);
    color: var(--text-2);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .ltxt {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .lt {
    display: flex;
    align-items: baseline;
    gap: 8px;
    min-width: 0;
    font-size: 14px;
  }
  .fs {
    font-size: 12px;
    color: var(--text-3);
  }
  .ld {
    font-size: 13px;
    color: var(--text-3);
  }
  .ld.off {
    color: var(--warn-text);
  }
  .ld.err {
    color: var(--danger-text);
  }
  .add-row {
    display: flex;
    gap: 8px;
    padding: 16px 20px;
    border-bottom: 1px solid var(--sep);
  }
  .etag {
    flex: none;
    width: 64px;
    padding: 2px 0;
    border-radius: 6px;
    text-align: center;
    font-size: 11px;
    font-weight: 600;
    background: var(--warn-soft);
    color: var(--warn-text);
  }
  .etag.pat {
    background: #f3ebfd;
    color: #6b21a8;
  }
  .none {
    margin: 0;
    padding: 20px;
    color: var(--text-3);
  }
  .global {
    padding: 1px 7px;
    border-radius: 6px;
    background: var(--accent-soft);
    color: var(--accent-strong);
    font-size: 11px;
    font-weight: 600;
  }
  .keys {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .plus {
    color: var(--text-3);
    font-size: 12px;
  }
  .key {
    min-width: 28px;
    padding: 3px 8px;
    border: 1px solid var(--border-strong);
    border-bottom-width: 2px;
    border-radius: 6px;
    background: var(--surface-2);
    color: var(--text);
    font-size: 12px;
    text-align: center;
  }
  .capturing {
    font-size: 13px;
    color: var(--accent-strong);
  }
  .mod {
    height: 32px;
    padding: 0 10px;
    color: var(--accent);
    font-size: 13px;
    font-weight: 500;
  }
  .pad {
    padding: 16px 20px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .pad .sub {
    font-weight: 400;
    color: var(--text-3);
    margin-left: 6px;
    font-size: 13px;
  }
  .themes {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 12px;
  }
  .theme {
    padding: 8px 8px 10px;
    border: 2px solid var(--border);
    border-radius: 12px;
    background: var(--surface);
    display: flex;
    flex-direction: column;
    gap: 8px;
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
  }
  .theme.on {
    border-color: var(--accent);
  }
  .mini {
    height: 72px;
    border-radius: 8px;
    overflow: hidden;
    display: flex;
    border: 1px solid var(--border);
  }
  .half {
    flex: 1;
    padding: 10px 8px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .half span {
    display: block;
    height: 6px;
    border-radius: 3px;
  }
  .swatches {
    display: flex;
    gap: 10px;
  }
  .swatch {
    width: 40px;
    height: 40px;
    padding: 0;
    border: 2px solid transparent;
    border-radius: 50%;
    background: transparent;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }
  .swatch span {
    width: 28px;
    height: 28px;
    border-radius: 50%;
  }
  .hint {
    margin: 0;
    font-size: 13px;
    color: var(--text-3);
  }
  .about {
    padding: 20px;
    display: flex;
    gap: 18px;
    align-items: flex-start;
  }
  .ab {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .name {
    font-size: 20px;
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  .ab .sub {
    font-size: 13px;
    color: var(--text-3);
  }
  .ab p {
    margin: 8px 0;
    color: var(--text-2);
    max-width: 560px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 14px;
    flex-wrap: wrap;
  }
  .src {
    font-size: 13px;
    color: var(--text-2);
  }
</style>
