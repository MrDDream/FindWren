// État global de la fenêtre principale : onglets, paramètres, état de l'index.
import { api, on, type ContentStatus, type Filters, type IndexStatus, type SavedSearch, type ServiceState, type Settings, type ShortcutError, type SideVolume, type SortKey } from './api';
import { ACCENTS } from './filetypes';
import { debounce, throttle } from './format';
import { loadKeyboardLayout, shortcutLabel } from './keys';

export type TabKind = 'home' | 'search' | 'captures' | 'big' | 'dupes' | 'settings';

export interface Tab {
  id: string;
  kind: TabKind;
  query: string;
  filters: Filters;
  sort: SortKey;
  desc: boolean;
  view: 'list' | 'grid';
  details: boolean;
  /** Recherche enregistrée d'origine (captures, gros fichiers…). */
  savedId?: string;
  /** Taille des vignettes (onglet Captures). */
  zoom?: number;
  section?: string;
}

export const emptyFilters = (): Filters => ({ types: [], size: null, modified: null, within: null, kind: null });

/** La recherche enregistrée `s` correspond-elle encore à l'onglet (requête et dossier cible) ? */
export function matchesSaved(s: SavedSearch | undefined, t: Tab): boolean {
  return !!s && s.query === t.query && (s.filters?.within ?? null) === (t.filters.within ?? null);
}

/** Enregistre la requête et le dossier cible de l'onglet dans sa recherche enregistrée. */
export async function updateSaved(t: Tab) {
  const s = store.settings;
  if (!s || !t.savedId) return;
  const next = $state.snapshot(s) as Settings;
  const x = next.saved.find((y) => y.id === t.savedId);
  if (!x) return;
  x.query = t.query;
  x.filters = { ...emptyFilters(), ...(x.filters ?? {}), within: t.filters.within ?? null };
  await store.saveSettings(next);
  store.toast('Recherche enregistrée mise à jour');
}

let seq = 0;
const newId = () => `t${Date.now().toString(36)}${(seq++).toString(36)}`;

export interface Toast {
  id: number;
  text: string;
  kind: 'info' | 'error';
}

class AppStore {
  tabs = $state<Tab[]>([]);
  activeId = $state('');
  settings = $state<Settings | null>(null);
  status = $state<IndexStatus | null>(null);
  /** Indexation du contenu des documents (travail de fond après l'index des noms). */
  content = $state<ContentStatus | null>(null);
  volumes = $state<SideVolume[]>([]);
  toasts = $state<Toast[]>([]);
  /** Incrémenté quand l'index change (regroupé), pour relancer les recherches affichées. */
  indexVersion = $state(0);
  maximized = $state(false);
  /** Message central du pied de page, fourni par la vue active. */
  footer = $state('');
  /** Liaison avec le moteur (service Windows ou moteur intégré). */
  service = $state<ServiceState | null>(null);
  /** Raccourcis globaux refusés par Windows (déjà pris par une autre application…). */
  shortcutErrors = $state<ShortcutError[]>([]);
  /** Une combinaison est en cours de saisie dans les paramètres : les raccourcis sont suspendus. */
  capturingKeys = $state(false);
  /** Carte du clavier chargée (rafraîchit les libellés des raccourcis globaux). */
  layoutReady = $state(false);
  /** Onglets fermés récemment (Ctrl+Maj+T). */
  private closed: Tab[] = [];

  active = $derived(this.tabs.find((t) => t.id === this.activeId) ?? this.tabs[0]);

  private persist = debounce(() => {
    api.tabsSave({ tabs: $state.snapshot(this.tabs), active: this.activeId }).catch(() => {});
  }, 800);

  // L'index change en continu sous Windows (journal USN) : on relance les vues au plus une fois
  // toutes les 2 s ; chaque vue espace encore selon le coût de sa recherche (`ResultSet.delay`).
  private bumpIndex = throttle(() => {
    this.indexVersion++;
  }, 2000);

  private refreshVolumes = debounce(async () => {
    try {
      this.volumes = await api.volumes();
    } catch {
      /* sans importance */
    }
  }, 5000);

