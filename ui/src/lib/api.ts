// Accès aux commandes Rust et types partagés avec le moteur.
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export type Category = 'other' | 'doc' | 'img' | 'audio' | 'video' | 'code' | 'arc' | 'app' | 'dir';
export type BigCategory = 'arc' | 'vm' | 'sys' | 'game' | 'video' | 'iso' | 'other';
export type SortKey = 'name' | 'path' | 'size' | 'mtime' | 'ctime' | 'ext' | 'type' | 'attrib' | 'relevance';

export interface Filters {
  types: Category[];
  size: string | null;
  modified: string | null;
  within: string | null;
  kind?: string | null;
}

export interface Row {
  id: number;
  name: string;
  dir: string;
  path: string;
  size: number;
  mtime: number;
  ctime: number;
  is_dir: boolean;
  hidden: boolean;
  system: boolean;
  ext: string;
  cat: Category;
  big: BigCategory;
  managed: boolean;
  hl: [number, number] | null;
  volume: string;
}

export interface SearchResponse {
  total: number;
  counts: Record<Category, number>;
  elapsedMs: number;
  cancelled: boolean;
  contentUnavailable: boolean;
  error: string | null;
}

export interface VolumeStatus {
  key: string;
  label: string;
  state: 'waiting' | 'indexing' | 'live' | 'periodic' | 'offline' | 'error';
  mode: 'usn' | 'scan';
  entries: number;
  progress: number;
  error: string | null;
}

export interface IndexStatus {
  state: 'loading' | 'indexing' | 'ready';
  entries: number;
  volumes: VolumeStatus[];
  lastChange: number;
  dbBytes: number;
  admin: boolean;
}

export interface SideVolume {
  key: string;
  label: string;
  network: boolean;
  removable: boolean;
  total: number;
  used: number;
  pct: number;
}

export type DriveKind = 'fixed' | 'removable' | 'network' | 'other';

/** Partage réseau ayant un identifiant enregistré (le mot de passe ne quitte jamais le moteur). */
export interface ShareCred {
  share: string;
  user: string;
}

export interface VolumeConfig {
  key: string;
  label: string;
  enabled: boolean;
  kind: DriveKind;
  fs: string;
  rescan_minutes: number;
}

export interface Exclusion {
  kind: 'pattern' | 'folder';
  value: string;
}

export interface Shortcut {
  action: string;
  label: string;
  keys: string;
  global: boolean;
}

export interface SavedSearch {
  id: string;
  label: string;
  query: string;
  view: 'search' | 'captures' | 'big' | 'dupes';
  /** Filtres enregistrés avec la requête (dossier cible « Dans »…). */
  filters?: Filters | null;
}

export interface Settings {
  version: number;
  volumes: VolumeConfig[];
  options: {
    start_with_windows: boolean;
    include_hidden: boolean;
    index_content: boolean;
    compute_hashes: boolean;
    close_to_tray: boolean;
    index_new_drives: boolean;
    allow_system_changes: boolean;
  };
  exclusions: Exclusion[];
  shortcuts: Shortcut[];
  appearance: { theme: 'light' | 'dark' | 'system'; accent: number; density: 'comfy' | 'compact' };
  saved: SavedSearch[];
  tabs: unknown;
  /** Préférences d'affichage de l'interface (colonnes…). */
  ui: { columns?: unknown } | null;
  recent_queries: { query: string; at: number }[];
  recent_files: { path: string; at: number }[];
}

export interface DupCopy {
  id: number;
  path: string;
  mtime: number;
}

export interface DupGroup {
  name: string;
  ext: string;
  size: number;
  copies: DupCopy[];
}

export interface DupesSnapshot {
  running: boolean;
  paused: boolean;
  mode: 'hash' | 'name';
  done: number;
  total: number;
  groups: DupGroup[];
  finishedAt: number;
  error: string | null;
}

export interface ContentStatus {
  enabled: boolean;
  running: boolean;
  done: number;
  total: number;
  documents: number;
  error: string | null;
}

export interface BatchReport {
  done: string[];
  failed: [string, string][];
  warnings: [string, string][];
}

