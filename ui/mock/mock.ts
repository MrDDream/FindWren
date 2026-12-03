// Aperçu dans un navigateur, sans Rust : simule les commandes Tauri avec les données du design.
// Utilisation : `npm run dev` puis ouvrir http://localhost:1420/mock.html (ou mock-launcher.html).
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';

const now = Math.floor(Date.now() / 1000);
const H = 3600;
const D = 86400;
const today = (h: number, m: number) => {
  const d = new Date();
  d.setHours(h, m, 0, 0);
  return Math.floor(d.getTime() / 1000);
};

type Cat = 'doc' | 'img' | 'audio' | 'video' | 'code' | 'arc' | 'app' | 'dir' | 'other';
interface F {
  name: string;
  dir: string;
  size: number;
  mtime: number;
  ctime: number;
  cat: Cat;
  big?: string;
}

const FILES: F[] = [
  { name: 'rapport_annuel_2026.pdf', dir: 'C:\\Users\\moi\\Documents\\Travail', size: 2516582, mtime: today(9, 12), ctime: now - 28 * D, cat: 'doc' },
  { name: 'rapport-serveur.log', dir: 'D:\\Serveurs\\palworld\\logs', size: 13421772, mtime: today(10, 2), ctime: now - 29 * D, cat: 'code' },
  { name: 'Rapport mensuel novembre.docx', dir: 'C:\\Users\\moi\\Documents\\Travail', size: 497664, mtime: today(9, 0) - D + 9 * H, ctime: now - 5 * D, cat: 'doc' },
  { name: 'capture_rapport.png', dir: 'C:\\Users\\moi\\Images\\Captures', size: 862208, mtime: now - 2 * D, ctime: now - 2 * D, cat: 'img' },
  { name: 'docker-compose.yml', dir: 'E:\\Dev\\homelab\\coolify', size: 3072, mtime: now - 3 * D, ctime: now - 88 * D, cat: 'code' },
  { name: 'generate_rapport.py', dir: 'E:\\Dev\\scripts', size: 6144, mtime: now - 9 * D, ctime: now - 47 * D, cat: 'code' },
  { name: 'interview_rapport_final.mp4', dir: 'D:\\Vidéos\\Projets', size: 1288490188, mtime: now - 12 * D, ctime: now - 12 * D, cat: 'video', big: 'video' },
  { name: 'rapport_ventes_T3.xlsx', dir: 'C:\\Users\\moi\\OneDrive\\Compta', size: 1153433, mtime: now - 16 * D, ctime: now - 60 * D, cat: 'doc' },
  { name: 'IMG_2041.jpg', dir: 'C:\\Users\\moi\\Images\\2026\\Étretat', size: 4928307, mtime: now - 21 * D, ctime: now - 21 * D, cat: 'img' },
  { name: 'facture_box_octobre.pdf', dir: 'C:\\Users\\moi\\Documents\\Factures', size: 217088, mtime: now - 27 * D, ctime: now - 27 * D, cat: 'doc' },
  { name: 'rapports', dir: 'D:\\Archives\\2025', size: 0, mtime: now - 59 * D, ctime: now - 680 * D, cat: 'dir' },
  { name: 'rapport_audit_2025.zip', dir: 'D:\\Archives\\2025\\rapports', size: 61131571, mtime: now - 59 * D, ctime: now - 59 * D, cat: 'arc' },
  { name: 'Playlist route.m3u', dir: 'D:\\Musique', size: 2048, mtime: now - 100 * D, ctime: now - 100 * D, cat: 'audio' },
  { name: 'Sauvegardes', dir: 'D:', size: 0, mtime: now - 120 * D, ctime: now - 900 * D, cat: 'dir' },
  { name: 'Rapport de stage.odt', dir: 'C:\\Users\\moi\\Documents\\Études', size: 1992294, mtime: now - 535 * D, ctime: now - 560 * D, cat: 'doc' },
  { name: 'sauvegarde_nas_2026-11.tar.zst', dir: 'D:\\Sauvegardes\\NAS', size: 120795955200, mtime: now - 1 * D, ctime: now - D, cat: 'arc', big: 'arc' },
  { name: 'win11-dev.vhdx', dir: 'D:\\VM\\Windows11', size: 68719476736, mtime: now, ctime: now - 200 * D, cat: 'other', big: 'vm' },
  { name: 'docker-desktop-data.vhdx', dir: 'C:\\Users\\moi\\AppData\\Local\\Docker\\wsl', size: 41016937267, mtime: now, ctime: now - 300 * D, cat: 'other', big: 'vm' },
  { name: 'Pal-Windows.pak', dir: 'E:\\Jeux\\Palworld\\Pal\\Content\\Paks', size: 24051816857, mtime: now - 12 * D, ctime: now - 90 * D, cat: 'other', big: 'game' },
  { name: 'pagefile.sys', dir: 'C:', size: 17179869184, mtime: now, ctime: now - 400 * D, cat: 'other', big: 'sys' },
  { name: 'photos_2025.zip', dir: 'D:\\Archives', size: 15783876608, mtime: now - 70 * D, ctime: now - 70 * D, cat: 'arc', big: 'arc' },
  { name: 'Windows11_24H2_x64.iso', dir: 'C:\\Users\\moi\\Downloads', size: 7301444403, mtime: now - 40 * D, ctime: now - 40 * D, cat: 'other', big: 'iso' },
  { name: 'Vacances Étretat 2026.mkv', dir: 'D:\\Vidéos', size: 9019431321, mtime: now - 80 * D, ctime: now - 80 * D, cat: 'video', big: 'video' },
];