  async init() {
    try {
      this.settings = await api.settingsGet();
    } catch (e) {
      console.error(e);
    }
    this.applyAppearance();
    this.restoreTabs();
    loadKeyboardLayout().then(() => (this.layoutReady = true));
    // Mises à jour : vérification discrète en arrière-plan.
    import('./updates.svelte').then(({ updates }) =>
      updates.start((v) => this.toast(`FindWren ${v} est disponible : Paramètres › À propos pour l'installer.`)),
    );
    api.shortcutErrors().then((e) => (this.shortcutErrors = e)).catch(() => {});
    api.serviceState().then((s) => (this.service = s)).catch(() => {});
    on<ServiceState>('service-state', (s) => {
      this.service = s;
      if (s.connected) {
        api.indexStatus().then((st) => (this.status = st)).catch(() => {});
        api.settingsGet().then((x) => (this.settings = x)).catch(() => {});
        api.volumes().then((v) => (this.volumes = v)).catch(() => {});
      }
    });
    on<ShortcutError[]>('shortcut-errors', (e) => {
      const before = new Set(this.shortcutErrors.map((x) => x.keys));
      this.shortcutErrors = e;
      for (const x of e) {
        if (!before.has(x.keys)) this.toast(`Raccourci ${shortcutLabel({ ...x, label: '', global: true })} indisponible : ${x.message}`, 'error');
      }
    });
    api.indexStatus().then((s) => (this.status = s)).catch(() => {});
    api.volumes().then((v) => (this.volumes = v)).catch(() => {});

    on<IndexStatus>('index-status', (s) => (this.status = s));
    api.contentStatus().then((c) => (this.content = c)).catch(() => {});
    on<ContentStatus>('content-status', (c) => (this.content = c));
    on('index-changed', () => {
      this.bumpIndex();
      this.refreshVolumes();
    });
    on<Settings['appearance']>('appearance', (a) => {
      if (this.settings) this.settings.appearance = a;
      this.applyAppearance();
    });
    on<string>('open-query', (q) => this.openSearch(q, true));
    // Disque branché à chaud : la liste des volumes des paramètres a changé.
    on<Settings>('settings-changed', (s) => {
      if (this.settings) this.settings.volumes = s.volumes;
      this.refreshVolumes();
    });
    matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => this.applyAppearance());
  }

  private restoreTabs() {
    const saved = this.settings?.tabs as { tabs?: Tab[]; active?: string } | null;
    const tabs = Array.isArray(saved?.tabs)
      ? saved!.tabs.filter((t) => t && typeof t.id === 'string' && typeof t.kind === 'string')
      : [];
    if (tabs.length) {
      this.tabs = tabs.map((t) => ({ ...this.blank(t.kind), ...t, filters: { ...emptyFilters(), ...t.filters } }));
      this.activeId = tabs.some((t) => t.id === saved?.active) ? saved!.active! : tabs[0].id;
    } else {
      const home = this.blank('home');
      this.tabs = [home];
      this.activeId = home.id;
    }
  }

  applyAppearance() {
    const a = this.settings?.appearance ?? { theme: 'light', accent: 0, density: 'comfy' };
    const dark = a.theme === 'dark' || (a.theme === 'system' && matchMedia('(prefers-color-scheme: dark)').matches);
    const root = document.documentElement;
    root.dataset.theme = dark ? 'dark' : 'light';
    root.dataset.density = a.density;
    const acc = ACCENTS[a.accent] ?? ACCENTS[0];
    root.style.setProperty('--accent', dark ? acc.dark : acc.light);
  }

  blank(kind: TabKind): Tab {
    const base: Tab = {
      id: newId(),
      kind,
      query: '',
      filters: emptyFilters(),
      sort: 'name',
      desc: false,
      view: 'list',
      details: true,
    };
    if (kind === 'captures') {
      const s = this.settings?.saved.find((x) => x.view === 'captures');
      const filters = { ...emptyFilters(), ...(s?.filters ?? {}) };
      return { ...base, query: s?.query ?? 'chemin:Captures ext:png;jpg', filters, savedId: s?.id, sort: 'mtime', desc: true, zoom: 150 };
    }
    if (kind === 'big') {
      const s = this.settings?.saved.find((x) => x.view === 'big');
      const filters = { ...emptyFilters(), ...(s?.filters ?? {}) };
      return { ...base, query: s?.query ?? 'taille:>1go', filters, savedId: s?.id, sort: 'size', desc: true };
    }
    if (kind === 'search') return { ...base, sort: 'mtime', desc: true };
    return base;
  }

  title(t: Tab): string {
    switch (t.kind) {
      case 'home':
        return 'Nouvelle recherche';
      case 'search':
        return t.query.trim() || 'Tous les fichiers';
      case 'captures':
        return this.settings?.saved.find((s) => s.id === t.savedId)?.label ?? "Captures d'écran";
      case 'big':
        return 'Gros fichiers';
      case 'dupes':
        return 'Doublons';
      case 'settings':
        return 'Paramètres';
    }
  }

  activate(id: string) {
    this.activeId = id;
    this.persist();
  }

  /** Ouvre un onglet ; les vues uniques (paramètres, doublons…) sont réutilisées. */
  open(kind: TabKind, patch: Partial<Tab> = {}): Tab {
    if (kind === 'settings' || kind === 'dupes' || kind === 'big' || kind === 'captures') {
      const existing = this.tabs.find((t) => t.kind === kind && (!patch.savedId || t.savedId === patch.savedId));
      if (existing) {
        Object.assign(existing, patch);
        this.activate(existing.id);
        return existing;
      }
    }
    const t = { ...this.blank(kind), ...patch };
    const idx = this.tabs.findIndex((x) => x.id === this.activeId);
    this.tabs.splice(idx + 1, 0, t);
    this.activate(t.id);
    return this.tabs.find((x) => x.id === t.id)!;
  }

  /** Lance une recherche : l'onglet « Nouvel onglet » courant devient un onglet de recherche. */
  openSearch(query: string, newTab = false, patch: Partial<Tab> = {}) {
    const cur = this.active;
    if (!newTab && cur && (cur.kind === 'home' || cur.kind === 'search')) {
      Object.assign(cur, { ...this.blank('search'), id: cur.id, ...patch, query, kind: 'search' });
      this.persist();
    } else {
      this.open('search', { ...patch, query });
    }
    if (query.trim()) api.recentQueryAdd(query).catch(() => {});
  }

  update(id: string, patch: Partial<Tab>) {
    const t = this.tabs.find((x) => x.id === id);
    if (t) Object.assign(t, patch);
    this.persist();
  }

  /** Libellé du raccourci d'une action (« Ctrl + F »), vide s'il n'y en a pas ou s'il est indisponible. */
  keyLabel(action: string, sep = ' + '): string {
    void this.layoutReady;
    const s = this.settings?.shortcuts.find((x) => x.action === action);
    if (!s || this.shortcutErrors.some((e) => e.action === action)) return '';
    return shortcutLabel(s, sep);
  }

  /** Rouvre le dernier onglet fermé. */
  reopen() {
    const t = this.closed.pop();
    if (!t) return;
    const idx = this.tabs.findIndex((x) => x.id === this.activeId);
    this.tabs.splice(idx + 1, 0, { ...t, id: newId() });
    this.activate(this.tabs[idx + 1].id);
  }

  /** Active le n-ième onglet (Ctrl+1…8) ; 9 = le dernier. */
  goto(n: number) {
    const t = n >= 9 ? this.tabs[this.tabs.length - 1] : this.tabs[n - 1];
    if (t) this.activate(t.id);
  }

  /** Déplace un onglet (glisser-déposer dans la barre de titre). */
  moveTab(id: string, to: number) {
    const from = this.tabs.findIndex((t) => t.id === id);
    if (from < 0 || to === from) return;
    const [t] = this.tabs.splice(from, 1);
    this.tabs.splice(Math.max(0, Math.min(this.tabs.length, to)), 0, t);
    this.persist();
  }

  close(id: string) {
    const i = this.tabs.findIndex((t) => t.id === id);
    if (i < 0) return;
    const gone = this.tabs[i];
    if (gone.kind !== 'home') this.closed = [...this.closed.slice(-19), $state.snapshot(gone) as Tab];
    api.closeTab(id).catch(() => {});
    this.tabs.splice(i, 1);
    if (!this.tabs.length) this.tabs.push(this.blank('home'));
    if (this.activeId === id) this.activeId = this.tabs[Math.min(i, this.tabs.length - 1)].id;
    this.persist();
  }

  cycle(dir: 1 | -1) {
    const i = this.tabs.findIndex((t) => t.id === this.activeId);
    const n = this.tabs.length;
    this.activate(this.tabs[(i + dir + n) % n].id);
  }

  toast(text: string, kind: Toast['kind'] = 'info') {
    const id = Date.now() + Math.random();
    this.toasts.push({ id, text, kind });
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), kind === 'error' ? 6000 : 3500);
  }

  /** Démarre le service FindWren (Windows demande l'autorisation). */
  async startService() {
    try {
      await api.serviceStart();
      this.toast('Démarrage du service…');
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async saveSettings(next: Settings) {
    this.settings = next;
    this.applyAppearance();
    try {
      await api.settingsSet($state.snapshot(next) as Settings);
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }
}

export const store = new AppStore();

export { matchKeys, prettyKeys } from './keys';
