//! Chef d'orchestre de l'indexation : chargement de l'index enregistré, lecture des volumes,
//! suivi en temps réel (journal USN) ou réanalyses périodiques, sauvegardes.

use std::collections::HashMap;
#[cfg(windows)]
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};

use crate::backend::walk::{self, ScanOptions};
use crate::config::{Paths, Settings, VolumeConfig};
use crate::exclusions::Exclusions;
use crate::index::{Index, VolumeInfo, VolumeKind};
use crate::volumes::DriveKind;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VolumeStatus {
    pub key: String,
    pub label: String,
    /// `waiting`, `indexing`, `live`, `periodic`, `offline`, `error`.
    pub state: String,
    /// `usn` (temps réel) ou `scan` (analyse complète).
    pub mode: String,
    pub entries: usize,
    pub progress: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct IndexStatus {
    /// `loading`, `indexing`, `ready`.
    pub state: String,
    pub entries: usize,
    pub volumes: Vec<VolumeStatus>,
    /// Dernière modification prise en compte (secondes Unix).
    pub last_change: i64,
    /// Taille de l'index enregistré sur disque.
    pub db_bytes: u64,
    /// Lecture directe NTFS possible (droits administrateur).
    pub admin: bool,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    /// L'état de l'indexation a changé.
    Status(IndexStatus),
    /// Le contenu de l'index a changé (les recherches affichées peuvent être relancées).
    Changed,
}

type Emit = Arc<dyn Fn(EngineEvent) + Send + Sync>;

struct Worker {
    key: String,
    cfg: VolumeConfig,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

/// Enregistrement de l'index : au plus tard après ce délai s'il a changé…
const SAVE_EVERY: Duration = Duration::from_secs(30 * 60);
/// … ou dès que ce nombre de changements est atteint.
const SAVE_AFTER_CHANGES: u64 = 50_000;

pub struct Engine {
    pub index: Arc<RwLock<Index>>,
    pub paths: Paths,
    status: Mutex<IndexStatus>,
    emit: Emit,
    exclusions: RwLock<Arc<Exclusions>>,
    /// Dossiers de FindWren seuls : leurs créations suivies en temps réel ne sont pas ajoutées à
    /// l'index (vignettes, segments de l'index de contenu…), pour que le compte reste stable.
    #[cfg_attr(not(windows), allow(dead_code))]
    own_data: Exclusions,
    workers: Mutex<Vec<Worker>>,
    dirty: AtomicBool,
    loaded: AtomicBool,
    last_emit: AtomicU64,
    shutdown: AtomicBool,
    pending: Mutex<Option<Settings>>,
    /// Changements depuis la dernière sauvegarde.
    changes: AtomicU64,
    /// Une lecture complète vient de se terminer : à enregistrer sans attendre.
    save_soon: AtomicBool,
    last_save: Mutex<Instant>,
    save_lock: Mutex<()>,
    config_lock: Mutex<()>,
    db_bytes: AtomicU64,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn sleep_unless(cancel: &AtomicBool, d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250).min(end - Instant::now()));
    }
    !cancel.load(Ordering::Relaxed)
}

/// Le dossier existe-t-il ? `None` si la réponse n'arrive pas à temps (partage réseau
/// injoignable : Windows peut mettre plusieurs dizaines de secondes à abandonner).
pub fn dir_exists(path: &str, timeout: Duration) -> Option<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    let p = path.to_owned();
    std::thread::Builder::new()
        .name("findwren-presence".into())
        .spawn(move || {
            let _ = tx.send(Path::new(&p).is_dir());
        })
        .ok()?;
    rx.recv_timeout(timeout).ok()
}

fn is_present(path: &str) -> bool {
    // Racine d'un serveur : présente si ses partages se listent.
    if crate::netshare::server_root(path).is_some() {
        return crate::netshare::list_shares_timeout(path, Duration::from_secs(10)).is_ok_and(|l| !l.is_empty());
    }
    dir_exists(path, Duration::from_secs(10)) == Some(true)
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()).unwrap_or(0)
}

#[cfg(windows)]
enum NtfsExit {
    Cancelled,
    /// Lecture NTFS impossible : analyse classique.
    Fallback,
    /// Volume retiré : attendre son retour.
    Offline,
}

/// Exclusions de l'utilisateur, plus les dossiers de FindWren lui-même (index, contenu, journaux,
/// et le cache de vignettes de chaque utilisateur) : sans cela, chaque vignette créée ou segment
/// d'index écrit ajoutait une entrée et relançait les recherches affichées.
pub fn with_own_data(paths: &Paths, list: &[crate::exclusions::Exclusion]) -> Vec<crate::exclusions::Exclusion> {
    use crate::exclusions::Exclusion;
    let mut all = list.to_vec();
    for dir in [&paths.data, &paths.config] {
        if let Some(d) = dir.to_str() {
            all.push(Exclusion::guess(d));
        }
    }
    all.push(Exclusion::guess(r"**\AppData\Local\FindWren"));
    all
}