for (let i = 0; i < 11; i++) {
  const t = now - [0.1, 0.3, 0.6, 1.2, 2, 3, 4.5, 8, 10, 12, 15][i] * D;
  const d = new Date(t * 1000);
  const p = (n: number) => String(n).padStart(2, '0');
  FILES.push({
    name: `Capture d'écran ${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}.png`,
    dir: 'C:\\Users\\moi\\Images\\Captures',
    size: 400000 + i * 87000,
    mtime: t,
    ctime: t,
    cat: 'img',
  });
}

const ext = (n: string, dir: boolean) => (dir ? '' : n.includes('.') ? n.split('.').pop()!.toLowerCase() : '');
let ids = 1;
const ROWS = FILES.map((f) => {
  const isDir = f.cat === 'dir';
  return {
    id: ids++,
    name: f.name,
    dir: f.dir,
    path: `${f.dir}\\${f.name}`,
    size: f.size,
    mtime: f.mtime,
    ctime: f.ctime,
    is_dir: isDir,
    hidden: false,
    system: f.name === 'pagefile.sys',
    ext: ext(f.name, isDir),
    cat: f.cat,
    big: f.big ?? 'other',
    managed: f.name === 'pagefile.sys',
    hl: null as [number, number] | null,
    volume: f.dir.slice(0, 2),
  };
});

const results = new Map<string, typeof ROWS>();
const virtualTotals = new Map<string, number>();

function runSearch(req: { tab: string; query: string; filters: { types: Cat[]; size: string | null; within: string | null; kind?: string | null }; sort: string; desc: boolean }) {
  const t0 = performance.now();
  const words: string[] = [];
  let size: [number, number] | null = null;
  const exts: string[] = [];
  const paths: string[] = [];
  for (const tok of req.query.toLowerCase().split(/\s+/).filter(Boolean)) {
    if (tok.startsWith('taille:>')) size = [parseFloat(tok.slice(8)) * 1024 ** 3, Infinity];
    else if (tok.startsWith('ext:')) exts.push(...tok.slice(4).split(';'));
    else if (tok.startsWith('chemin:')) paths.push(tok.slice(7));
    else words.push(tok);
  }
  // « beaucoup » : 5 millions de résultats générés à la demande (essai des très longues listes).
  if (words.includes('beaucoup')) {
    virtualTotals.set(req.tab, 5_000_000);
    return { total: 5_000_000, counts: { doc: 5_000_000 }, elapsedMs: 210, cancelled: false, contentUnavailable: false, error: null };
  }
  virtualTotals.delete(req.tab);
  let rows = ROWS.filter(
    (r) =>
      words.every((w) => r.name.toLowerCase().includes(w)) &&
      (!size || (r.size >= size[0] && !r.is_dir)) &&
      (!exts.length || exts.includes(r.ext)) &&
      paths.every((p) => r.dir.toLowerCase().includes(p)) &&
      (!req.filters.within || r.path.toLowerCase().startsWith(req.filters.within.toLowerCase())) &&
      (req.filters.kind !== 'files' || !r.is_dir) &&
      (req.filters.kind !== 'dirs' || r.is_dir),
  );
  const counts: Record<string, number> = {};
  for (const r of rows) counts[r.cat] = (counts[r.cat] ?? 0) + 1;
  if (req.filters.types.length) rows = rows.filter((r) => req.filters.types.includes(r.cat));
  const key = req.sort === 'relevance' ? 'mtime' : req.sort;
  const val = (r: (typeof ROWS)[number]) => (key === 'name' ? r.name.toLowerCase() : key === 'path' ? r.dir.toLowerCase() : key === 'size' ? r.size : r.mtime);
  rows = rows.slice().sort((a, b) => (val(a) < val(b) ? -1 : val(a) > val(b) ? 1 : 0) * (req.desc || req.sort === 'relevance' ? -1 : 1));
  const w = words[0];
  rows = rows.map((r) => {
    const k = w ? r.name.toLowerCase().indexOf(w) : -1;
    return { ...r, hl: k >= 0 ? ([k, k + w.length] as [number, number]) : null };
  });
  results.set(req.tab, rows);
  return { total: rows.length, counts, elapsedMs: performance.now() - t0 + 2, cancelled: false, contentUnavailable: false, error: null };
}

