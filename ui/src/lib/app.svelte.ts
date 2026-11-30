// État global de la fenêtre principale : onglets, paramètres, état de l'index.
import { api, on, type Filters, type IndexStatus, type Settings, type SideVolume, type SortKey } from './api';
import { ACCENTS } from './filetypes';
import { debounce } from './format';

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
  volumes = $state<SideVolume[]>([]);
  toasts = $state<Toast[]>([]);
  /** Incrémenté quand l'index change (regroupé), pour relancer les recherches affichées. */
  indexVersion = $state(0);
  maximized = $state(false);
  /** Message central du pied de page, fourni par la vue active. */
  footer = $state('');

  active = $derived(this.tabs.find((t) => t.id === this.activeId) ?? this.tabs[0]);

  private persist = debounce(() => {
    api.tabsSave({ tabs: $state.snapshot(this.tabs), active: this.activeId }).catch(() => {});
  }, 800);

  private bumpIndex = debounce(() => {
    this.indexVersion++;
  }, 700);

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
    api.indexStatus().then((s) => (this.status = s)).catch(() => {});
    api.volumes().then((v) => (this.volumes = v)).catch(() => {});

    on<IndexStatus>('index-status', (s) => (this.status = s));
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
      return { ...base, query: s?.query ?? 'chemin:Captures ext:png;jpg', savedId: s?.id, sort: 'mtime', desc: true, zoom: 150 };
    }
    if (kind === 'big') {
      const s = this.settings?.saved.find((x) => x.view === 'big');
      return { ...base, query: s?.query ?? 'taille:>1go', savedId: s?.id, sort: 'size', desc: true };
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

  close(id: string) {
    const i = this.tabs.findIndex((t) => t.id === id);
    if (i < 0) return;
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

/** Correspondance d'un raccourci au format « Ctrl+Shift+C ». */
export function matchKeys(e: KeyboardEvent, keys: string): boolean {
  if (!keys) return false;
  const parts = keys.split('+').map((p) => p.trim().toLowerCase());
  const key = parts.pop() ?? '';
  const want = {
    ctrl: parts.includes('ctrl') || parts.includes('cmdorctrl') || parts.includes('control'),
    shift: parts.includes('shift') || parts.includes('maj'),
    alt: parts.includes('alt'),
  };
  if (e.ctrlKey !== want.ctrl || e.shiftKey !== want.shift || e.altKey !== want.alt) return false;
  const k = e.key.toLowerCase();
  const alias: Record<string, string> = { enter: 'enter', entrée: 'enter', space: ' ', espace: ' ', tab: 'tab', escape: 'escape' };
  return k === (alias[key] ?? key);
}

/** Affichage français d'une combinaison : « Ctrl + Maj + C ». */
export function prettyKeys(keys: string): string[] {
  const map: Record<string, string> = { shift: 'Maj', space: 'Espace', enter: 'Entrée', cmdorctrl: 'Ctrl', control: 'Ctrl', escape: 'Échap' };
  return keys
    .split('+')
    .map((k) => k.trim())
    .filter(Boolean)
    .map((k) => map[k.toLowerCase()] ?? (k.length === 1 ? k.toUpperCase() : k));
}