impl Engine {
    /// Démarre le moteur : charge l'index enregistré puis lance l'indexation des volumes.
    pub fn start(paths: Paths, settings: &Settings, emit: Emit) -> Arc<Engine> {
        let exclusions = Exclusions::new(&with_own_data(&paths, &settings.exclusions));
        let own_data = Exclusions::new(&with_own_data(&paths, &[]));
        let engine = Arc::new(Engine {
            index: Arc::new(RwLock::new(Index::new())),
            paths,
            status: Mutex::new(IndexStatus {
                state: "loading".into(),
                entries: 0,
                volumes: Vec::new(),
                last_change: 0,
                db_bytes: 0,
                admin: cfg!(not(windows)),
            }),
            emit,
            exclusions: RwLock::new(Arc::new(exclusions)),
            own_data,
            workers: Mutex::new(Vec::new()),
            dirty: AtomicBool::new(false),
            loaded: AtomicBool::new(false),
            last_emit: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            pending: Mutex::new(None),
            changes: AtomicU64::new(0),
            save_soon: AtomicBool::new(false),
            last_save: Mutex::new(Instant::now()),
            save_lock: Mutex::new(()),
            config_lock: Mutex::new(()),
            db_bytes: AtomicU64::new(0),
        });
        let e = engine.clone();
        let settings = settings.clone();
        std::thread::Builder::new()
            .name("findwren-demarrage".into())
            .spawn(move || {
                let t0 = Instant::now();
                e.db_bytes.store(dir_size(&e.paths.index_dir()), Ordering::Relaxed);
                match Index::load_dir(&e.paths.index_dir()) {
                    Ok(mut idx) => {
                        let ex = e.exclusions.read().clone();
                        let ids: Vec<u16> = idx.volumes().map(|(i, _)| i).collect();
                        for id in ids {
                            if let Some(v) = idx.volume_mut(id) {
                                ex.apply(v);
                            }
                        }
                        log::info!("index chargé : {} entrées en {:?}", idx.len(), t0.elapsed());
                        *e.index.write() = idx;
                    }
                    Err(err) => log::info!("pas d'index enregistré ({err})"),
                }
                e.loaded.store(true, Ordering::SeqCst);
                e.refresh_status();
                let latest = e.pending.lock().take().unwrap_or(settings);
                e.configure(&latest);
                e.spawn_saver();
            })
            .expect("thread de démarrage");
        engine
    }

    pub fn status(&self) -> IndexStatus {
        self.status.lock().clone()
    }

    fn set_volume_status(&self, key: &str, f: impl FnOnce(&mut VolumeStatus)) {
        {
            let mut st = self.status.lock();
            if let Some(v) = st.volumes.iter_mut().find(|v| v.key == key) {
                f(v);
            }
        }
        self.refresh_status();
    }

    /// Recalcule l'état global et le diffuse.
    fn refresh_status(&self) {
        let (entries, counts): (usize, HashMap<String, usize>) = {
            let idx = self.index.read();
            (
                idx.volumes().filter(|(_, v)| !v.offline).map(|(_, v)| v.live()).sum(),
                idx.volumes().map(|(_, v)| (v.info().key.clone(), v.live())).collect(),
            )
        };
        let snapshot = {
            let mut st = self.status.lock();
            st.entries = entries;
            st.db_bytes = self.db_bytes.load(Ordering::Relaxed);
            for v in &mut st.volumes {
                v.entries = counts.get(&v.key).copied().unwrap_or(0);
            }
            st.state = if !self.loaded.load(Ordering::SeqCst) {
                "loading".into()
            } else if st.volumes.iter().any(|v| v.state == "indexing" || v.state == "waiting") {
                "indexing".into()
            } else {
                "ready".into()
            };
            st.clone()
        };
        (self.emit)(EngineEvent::Status(snapshot));
    }

    /// Signale `n` changements de l'index (l'interface regroupe les notifications rapprochées).
    fn changed(&self, n: u64) {
        self.dirty.store(true, Ordering::Relaxed);
        self.changes.fetch_add(n, Ordering::Relaxed);
        let t = now();
        self.status.lock().last_change = t;
        (self.emit)(EngineEvent::Changed);
        // L'état (nombre d'entrées…) est rediffusé au plus une fois par seconde.
        if self.last_emit.swap(t as u64, Ordering::Relaxed) != t as u64 {
            self.refresh_status();
        }
    }

    /// Applique la configuration sans bloquer l'appelant.
    pub fn configure_async(self: &Arc<Self>, settings: &Settings) {
        let e = self.clone();
        let s = settings.clone();
        let _ = std::thread::Builder::new().name("findwren-configuration".into()).spawn(move || e.configure(&s));
    }