const settings = {
  volumes: [
    { key: 'C:', label: 'Système (C:)', enabled: true, kind: 'fixed', fs: 'NTFS', rescan_minutes: 15 },
    { key: 'D:', label: 'Données (D:)', enabled: true, kind: 'fixed', fs: 'NTFS', rescan_minutes: 15 },
    { key: 'E:', label: 'Dev (E:)', enabled: true, kind: 'fixed', fs: 'NTFS', rescan_minutes: 15 },
    { key: 'F:', label: 'Clé USB (F:)', enabled: false, kind: 'removable', fs: 'exFAT', rescan_minutes: 15 },
    { key: '\\\\NAS\\docker', label: 'NAS · docker', enabled: true, kind: 'network', fs: 'SMB', rescan_minutes: 15 },
  ],
  options: { start_with_windows: true, include_hidden: false, index_content: false, compute_hashes: true, close_to_tray: true },
  exclusions: [
    { kind: 'folder', value: 'C:\\Windows\\WinSxS' },
    { kind: 'folder', value: 'C:\\$Recycle.Bin' },
    { kind: 'pattern', value: '**\\node_modules' },
    { kind: 'pattern', value: '**\\.git' },
    { kind: 'pattern', value: '*.tmp' },
  ],
  shortcuts: [
    { action: 'launcher', label: 'Ouvrir la recherche rapide', keys: 'Alt+Space', global: true },
    { action: 'newTab', label: 'Nouvel onglet', keys: 'Ctrl+T', global: false },
    { action: 'closeTab', label: "Fermer l'onglet", keys: 'Ctrl+W', global: false },
    { action: 'focusSearch', label: 'Aller au champ de recherche', keys: 'Ctrl+F', global: false },
    { action: 'reveal', label: "Ouvrir l'emplacement du fichier", keys: 'Ctrl+Enter', global: false },
    { action: 'copyPath', label: 'Copier le chemin complet', keys: 'Ctrl+Shift+C', global: false },
    { action: 'toggleDetails', label: 'Afficher ou masquer les détails', keys: 'Ctrl+D', global: false },
  ],
  appearance: { theme: new URLSearchParams(location.search).get('theme') ?? 'light', accent: 0, density: 'comfy' },
  saved: [
    { id: 'captures', label: "Captures d'écran", query: 'chemin:Captures ext:png;jpg;jpeg;webp;gif;bmp', view: 'captures' },
    { id: 'gros', label: 'Gros fichiers (> 1 Go)', query: 'taille:>1go', view: 'big' },
    { id: 'doublons', label: 'Doublons probables', query: '', view: 'dupes' },
  ],
  tabs: (() => {
    const v = new URLSearchParams(location.search).get('view') ?? 'search';
    const base = { filters: { types: [], size: null, modified: null, within: null, kind: null }, view: 'list', details: true };
    const tabs = [
      { id: 'a', kind: 'search', query: 'rapport', sort: 'mtime', desc: true, ...base },
      { id: 'b', kind: 'captures', query: 'chemin:Captures ext:png;jpg;jpeg;webp;gif;bmp', savedId: 'captures', sort: 'mtime', desc: true, zoom: 150, ...base },
      { id: 'c', kind: 'big', query: 'taille:>1go', savedId: 'gros', sort: 'size', desc: true, ...base },
      { id: 'd', kind: 'dupes', query: '', sort: 'name', desc: false, ...base },
    ];
    const extra: Record<string, object> = {
      home: { id: 'e', kind: 'home', query: '', sort: 'name', desc: false, ...base },
      settings: { id: 'f', kind: 'settings', query: '', sort: 'name', desc: false, section: new URLSearchParams(location.search).get('section') ?? 'index', ...base },
      grid: { ...tabs[0], view: 'grid' },
    };
    if (v === 'grid') tabs[0] = extra.grid as (typeof tabs)[0];
    const all = extra[v] && v !== 'grid' ? [...tabs, extra[v]] : tabs;
    const active = { search: 'a', grid: 'a', captures: 'b', big: 'c', dupes: 'd', home: 'e', settings: 'f' }[v] ?? 'a';
    return { tabs: all, active };
  })(),
  recent_queries: [
    { query: 'rapport', at: now - 300 },
    { query: 'taille:>1go', at: now - 3 * H },
    { query: 'docker-compose.yml', at: now - D },
    { query: 'facture ext:pdf modif:mois', at: now - D - H },
    { query: '*.iso', at: now - 3 * D },
  ],
  recent_files: [],
};