export interface DeleteCheck {
  /** Lecteur sans corbeille : la suppression serait définitive. */
  permanent: string[];
  /** Éléments protégés, avec la raison. */
  protected: [string, string][];
}

export interface ServiceState {
  /** `service` : moteur dans le service Windows ; `local` : moteur intégré à l'application. */
  mode: 'service' | 'local';
  connected: boolean;
  /** Première connexion au service en cours (juste après le lancement). */
  connecting: boolean;
  installed: boolean;
}

export interface ShortcutError {
  action: string;
  keys: string;
  message: string;
}

export const api = {
  search: (req: { tab: string; query: string; filters: Filters; sort: SortKey; desc: boolean }) =>
    invoke<SearchResponse>('search', { req }),
  rows: (tab: string, offset: number, limit: number) => invoke<Row[]>('rows', { tab, offset, limit }),
  closeTab: (tab: string) => invoke<void>('close_tab', { tab }),
  indexStatus: () => invoke<IndexStatus>('index_status'),
  volumes: () => invoke<SideVolume[]>('volumes'),
  settingsGet: () => invoke<Settings>('settings_get'),
  settingsSet: (settings: Settings) => invoke<void>('settings_set', { settings }),
  tabsSave: (tabs: unknown) => invoke<void>('tabs_save', { tabs }),
  recentQueryAdd: (query: string) => invoke<void>('recent_query_add', { query }),
  recentQueriesClear: () => invoke<void>('recent_queries_clear'),
  recentFiles: () => invoke<Row[]>('recent_files'),
  open: (path: string) => invoke<void>('open_path', { path }),
  reveal: (path: string) => invoke<void>('reveal_path', { path }),
  openWith: (path: string) => invoke<void>('open_with', { path }),
  trash: (paths: string[]) => invoke<BatchReport>('trash_paths', { paths }),
  deleteCheck: (paths: string[]) => invoke<DeleteCheck>('delete_check', { paths }),
  deletePaths: (paths: string[]) => invoke<BatchReport>('delete_paths', { paths }),
  shortcutErrors: () => invoke<ShortcutError[]>('shortcut_errors'),
  serviceState: () => invoke<ServiceState>('service_state'),
  serviceStart: () => invoke<void>('service_start'),
  copyFiles: (paths: string[], cut = false) => invoke<void>('copy_files', { paths, cut }),
  showProperties: (path: string) => invoke<void>('show_properties', { path }),
  shellMenu: (paths: string[]) => invoke<void>('shell_menu', { paths }),
  move: (paths: string[], dest: string) => invoke<BatchReport>('move_paths', { paths, dest }),
  rename: (path: string, name: string) => invoke<string>('rename_path', { path, name }),
  copyImage: (path: string) => invoke<void>('copy_image', { path }),
  imageInfo: (path: string) => invoke<{ width: number; height: number } | null>('image_info', { path }),
  rebuildIndex: () => invoke<void>('rebuild_index'),
  exportCsv: (tab: string, dest: string) => invoke<number>('export_csv', { tab, dest }),
  /** Exporte un onglet (ou les chemins donnés) en CSV, TXT ou EFU selon l'extension de `dest`. */
  exportResults: (tab: string, paths: string[] | null, dest: string) => invoke<number>('export_results', { tab, paths, dest }),
  dupesStart: (mode: 'hash' | 'name') => invoke<void>('dupes_start', { mode }),
  dupesCancel: () => invoke<void>('dupes_cancel'),
  dupesState: () => invoke<DupesSnapshot>('dupes_state'),
  contentStatus: () => invoke<ContentStatus>('content_status'),
  networkLocation: (path: string) => invoke<string | null>('network_location', { path }),
  shareConnect: (path: string, user: string, password: string) => invoke<void>('share_connect', { path, user, password }),
  shareForget: (share: string) => invoke<void>('share_forget', { share }),
  sharesList: () => invoke<ShareCred[]>('shares_list'),
  appInfo: () => invoke<{ version: string; platform: string; repository: string }>('app_info'),
  launcherHide: () => invoke<void>('launcher_hide'),
  showMain: (query?: string) => invoke<void>('show_main', { query: query ?? null }),
  quit: () => invoke<void>('quit_app'),
};

export function on<T>(event: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(event, (e) => cb(e.payload));
}