    /// Applique la configuration : démarre, arrête ou relance les volumes, met à jour les exclusions.
    pub fn configure(self: &Arc<Self>, settings: &Settings) {
        if !self.loaded.load(Ordering::SeqCst) {
            // Le thread de démarrage appliquera ces paramètres à la fin du chargement.
            *self.pending.lock() = Some(settings.clone());
            return;
        }
        let _serial = self.config_lock.lock();
        self.update_exclusions(&settings.exclusions);

        let wanted: Vec<VolumeConfig> = settings.volumes.iter().filter(|v| v.enabled).cloned().collect();
        // Arrêt des volumes retirés ou modifiés, hors du verrou des travailleurs (l'attente peut être longue).
        let to_stop: Vec<Worker> = {
            let mut workers = self.workers.lock();
            let (keep, stop): (Vec<Worker>, Vec<Worker>) =
                workers.drain(..).partition(|w| wanted.iter().any(|c| c.key == w.key && *c == w.cfg));
            *workers = keep;
            stop
        };
        for w in &to_stop {
            w.cancel.store(true, Ordering::SeqCst);
        }
        for mut w in to_stop {
            if let Some(h) = w.handle.take() {
                let _ = h.join();
            }
        }
        // Volumes enregistrés mais plus configurés.
        let stale: Vec<String> = self
            .index
            .read()
            .volumes()
            .map(|(_, v)| v.info().key.clone())
            .filter(|k| !wanted.iter().any(|c| &c.key == k))
            .collect();
        if !stale.is_empty() {
            let mut idx = self.index.write();
            for k in &stale {
                idx.remove_volume(k);
            }
            drop(idx);
            self.changed(1);
        }
        {
            let mut st = self.status.lock();
            st.volumes.retain(|v| wanted.iter().any(|c| c.key == v.key));
            for c in &wanted {
                match st.volumes.iter_mut().find(|v| v.key == c.key) {
                    Some(v) => v.label = c.label.clone(),
                    None => st.volumes.push(VolumeStatus {
                        key: c.key.clone(),
                        label: c.label.clone(),
                        state: "waiting".into(),
                        mode: "scan".into(),
                        entries: 0,
                        progress: 0,
                        error: None,
                    }),
                }
            }
            st.volumes.sort_by_key(|v| wanted.iter().position(|c| c.key == v.key));
        }
        let mut workers = self.workers.lock();
        for c in wanted {
            if workers.iter().any(|w| w.key == c.key) {
                continue;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let e = self.clone();
            let cfg = c.clone();
            let cancel2 = cancel.clone();
            let handle = std::thread::Builder::new()
                .name(format!("findwren-{}", c.key))
                .spawn(move || e.run_volume(&cfg, &cancel2))
                .ok();
            workers.push(Worker { key: c.key.clone(), cfg: c, cancel, handle });
        }
        drop(workers);
        self.refresh_status();
    }

    /// Recalcule les exclusions si elles ont changé. Le gros du calcul (chemins de millions
    /// d'entrées) se fait sous verrou de lecture : les recherches continuent pendant ce temps.
    fn update_exclusions(&self, list: &[crate::exclusions::Exclusion]) {
        let new_ex = Arc::new(Exclusions::new(&with_own_data(&self.paths, list)));
        if format!("{:?}", *self.exclusions.read()) == format!("{new_ex:?}") {
            return;
        }
        *self.exclusions.write() = new_ex.clone();
        let ids: Vec<u16> = self.index.read().volumes().map(|(i, _)| i).collect();
        for id in ids {
            let (marks, layout) = {
                let idx = self.index.read();
                match idx.volume(id) {
                    Some(v) => (new_ex.marks(v), idx.layout()),
                    None => continue,
                }
            };
            let mut idx = self.index.write();
            let same = idx.layout() == layout;
            if let Some(v) = idx.volume_mut(id) {
                if same {
                    new_ex.apply_marks(v, &marks);
                } else {
                    new_ex.apply(v);
                }
            }
            idx.bump();
        }
        self.changed(1);
    }

    /// Ajoute à l'index des éléments que FindWren vient de créer (déplacement, copie) sur un volume
    /// sans journal USN, pour qu'ils apparaissent sans attendre la prochaine analyse. Les volumes NTFS
    /// suivis par le journal sont ignorés : le journal s'en charge.
    pub fn notify_created(&self, paths: &[std::path::PathBuf]) {
        struct Node {
            name: String,
            parent: usize,
            flags: u8,
            size: u64,
            mtime: i64,
            ctime: i64,
        }
        fn gather(path: &Path, parent: usize, out: &mut Vec<Node>, depth: usize) {
            if out.len() >= 200_000 {
                return;
            }
            let Ok(md) = std::fs::symlink_metadata(path) else { return };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let mut flags = walk::attr_flags(&md, &name);
            let is_dir = md.is_dir();
            if is_dir {
                flags |= crate::index::flag::DIR;
            }
            let mtime = walk::unix_secs(md.modified());
            let ctime = md.created().map(|t| walk::unix_secs(Ok(t))).unwrap_or(mtime);
            out.push(Node { name, parent, flags, size: if is_dir { 0 } else { md.len() }, mtime, ctime });
            let me = out.len() - 1;
            if is_dir && depth < 64 {
                if let Ok(rd) = std::fs::read_dir(path) {
                    for e in rd.flatten() {
                        gather(&e.path(), me, out, depth + 1);
                    }
                }
            }
        }
        let mut added = 0u64;
        for p in paths {
            let Some(parent) = p.parent() else { continue };
            let target = {
                let idx = self.index.read();
                idx.resolve_path(&parent.to_string_lossy())
                    .filter(|r| idx.volume(r.vol()).is_some_and(|v| v.info().kind == VolumeKind::Scan))
            };
            let Some(target) = target else { continue };
            // Lecture du disque hors verrou, insertion ensuite.
            let mut nodes = Vec::new();
            gather(p, usize::MAX, &mut nodes, 0);
            let ex = self.exclusions();
            let mut idx = self.index.write();
            let Some(v) = idx.volume_mut(target.vol()) else { continue };
            let mut map = Vec::with_capacity(nodes.len());
            for n in &nodes {
                let parent = if n.parent == usize::MAX { target.idx() } else { map[n.parent] };
                let mut flags = n.flags;
                let i = v.push(parent, &n.name, flags, n.size, n.mtime, n.ctime, 0);
                if !ex.is_empty() && ex.matches(&v.path(i)) {
                    flags |= crate::index::flag::EXCLUDED;
                    v.set_flags(i, flags);
                }
                map.push(i);
            }
            added += nodes.len() as u64;
            idx.bump();
        }
        if added > 0 {
            self.changed(added);
        }
    }

    /// Supprime l'index enregistré et relance l'indexation de tous les volumes.
    pub fn rebuild(self: &Arc<Self>, settings: &Settings) {
        self.stop_workers();
        *self.index.write() = Index::new();
        let _ = std::fs::remove_dir_all(self.paths.index_dir());
        self.db_bytes.store(0, Ordering::Relaxed);
        self.status.lock().volumes.clear();
        self.configure(settings);
        (self.emit)(EngineEvent::Changed);
    }

    fn stop_workers(&self) {
        let workers: Vec<Worker> = self.workers.lock().drain(..).collect();
        for w in &workers {
            w.cancel.store(true, Ordering::SeqCst);
        }
        for mut w in workers {
            if let Some(h) = w.handle.take() {
                let _ = h.join();
            }
        }
    }

    /// Arrête tout et enregistre l'index.
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.stop_workers();
        self.save();
    }