const dupes = {
  running: false,
  paused: false,
  mode: 'hash',
  done: 0,
  total: 0,
  finishedAt: now,
  error: null,
  groups: [
    { name: 'Vacances Étretat 2026.mkv', ext: 'mkv', size: 9019431321, copies: [{ id: 1, path: 'D:\\Vidéos\\Vacances Étretat 2026.mkv', mtime: now - 80 * D }, { id: 2, path: 'E:\\Montage\\rushes\\Vacances Étretat 2026.mkv', mtime: now - 60 * D }] },
    { name: 'ubuntu-26.04-live-server-amd64.iso', ext: 'iso', size: 3328599654, copies: [{ id: 3, path: 'C:\\Users\\moi\\Downloads\\ubuntu-26.04-live-server-amd64.iso', mtime: now - 30 * D }, { id: 4, path: 'D:\\ISO\\ubuntu-26.04-live-server-amd64.iso', mtime: now - 20 * D }] },
    { name: 'IMG_2041.jpg', ext: 'jpg', size: 4928307, copies: [{ id: 5, path: 'C:\\Users\\moi\\Images\\2026\\Étretat\\IMG_2041.jpg', mtime: now - 21 * D }, { id: 6, path: 'D:\\Sauvegardes\\Téléphone\\DCIM\\Camera\\IMG_2041.jpg', mtime: now - 20 * D }, { id: 7, path: 'C:\\Users\\moi\\Downloads\\IMG_2041.jpg', mtime: now - 2 * D }] },
    { name: 'rapport_annuel_2026.pdf', ext: 'pdf', size: 2516582, copies: [{ id: 8, path: 'C:\\Users\\moi\\Documents\\Travail\\rapport_annuel_2026.pdf', mtime: now - 3 * H }, { id: 9, path: 'C:\\Users\\moi\\Downloads\\rapport_annuel_2026.pdf', mtime: now - H }] },
    { name: 'setup_coolify.sh', ext: 'sh', size: 4096, copies: [{ id: 10, path: 'E:\\Dev\\homelab\\coolify\\setup_coolify.sh', mtime: now - 50 * D }, { id: 11, path: 'E:\\Dev\\scripts\\setup_coolify.sh', mtime: now - 40 * D }, { id: 12, path: '\\\\NAS\\docker\\scripts\\setup_coolify.sh', mtime: now - 10 * D }] },
  ],
};

const GB = 1024 ** 3;
const shares: { share: string; user: string }[] = [{ share: '\\\\NAS\\docker', user: 'moi' }];
mockWindows(location.pathname.includes('launcher') ? 'launcher' : 'main');
// Vignettes : pas de protocole thumb:// dans le navigateur (l'image échoue, l'icône prend le relais).
(window as unknown as { __TAURI_INTERNALS__: Record<string, unknown> }).__TAURI_INTERNALS__.convertFileSrc = (p: string, proto = 'asset') =>
  `${proto}://localhost/${encodeURIComponent(p)}`;