    /// Enregistre l'index s'il a changé. La table est sérialisée en mémoire sous verrou de lecture
    /// (une fraction de seconde), puis écrite sur le disque sans bloquer recherches ni mises à jour.
    pub fn save(&self) {
        if !self.loaded.load(Ordering::SeqCst) || !self.dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let _serial = self.save_lock.lock();
        let t0 = Instant::now();
        // Récupère la place des entrées supprimées si elles sont nombreuses.
        if self.index.read().volumes().any(|(_, v)| v.needs_compact()) {
            let n = self.index.write().compact_if_needed();
            if n > 0 {
                log::info!("index compacté : {n} emplacements récupérés");
                (self.emit)(EngineEvent::Changed);
            }
        }
        let data = self.index.read().serialize();
        let res = data.and_then(|d| Index::write_snapshot(&self.paths.index_dir(), &d));
        match res {
            Ok(()) => {
                log::info!("index enregistré en {:?}", t0.elapsed());
                self.changes.store(0, Ordering::Relaxed);
                self.save_soon.store(false, Ordering::Relaxed);
                *self.last_save.lock() = Instant::now();
                self.db_bytes.store(dir_size(&self.paths.index_dir()), Ordering::Relaxed);
            }
            Err(e) => {
                log::warn!("échec de l'enregistrement de l'index : {e}");
                self.dirty.store(true, Ordering::SeqCst);
            }
        }
    }