mockIPC(
  (cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    switch (cmd) {
      case 'settings_get':
        return structuredClone(settings);
      case 'index_status':
        return {
          state: 'ready',
          entries: 2_481_302,
          lastChange: now - 2,
          dbBytes: 148 * 1024 * 1024,
          admin: true,
          volumes: [
            { key: 'C:', label: 'Système (C:)', state: 'live', mode: 'usn', entries: 1_204_311, progress: 0, error: null },
            { key: 'D:', label: 'Données (D:)', state: 'live', mode: 'usn', entries: 802_144, progress: 0, error: null },
            { key: 'E:', label: 'Dev (E:)', state: 'live', mode: 'usn', entries: 401_902, progress: 0, error: null },
            { key: '\\\\NAS\\docker', label: 'NAS · docker', state: 'periodic', mode: 'scan', entries: 72_945, progress: 0, error: null },
          ],
        };
      case 'volumes':
        return [
          { key: 'C:', label: 'Système (C:)', network: false, removable: false, total: 1000 * GB, used: 612 * GB, pct: 61 },
          { key: 'D:', label: 'Données (D:)', network: false, removable: false, total: 2048 * GB, used: 1434 * GB, pct: 70 },
          { key: 'E:', label: 'Dev (E:)', network: false, removable: false, total: 500 * GB, used: 220 * GB, pct: 44 },
          { key: '\\\\NAS\\docker', label: 'NAS · docker', network: true, removable: false, total: 4096 * GB, used: 2150 * GB, pct: 52 },
        ];
      case 'search':
        return runSearch(a.req as Parameters<typeof runSearch>[0]);
      case 'rows': {
        const vt = virtualTotals.get(a.tab as string);
        if (vt) {
          const off = a.offset as number;
          const n = Math.max(0, Math.min(a.limit as number, vt - off));
          return Array.from({ length: n }, (_, k) => ({
            ...ROWS[0],
            id: off + k,
            name: `fichier ${String(off + k).padStart(7, '0')}.txt`,
            path: `C:\\Données\\fichier ${off + k}.txt`,
            hl: null,
          }));
        }
        const rows = results.get(a.tab as string) ?? [];
        return rows.slice(a.offset as number, (a.offset as number) + (a.limit as number));
      }
      case 'recent_files':
        return ROWS.slice(0, 5);
      case 'dupes_state':
        return dupes;
      case 'network_location':
        return String(a.path).startsWith('\\\\') ? String(a.path) : null;
      case 'share_connect':
        return new Promise((ok, ko) =>
          setTimeout(() => (a.password === 'faux' ? ko('Identifiant ou mot de passe incorrect') : ok(shares.push({ share: String(a.path), user: String(a.user) }))), 600),
        );
      case 'share_forget':
        return null;
      case 'shares_list':
        return shares;
      case 'content_status':
        return { enabled: false, running: false, done: 0, total: 0, documents: 0, error: null };
      case 'app_info':
        return { version: '0.1.0', platform: 'windows', repository: 'https://github.com/MrDDream/FindWren' };
      case 'image_info':
        return { width: 1920, height: 1080 };
      case 'shortcut_errors':
        return [];
      case 'service_state':
        return { mode: 'service', connected: true, connecting: false, installed: true };
      case 'export_results':
        return (results.get(a.tab as string) ?? []).length;
      case 'copy_files':
      case 'show_properties':
      case 'shell_menu':
      case 'plugin:drag|start_drag':
        return null;
      case 'delete_check': {
        const paths = (a.paths as string[]) ?? [];
        return {
          permanent: paths.filter((p) => p.startsWith('\\\\')),
          protected: paths.filter((p) => /^C:\\Windows/i.test(p)).map((p) => [p, 'Élément protégé de Windows ou d\'un programme installé']),
        };
      }
      case 'trash_paths':
      case 'delete_paths':
      case 'move_paths':
        return { done: a.paths ?? [], failed: [], warnings: [] };
      default:
        return null;
    }
  },
  { shouldMockEvents: true },
);