    fn spawn_saver(self: &Arc<Self>) {
        let e = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("findwren-sauvegarde".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_secs(30));
            match e.upgrade() {
                Some(e) if !e.shutdown.load(Ordering::SeqCst) => {
                    let due = e.save_soon.load(Ordering::Relaxed)
                        || e.changes.load(Ordering::Relaxed) >= SAVE_AFTER_CHANGES
                        || e.last_save.lock().elapsed() >= SAVE_EVERY;
                    if due && e.dirty.load(Ordering::Relaxed) {
                        e.save();
                        e.refresh_status();
                    }
                }
                _ => break,
            }
        });
    }

    fn exclusions(&self) -> Arc<Exclusions> {
        self.exclusions.read().clone()
    }

    fn root_of(cfg: &VolumeConfig) -> String {
        if cfg!(windows) && cfg.key.len() == 2 && cfg.key.ends_with(':') {
            format!("{}\\", cfg.key)
        } else {
            cfg.key.clone()
        }
    }

    /// Le volume est absent : ses entrées sont gardées mais masquées jusqu'à son retour.
    fn mark_offline(&self, key: &str, mode: &str) {
        if self.index.write().set_offline(key, true) {
            self.changed(1);
        }
        self.set_volume_status(key, |v| {
            v.state = "offline".into();
            v.mode = mode.into();
            v.progress = 0;
        });
    }

    /// Ouvre la connexion au partage avec l'identifiant enregistré pour lui, s'il y en a un.
    fn connect_share(&self, share: &str) {
        let creds = crate::netshare::Credentials::load(&self.paths.credentials_file());
        if let Some((user, password)) = creds.find(share) {
            if let Err(e) = crate::netshare::connect(share, &user, &password) {
                log::warn!("{share} : {e}");
            }
        }
    }

    fn mark_online(&self, key: &str) {
        if self.index.write().set_offline(key, false) {
            self.changed(1);
        }
    }

    /// Boucle de vie d'un volume.
    fn run_volume(self: Arc<Self>, cfg: &VolumeConfig, cancel: &AtomicBool) {
        #[cfg(windows)]
        {
            let is_letter = cfg.key.len() == 2 && cfg.key.ends_with(':');
            if is_letter && cfg.fs.eq_ignore_ascii_case("NTFS") && cfg.kind != DriveKind::Network {
                let root = Self::root_of(cfg);
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    match crate::backend::ntfs::Volume::open(&cfg.key) {
                        Ok(vol) => {
                            self.status.lock().admin = true;
                            match self.run_ntfs(cfg, vol, cancel) {
                                NtfsExit::Cancelled => return,
                                NtfsExit::Fallback => break,
                                NtfsExit::Offline => {}
                            }
                        }
                        Err(err) if is_present(&root) => {
                            log::warn!("{} : lecture NTFS directe impossible ({err}), analyse classique", cfg.key);
                            break;
                        }
                        Err(_) => self.mark_offline(&cfg.key, "usn"),
                    }
                    // Attente du retour du volume (clé USB rebranchée…).
                    while !is_present(&root) {
                        if !sleep_unless(cancel, Duration::from_secs(30)) {
                            return;
                        }
                    }
                }
            }
        }
        self.run_scan(cfg, cancel);
    }

    /// Analyse complète. Vrai si l'index du volume a été remplacé.
    fn do_scan(&self, cfg: &VolumeConfig, root: &str, cancel: &AtomicBool) -> bool {
        self.set_volume_status(&cfg.key, |v| {
            v.state = "indexing".into();
            v.mode = "scan".into();
            v.progress = 0;
            v.error = None;
        });
        let ex = self.exclusions();
        let key = cfg.key.clone();
        let progress = |n: usize| self.set_volume_status(&key, |v| v.progress = n);
        let info = VolumeInfo {
            key: cfg.key.clone(),
            kind: VolumeKind::Scan,
            fs: cfg.fs.clone(),
            usn_journal_id: 0,
            next_usn: 0,
            scanned_at: now(),
        };
        let res =
            walk::scan(Path::new(root), info, &ScanOptions { exclusions: &ex, cancel, progress: Some(&progress) });
        match res {
            Ok(out) => {
                let mut v = out.index;
                let old_live = {
                    let idx = self.index.read();
                    idx.volume_id(&cfg.key).and_then(|id| idx.volume(id)).map(|v| v.live())
                };
                // Une analyse gênée par des dossiers illisibles (réseau coupé en cours de route…) qui
                // trouve beaucoup moins d'entrées qu'avant ne remplace pas l'index existant.
                if out.failed_dirs > 0 && old_live.is_some_and(|old| v.live() * 2 < old) {
                    log::warn!(
                        "{} : analyse incomplète ({} dossiers illisibles, {} entrées contre {}), index précédent conservé",
                        cfg.key,
                        out.failed_dirs,
                        v.live(),
                        old_live.unwrap_or(0)
                    );
                    self.set_volume_status(&cfg.key, |s| {
                        s.state = "error".into();
                        s.error = Some(format!(
                            "Analyse incomplète ({} dossiers illisibles) : index précédent conservé",
                            out.failed_dirs
                        ));
                    });
                    return false;
                }
                if out.failed_dirs > 0 {
                    log::info!("{} : {} dossiers illisibles ignorés", cfg.key, out.failed_dirs);
                }
                ex.apply(&mut v);
                let n = v.live() as u64;
                self.index.write().put_volume(v);
                self.save_soon.store(true, Ordering::Relaxed);
                self.changed(n.max(1));
                true
            }
            Err(e) => {
                if !cancel.load(Ordering::Relaxed) {
                    self.set_volume_status(&cfg.key, |v| {
                        v.state = "error".into();
                        v.error = Some(e.to_string());
                    });
                }
                false
            }
        }
    }

    fn run_scan(&self, cfg: &VolumeConfig, cancel: &AtomicBool) {
        let root = Self::root_of(cfg);
        // 0 = jamais de réanalyse automatique (seulement si aucun index n'existe, ou au branchement).
        let never = cfg.rescan_minutes == 0;
        let interval = Duration::from_secs(cfg.rescan_minutes.max(1) as u64 * 60);
        let removable = cfg.kind == DriveKind::Removable;
        let mut present = false;
        let mut force = false;
        // Partage réseau : connexion avec les identifiants enregistrés avant chaque vérification.
        let share = crate::netshare::cred_target(&root);
        loop {
            if let Some(sh) = &share {
                self.connect_share(sh);
            }
            if !is_present(&root) {
                // Accès refusé (identifiants absents ou faux) : erreur explicite, pas « hors ligne ».
                if share.is_some() {
                    if let Err(msg) = crate::netshare::check_access(&root, Duration::from_secs(10)) {
                        if crate::netshare::is_denied(&msg) {
                            log::warn!("{} : {msg}", cfg.key);
                            self.set_volume_status(&cfg.key, |v| {
                                v.state = "error".into();
                                v.mode = "scan".into();
                                v.error = Some(msg.clone());
                            });
                            present = false;
                            if !sleep_unless(cancel, Duration::from_secs(60)) {
                                return;
                            }
                            continue;
                        }
                    }
                }
                self.mark_offline(&cfg.key, "scan");
                present = false;
                if !sleep_unless(cancel, Duration::from_secs(30)) {
                    return;
                }
                continue;
            }
            let newly_plugged = removable && !present;
            present = true;
            self.mark_online(&cfg.key);
            // Accès rétabli (identifiants corrigés) : l'erreur d'accès n'a plus lieu d'être.
            self.set_volume_status(&cfg.key, |v| {
                if v.state == "error" && v.error.as_deref().is_some_and(crate::netshare::is_denied) {
                    v.state = "periodic".into();
                    v.error = None;
                }
            });
            let (has_index, age) = {
                let idx = self.index.read();
                match idx.volume_id(&cfg.key).and_then(|id| idx.volume(id)) {
                    Some(v) => (true, now() - v.info().scanned_at),
                    None => (false, 0),
                }
            };
            let stale = !never && age >= interval.as_secs() as i64;
            if !has_index || stale || force || newly_plugged {
                force = false;
                if !self.do_scan(cfg, &root, cancel) && cancel.load(Ordering::Relaxed) {
                    return;
                }
            }
            self.set_volume_status(&cfg.key, |v| {
                if v.state != "error" {
                    v.state = "periodic".into();
                }
            });
            // Attente de la prochaine réanalyse ; la présence du volume est vérifiée toutes les 30 s.
            let started = Instant::now();
            loop {
                if !sleep_unless(cancel, Duration::from_secs(30)) {
                    return;
                }
                if !is_present(&root) {
                    break;
                }
                if !never && started.elapsed() >= interval {
                    force = true;
                    break;
                }
            }
        }
    }

    #[cfg(windows)]
    fn run_ntfs(&self, cfg: &VolumeConfig, vol: crate::backend::ntfs::Volume, cancel: &AtomicBool) -> NtfsExit {
        use crate::backend::ntfs::{self, read_mft};

        let key = cfg.key.clone();
        let root = Self::root_of(cfg);
        // Lien en cours de renommage : (disposition de l'index, numéro MFT) → entrée.
        let mut renaming: (u64, HashMap<u64, u32>) = (0, HashMap::new());
        'full: loop {
            // Reprise possible depuis l'index enregistré ?
            let resume = {
                let idx = self.index.read();
                let j = vol.journal().ok();
                idx.volume_id(&key).and_then(|id| idx.volume(id)).and_then(|v| {
                    let info = v.info();
                    let j = j?;
                    (info.kind == VolumeKind::Ntfs && info.usn_journal_id == j.id && info.next_usn >= j.first_usn)
                        .then_some(info.next_usn)
                })
            };
            if resume.is_none() {
                self.set_volume_status(&key, |v| {
                    v.state = "indexing".into();
                    v.mode = "usn".into();
                    v.progress = 0;
                    v.error = None;
                });
                let progress = |n: usize| self.set_volume_status(&key, |v| v.progress = n);
                match read_mft(&vol, &key, cancel, Some(&progress)) {
                    Ok(mut v) => {
                        self.exclusions().apply(&mut v);
                        let n = v.live() as u64;
                        self.index.write().put_volume(v);
                        self.save_soon.store(true, Ordering::Relaxed);
                        self.changed(n.max(1));
                    }
                    Err(err) => {
                        if cancel.load(Ordering::Relaxed) {
                            return NtfsExit::Cancelled;
                        }
                        if !is_present(&root) {
                            self.mark_offline(&key, "usn");
                            return NtfsExit::Offline;
                        }
                        log::warn!("{key} : lecture de la MFT impossible ({err}), analyse classique");
                        self.set_volume_status(&key, |v| v.error = Some(err.to_string()));
                        return NtfsExit::Fallback;
                    }
                }
            }
            self.mark_online(&key);
            self.set_volume_status(&key, |v| {
                v.state = "live".into();
                v.mode = "usn".into();
                v.error = None;
            });

            // Suivi du journal USN.
            let mut buf = vec![0u8; 256 * 1024];
            let mut failures = 0u32;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return NtfsExit::Cancelled;
                }
                let (journal_id, start) = {
                    let idx = self.index.read();
                    match idx.volume_id(&key).and_then(|id| idx.volume(id)) {
                        Some(v) => (v.info().usn_journal_id, v.info().next_usn),
                        None => continue 'full,
                    }
                };
                match vol.read_journal(journal_id, start, &mut buf) {
                    Ok((next, recs)) => {
                        failures = 0;
                        if recs.is_empty() {
                            if next != start {
                                self.set_next_usn(&key, next);
                            }
                            if !sleep_unless(cancel, Duration::from_millis(400)) {
                                return NtfsExit::Cancelled;
                            }
                            continue;
                        }
                        let layout = self.index.read().layout();
                        if renaming.0 != layout {
                            renaming = (layout, HashMap::new());
                        }
                        self.apply_usn(&key, &vol, &recs, &mut renaming.1);
                        self.set_next_usn(&key, next);
                        self.changed(recs.len() as u64);
                    }
                    Err(err) => {
                        let code = err.code().0 & 0xFFFF;
                        if code == ntfs::ERROR_JOURNAL_ENTRY_DELETED
                            || code == ntfs::ERROR_JOURNAL_NOT_ACTIVE
                            || code == ntfs::ERROR_JOURNAL_DELETE_IN_PROGRESS
                        {
                            log::warn!("{key} : journal USN dépassé ({err}), relecture complète");
                            let mut idx = self.index.write();
                            if let Some(id) = idx.volume_id(&key) {
                                if let Some(v) = idx.volume_mut(id) {
                                    v.info_mut().usn_journal_id = 0;
                                }
                            }
                            continue 'full;
                        }
                        // Volume débranché : la poignée est périmée, on la referme et on attend son retour.
                        if !is_present(&root) {
                            log::info!("{key} : volume retiré");
                            self.mark_offline(&key, "usn");
                            return NtfsExit::Offline;
                        }
                        failures += 1;
                        log::warn!("{key} : lecture du journal USN : {err}");
                        if failures >= 12 {
                            // Erreur persistante : on rouvre le volume.
                            return NtfsExit::Offline;
                        }
                        if !sleep_unless(cancel, Duration::from_secs(5)) {
                            return NtfsExit::Cancelled;
                        }
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    fn set_next_usn(&self, key: &str, next: i64) {
        let mut idx = self.index.write();
        if let Some(id) = idx.volume_id(key) {
            if let Some(v) = idx.volume_mut(id) {
                v.info_mut().next_usn = next;
            }
        }
        self.dirty.store(true, Ordering::Relaxed);
    }

    /// Rattache une création dont le dossier parent est inconnu de l'index : son chemin est
    /// demandé à Windows et les dossiers manquants sont ajoutés.
    #[cfg(windows)]
    fn attach_unknown_parent(
        v: &mut crate::index::VolumeIndex,
        vol: &crate::backend::ntfs::Volume,
        r: &crate::backend::ntfs::UsnRecord,
    ) -> Option<u32> {
        use crate::index::{flag, to_lower_same_len};
        let rel = vol.path_of_id(r.parent_raw)?;
        let comps: Vec<&str> = rel.split('\\').filter(|c| !c.is_empty()).collect();
        let mut cur = 0u32;
        for (k, c) in comps.iter().enumerate() {
            let last = k + 1 == comps.len();
            cur = match v.find_child(cur, &to_lower_same_len(c)) {
                Some(x) => x,
                None => v.push(cur, c, flag::DIR, 0, r.time, r.time, if last { r.parent } else { 0 }),
            };
        }
        if v.idx_of_frn(r.parent).is_none() {
            v.set_frn(cur, r.parent);
        }
        log::info!("dossier « {rel} » rattaché à l'index");
        Some(cur)
    }

    /// Applique un lot d'enregistrements USN à l'index.
    #[cfg(windows)]
    fn apply_usn(
        &self,
        key: &str,
        vol: &crate::backend::ntfs::Volume,
        recs: &[crate::backend::ntfs::UsnRecord],
        renaming: &mut HashMap<u64, u32>,
    ) {
        use crate::backend::ntfs::{flags_of_attrs, reason as R};
        use crate::index::{flag, to_lower_same_len};

        let ex = self.exclusions();
        let mut refresh: HashSet<u64> = HashSet::new();
        let mut link_changes = Vec::new();
        {
            let mut idx = self.index.write();
            let Some(id) = idx.volume_id(key) else { return };
            let Some(v) = idx.volume_mut(id) else { return };
            for r in recs {
                if r.reason & R::FILE_DELETE != 0 {
                    for i in v.links_of_frn(r.frn) {
                        v.remove(i);
                    }
                    refresh.remove(&r.frn);
                    renaming.remove(&r.frn);
                    continue;
                }
                if r.reason & R::HARD_LINK_CHANGE != 0 {
                    // Lien physique ajouté ou retiré : on vérifie sur le disque après ce lot.
                    link_changes.push(r.clone());
                    continue;
                }
                if r.reason & R::RENAME_OLD_NAME != 0 {
                    // Retient lequel des liens du fichier est renommé.
                    let p = v.idx_of_frn(r.parent);
                    let lname = to_lower_same_len(&r.name);
                    if let Some(i) = v
                        .links_of_frn(r.frn)
                        .into_iter()
                        .find(|&i| Some(v.parent(i)) == p && v.lower_name(i) == lname.as_bytes())
                    {
                        renaming.insert(r.frn, i);
                    }
                    continue;
                }
                if r.reason & (R::FILE_CREATE | R::RENAME_NEW_NAME) != 0 {
                    let p = match v.idx_of_frn(r.parent) {
                        Some(p) => p,
                        None => match Self::attach_unknown_parent(v, vol, r) {
                            Some(p) => p,
                            None => {
                                log::debug!("« {} » : dossier parent introuvable", r.name);
                                continue;
                            }
                        },
                    };
                    let mut fl = flags_of_attrs(r.attrs);
                    let known = renaming.remove(&r.frn).filter(|&i| !v.is_deleted(i)).or_else(|| v.idx_of_frn(r.frn));
                    // Fichier créé dans les dossiers de FindWren (vignette…) : ignoré.
                    if known.is_none() && self.own_data.covers(&v.path(p)) {
                        continue;
                    }
                    let i = match known {
                        Some(i) => {
                            if v.parent(i) != p || v.name(i) != r.name {
                                v.rename(i, p, &r.name);
                            }
                            i
                        }
                        None => v.push(p, &r.name, fl, 0, r.time, r.time, r.frn),
                    };
                    if !ex.is_empty() && ex.matches(&v.path(i)) {
                        fl |= flag::EXCLUDED;
                    }
                    v.set_flags(i, fl);
                    if fl & flag::DIR == 0 {
                        refresh.insert(r.frn);
                    }
                } else if r.reason
                    & (R::DATA_OVERWRITE | R::DATA_EXTEND | R::DATA_TRUNCATION | R::BASIC_INFO_CHANGE | R::CLOSE)
                    != 0
                {
                    for i in v.links_of_frn(r.frn) {
                        if !v.is_dir(i) {
                            refresh.insert(r.frn);
                        }
                        let keep = v.flags(i) & flag::EXCLUDED;
                        v.set_flags(i, flags_of_attrs(r.attrs) | keep);
                    }
                }
            }
            idx.bump();
        }
        if !link_changes.is_empty() {
            refresh.extend(self.apply_link_changes(key, &link_changes));
        }
        if refresh.is_empty() {
            return;
        }
        // Tailles et dates relues hors verrou d'écriture.
        let paths: Vec<(u64, String)> = {
            let idx = self.index.read();
            let Some(v) = idx.volume_id(key).and_then(|id| idx.volume(id)) else { return };
            refresh.iter().filter_map(|f| v.idx_of_frn(*f).map(|i| (*f, v.path(i)))).collect()
        };
        let metas: Vec<(u64, u64, i64, i64)> = paths
            .into_iter()
            .filter_map(|(f, p)| {
                let md = std::fs::metadata(&p).ok()?;
                let m = walk::unix_secs(md.modified());
                let c = md.created().map(|t| walk::unix_secs(Ok(t))).unwrap_or(m);
                Some((f, md.len(), m, c))
            })
            .collect();
        let mut idx = self.index.write();
        if let Some(v) = idx.volume_id(key).and_then(|id| idx.volume_mut(id)) {
            for (f, size, m, c) in metas {
                for i in v.links_of_frn(f) {
                    v.set_meta(i, size, m, c);
                }
            }
        }
        idx.bump();
    }

    /// Liens physiques ajoutés ou retirés : le journal ne dit pas lequel des deux, on regarde le disque.
    /// Renvoie les numéros MFT dont la taille et les dates sont à relire.
    #[cfg(windows)]
    fn apply_link_changes(&self, key: &str, recs: &[crate::backend::ntfs::UsnRecord]) -> Vec<u64> {
        use crate::backend::ntfs::flags_of_attrs;
        use crate::index::{flag, to_lower_same_len, SEP};

        // Chemins des liens concernés.
        let checks: Vec<(usize, String)> = {
            let idx = self.index.read();
            let Some(v) = idx.volume_id(key).and_then(|id| idx.volume(id)) else { return Vec::new() };
            recs.iter()
                .enumerate()
                .filter_map(|(k, r)| {
                    let p = v.idx_of_frn(r.parent)?;
                    let mut path = v.path(p);
                    if !path.ends_with(SEP) {
                        path.push(SEP);
                    }
                    path.push_str(&r.name);
                    Some((k, path))
                })
                .collect()
        };
        let exists: Vec<(usize, bool)> =
            checks.into_iter().map(|(k, p)| (k, std::fs::symlink_metadata(&p).is_ok())).collect();
        let ex = self.exclusions();
        let mut out = Vec::new();
        let mut idx = self.index.write();
        let Some(v) = idx.volume_id(key).and_then(|id| idx.volume_mut(id)) else { return out };
        for (k, present) in exists {
            let r = &recs[k];
            let Some(p) = v.idx_of_frn(r.parent) else { continue };
            let existing = v.find_child(p, &to_lower_same_len(&r.name));
            match (present, existing) {
                (true, None) => {
                    let mut fl = flags_of_attrs(r.attrs);
                    let i = v.push(p, &r.name, fl, 0, r.time, r.time, r.frn);
                    if !ex.is_empty() && ex.matches(&v.path(i)) {
                        fl |= flag::EXCLUDED;
                        v.set_flags(i, fl);
                    }
                    out.push(r.frn);
                }
                (false, Some(i)) if v.frn(i) == r.frn => {
                    v.remove(i);
                }
                _ => {}
            }
        }
        idx.bump();
        out
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn own_data_is_excluded() {
        let base = std::path::PathBuf::from(r"C:\ProgramData\FindWren");
        let paths = Paths { config: base.clone(), data: base };
        let ex = Exclusions::new(&with_own_data(&paths, &[]));
        assert!(ex.covers(r"C:\Users\moi\AppData\Local\FindWren\thumbs\ab12.jpg"));
        assert!(ex.covers(r"C:\ProgramData\FindWren\contenu\meta.json"));
        assert!(!ex.covers(r"C:\Users\moi\Documents\FindWren.txt"));
        assert!(!ex.covers(r"C:\ProgramData\FindWrenAutre\a.txt"));
    }

    fn engine_on(dir: &Path, data: &Path) -> (Arc<Engine>, Paths, Arc<AtomicUsize>) {
        let paths = Paths { config: data.join("cfg"), data: data.join("data") };
        let settings = Settings {
            volumes: vec![VolumeConfig {
                key: dir.to_string_lossy().into_owned(),
                label: "Test".into(),
                enabled: true,
                kind: DriveKind::Fixed,
                fs: "local".into(),
                rescan_minutes: 60,
            }],
            ..Default::default()
        };
        let changes = Arc::new(AtomicUsize::new(0));
        let c2 = changes.clone();
        let engine = Engine::start(
            paths.clone(),
            &settings,
            Arc::new(move |ev| {
                if matches!(ev, EngineEvent::Changed) {
                    c2.fetch_add(1, Ordering::SeqCst);
                }
            }),
        );
        (engine, paths, changes)
    }

    fn wait_for(f: impl Fn() -> bool) -> bool {
        let t0 = Instant::now();
        while !f() && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        f()
    }

    #[test]
    fn indexes_a_folder_and_saves() {
        let data = tempfile::tempdir().unwrap();
        let tree = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tree.path().join("Documents")).unwrap();
        std::fs::write(tree.path().join("Documents/rapport.pdf"), b"x").unwrap();
        let (engine, paths, changes) = engine_on(tree.path(), data.path());
        assert!(wait_for(|| engine.index.read().len() >= 3));
        assert_eq!(engine.index.read().len(), 3); // racine, Documents, rapport.pdf
        assert!(changes.load(Ordering::SeqCst) >= 1);
        engine.shutdown();
        let reloaded = Index::load_dir(&paths.index_dir()).unwrap();
        assert_eq!(reloaded.len(), 3);
        // Aucun fichier temporaire ne traîne après l'enregistrement.
        let leftovers = std::fs::read_dir(paths.index_dir())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn exclusions_are_updated_in_place() {
        let data = tempfile::tempdir().unwrap();
        let tree = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tree.path().join("garder")).unwrap();
        std::fs::create_dir_all(tree.path().join("cache")).unwrap();
        std::fs::write(tree.path().join("cache/a.bin"), b"x").unwrap();
        let (engine, _paths, _) = engine_on(tree.path(), data.path());
        assert!(wait_for(|| engine.index.read().len() >= 4));
        let s = Settings {
            volumes: vec![VolumeConfig {
                key: tree.path().to_string_lossy().into_owned(),
                label: "Test".into(),
                enabled: true,
                kind: DriveKind::Fixed,
                fs: "local".into(),
                rescan_minutes: 60,
            }],
            exclusions: vec![crate::exclusions::Exclusion::guess("**/cache")],
            ..Default::default()
        };
        engine.configure(&s);
        let idx = engine.index.read();
        let (_, v) = idx.volumes().next().unwrap();
        let cache = (0..v.slots() as u32).find(|&i| v.name(i) == "cache").unwrap();
        assert!(v.flags(cache) & crate::index::flag::EXCLUDED != 0);
        drop(idx);
        engine.shutdown();
    }
}
