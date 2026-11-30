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
use serde::Serialize;

use crate::backend::walk::{self, ScanOptions};
use crate::config::{Paths, Settings, VolumeConfig};
use crate::exclusions::Exclusions;
use crate::index::{Index, VolumeInfo, VolumeKind};
use crate::volumes::DriveKind;

#[derive(Debug, Clone, Serialize, PartialEq)]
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

#[derive(Debug, Clone, Serialize, PartialEq)]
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

pub struct Engine {
    pub index: Arc<RwLock<Index>>,
    pub paths: Paths,
    status: Mutex<IndexStatus>,
    emit: Emit,
    exclusions: RwLock<Arc<Exclusions>>,
    workers: Mutex<Vec<Worker>>,
    dirty: AtomicBool,
    loaded: AtomicBool,
    last_emit: AtomicU64,
    shutdown: AtomicBool,
    pending: Mutex<Option<Settings>>,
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

impl Engine {
    /// Démarre le moteur : charge l'index enregistré puis lance l'indexation des volumes.
    pub fn start(paths: Paths, settings: &Settings, emit: Emit) -> Arc<Engine> {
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
            exclusions: RwLock::new(Arc::new(Exclusions::new(&settings.exclusions))),
            workers: Mutex::new(Vec::new()),
            dirty: AtomicBool::new(false),
            loaded: AtomicBool::new(false),
            last_emit: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            pending: Mutex::new(None),
        });
        let e = engine.clone();
        let settings = settings.clone();
        std::thread::Builder::new()
            .name("findwren-demarrage".into())
            .spawn(move || {
                let t0 = Instant::now();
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
            (idx.len(), idx.volumes().map(|(_, v)| (v.info().key.clone(), v.live())).collect())
        };
        let db_bytes = std::fs::read_dir(self.paths.index_dir())
            .map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
            .unwrap_or(0);
        let snapshot = {
            let mut st = self.status.lock();
            st.entries = entries;
            st.db_bytes = db_bytes;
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

    /// Signale un changement de l'index (l'interface regroupe les notifications rapprochées).
    fn changed(&self) {
        self.dirty.store(true, Ordering::Relaxed);
        let t = now();
        self.status.lock().last_change = t;
        (self.emit)(EngineEvent::Changed);
        // L'état (nombre d'entrées…) est rediffusé au plus une fois par seconde.
        if self.last_emit.swap(t as u64, Ordering::Relaxed) != t as u64 {
            self.refresh_status();
        }
    }

    /// Applique la configuration : démarre, arrête ou relance les volumes, met à jour les exclusions.
    pub fn configure(self: &Arc<Self>, settings: &Settings) {
        if !self.loaded.load(Ordering::SeqCst) {
            // Le thread de démarrage appliquera ces paramètres à la fin du chargement.
            *self.pending.lock() = Some(settings.clone());
            return;
        }
        // Exclusions.
        let new_ex = Arc::new(Exclusions::new(&settings.exclusions));
        let ex_changed = {
            let cur = self.exclusions.read();
            format!("{:?}", cur) != format!("{:?}", new_ex)
        };
        if ex_changed {
            *self.exclusions.write() = new_ex.clone();
            let mut idx = self.index.write();
            let ids: Vec<u16> = idx.volumes().map(|(i, _)| i).collect();
            for id in ids {
                if let Some(v) = idx.volume_mut(id) {
                    new_ex.apply(v);
                }
            }
            idx.bump();
            drop(idx);
            (self.emit)(EngineEvent::Changed);
        }

        let wanted: Vec<VolumeConfig> = settings.volumes.iter().filter(|v| v.enabled).cloned().collect();
        let mut workers = self.workers.lock();
        // Arrêt des volumes retirés ou modifiés.
        let mut keep = Vec::new();
        for mut w in workers.drain(..) {
            match wanted.iter().find(|c| c.key == w.key) {
                Some(c) if *c == w.cfg => keep.push(w),
                _ => {
                    w.cancel.store(true, Ordering::SeqCst);
                    if let Some(h) = w.handle.take() {
                        let _ = h.join();
                    }
                    if !wanted.iter().any(|c| c.key == w.key) {
                        self.index.write().remove_volume(&w.key);
                        self.dirty.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
        *workers = keep;
        // Volumes enregistrés mais plus configurés.
        let stale: Vec<String> = self
            .index
            .read()
            .volumes()
            .map(|(_, v)| v.info().key.clone())
            .filter(|k| !wanted.iter().any(|c| &c.key == k))
            .collect();
        for k in stale {
            self.index.write().remove_volume(&k);
        }
        {
            let mut st = self.status.lock();
            st.volumes.retain(|v| wanted.iter().any(|c| c.key == v.key));
            for c in &wanted {
                if !st.volumes.iter().any(|v| v.key == c.key) {
                    st.volumes.push(VolumeStatus {
                        key: c.key.clone(),
                        label: c.label.clone(),
                        state: "waiting".into(),
                        mode: "scan".into(),
                        entries: 0,
                        progress: 0,
                        error: None,
                    });
                }
            }
            st.volumes.sort_by_key(|v| wanted.iter().position(|c| c.key == v.key));
        }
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

    /// Supprime l'index enregistré et relance l'indexation de tous les volumes.
    pub fn rebuild(self: &Arc<Self>, settings: &Settings) {
        self.stop_workers();
        *self.index.write() = Index::new();
        let _ = std::fs::remove_dir_all(self.paths.index_dir());
        self.status.lock().volumes.clear();
        self.configure(settings);
        (self.emit)(EngineEvent::Changed);
    }

    fn stop_workers(&self) {
        let mut workers = self.workers.lock();
        for w in workers.iter() {
            w.cancel.store(true, Ordering::SeqCst);
        }
        for mut w in workers.drain(..) {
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

    pub fn save(&self) {
        if !self.loaded.load(Ordering::SeqCst) || !self.dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let t0 = Instant::now();
        let idx = self.index.read();
        match idx.save_dir(&self.paths.index_dir()) {
            Ok(()) => log::info!("index enregistré en {:?}", t0.elapsed()),
            Err(e) => {
                log::warn!("échec de l'enregistrement de l'index : {e}");
                self.dirty.store(true, Ordering::SeqCst);
            }
        }
    }

    fn spawn_saver(self: &Arc<Self>) {
        let e = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("findwren-sauvegarde".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_secs(300));
            match e.upgrade() {
                Some(e) if !e.shutdown.load(Ordering::SeqCst) => {
                    e.save();
                    e.refresh_status();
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

    /// Boucle de vie d'un volume.
    fn run_volume(self: Arc<Self>, cfg: &VolumeConfig, cancel: &AtomicBool) {
        #[cfg(windows)]
        {
            let is_letter = cfg.key.len() == 2 && cfg.key.ends_with(':');
            if is_letter && cfg.fs.eq_ignore_ascii_case("NTFS") && cfg.kind != DriveKind::Network {
                match crate::backend::ntfs::Volume::open(&cfg.key) {
                    Ok(vol) => {
                        self.status.lock().admin = true;
                        self.run_ntfs(cfg, vol, cancel);
                        return;
                    }
                    Err(err) => {
                        log::warn!("{} : lecture NTFS directe impossible ({err}), analyse classique", cfg.key);
                    }
                }
            }
        }
        self.run_scan(cfg, cancel);
    }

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
            Ok(mut v) => {
                ex.apply(&mut v);
                self.index.write().put_volume(v);
                self.changed();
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
        let interval = Duration::from_secs(cfg.rescan_minutes.max(1) as u64 * 60);
        let removable = cfg.kind == DriveKind::Removable;
        let mut present = false;
        loop {
            let exists = Path::new(&root).is_dir();
            if !exists {
                if present || self.index.read().volume_id(&cfg.key).is_some() {
                    // Clé débranchée ou partage indisponible : on retire ses entrées.
                    self.index.write().remove_volume(&cfg.key);
                    self.changed();
                }
                present = false;
                self.set_volume_status(&cfg.key, |v| {
                    v.state = "offline".into();
                    v.mode = "scan".into();
                });
                if !sleep_unless(cancel, Duration::from_secs(30)) {
                    return;
                }
                continue;
            }
            // Index enregistré encore récent ? On évite une analyse au démarrage.
            let fresh = {
                let idx = self.index.read();
                idx.volume_id(&cfg.key)
                    .and_then(|id| idx.volume(id))
                    .is_some_and(|v| now() - v.info().scanned_at < interval.as_secs() as i64)
            };
            let newly_plugged = removable && !present;
            if !fresh || newly_plugged {
                if !self.do_scan(cfg, &root, cancel) && cancel.load(Ordering::Relaxed) {
                    return;
                }
            }
            present = true;
            self.set_volume_status(&cfg.key, |v| {
                if v.state != "error" {
                    v.state = "periodic".into();
                }
            });
            if cfg.rescan_minutes == 0 && !removable {
                // Pas de réanalyse : on attend l'arrêt.
                while sleep_unless(cancel, Duration::from_secs(3600)) {}
                return;
            }
            // Attente jusqu'à la prochaine réanalyse (les clés USB sont surveillées toutes les 30 s).
            let step = if removable { Duration::from_secs(30) } else { interval };
            let started = Instant::now();
            loop {
                if !sleep_unless(cancel, step.min(Duration::from_secs(30))) {
                    return;
                }
                if !Path::new(&root).is_dir() || started.elapsed() >= interval {
                    break;
                }
            }
            if !Path::new(&root).is_dir() {
                continue;
            }
            // Force la réanalyse au tour suivant.
            let mut idx = self.index.write();
            if let Some(id) = idx.volume_id(&cfg.key) {
                if let Some(v) = idx.volume_mut(id) {
                    v.info_mut().scanned_at = 0;
                }
            }
        }
    }

    #[cfg(windows)]
    fn run_ntfs(&self, cfg: &VolumeConfig, vol: crate::backend::ntfs::Volume, cancel: &AtomicBool) {
        use crate::backend::ntfs::{self, read_mft};

        let key = cfg.key.clone();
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
                        self.index.write().put_volume(v);
                        self.changed();
                    }
                    Err(err) => {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        log::warn!("{key} : lecture de la MFT impossible ({err}), analyse classique");
                        self.set_volume_status(&key, |v| v.error = Some(err.to_string()));
                        drop(vol);
                        self.run_scan(cfg, cancel);
                        return;
                    }
                }
            }
            self.set_volume_status(&key, |v| {
                v.state = "live".into();
                v.mode = "usn".into();
            });

            // Suivi du journal USN.
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return;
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
                        if recs.is_empty() {
                            if next != start {
                                self.set_next_usn(&key, next);
                            }
                            if !sleep_unless(cancel, Duration::from_millis(400)) {
                                return;
                            }
                            continue;
                        }
                        self.apply_usn(&key, &recs);
                        self.set_next_usn(&key, next);
                        self.changed();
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
                        log::warn!("{key} : lecture du journal USN : {err}");
                        if !sleep_unless(cancel, Duration::from_secs(5)) {
                            return;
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

    /// Applique un lot d'enregistrements USN à l'index.
    #[cfg(windows)]
    fn apply_usn(&self, key: &str, recs: &[crate::backend::ntfs::UsnRecord]) {
        use crate::backend::ntfs::{flags_of_attrs, reason as R};
        use crate::index::flag;

        let ex = self.exclusions();
        let mut refresh: HashSet<u64> = HashSet::new();
        {
            let mut idx = self.index.write();
            let Some(id) = idx.volume_id(key) else { return };
            let Some(v) = idx.volume_mut(id) else { return };
            for r in recs {
                if r.reason & R::FILE_DELETE != 0 {
                    if let Some(i) = v.idx_of_frn(r.frn) {
                        v.remove(i);
                    }
                    refresh.remove(&r.frn);
                    continue;
                }
                if r.reason & (R::FILE_CREATE | R::RENAME_NEW_NAME) != 0 {
                    let Some(p) = v.idx_of_frn(r.parent) else { continue };
                    let mut fl = flags_of_attrs(r.attrs);
                    let i = match v.idx_of_frn(r.frn) {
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
                    if let Some(i) = v.idx_of_frn(r.frn) {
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
                if let Some(i) = v.idx_of_frn(f) {
                    v.set_meta(i, size, m, c);
                }
            }
        }
        idx.bump();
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
    fn indexes_a_folder_and_saves() {
        let data = tempfile::tempdir().unwrap();
        let tree = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tree.path().join("Documents")).unwrap();
        std::fs::write(tree.path().join("Documents/rapport.pdf"), b"x").unwrap();
        let paths = Paths { config: data.path().join("cfg"), data: data.path().join("data") };
        let mut settings = Settings::default();
        settings.volumes = vec![VolumeConfig {
            key: tree.path().to_string_lossy().into_owned(),
            label: "Test".into(),
            enabled: true,
            kind: DriveKind::Fixed,
            fs: "local".into(),
            rescan_minutes: 60,
        }];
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
        let t0 = Instant::now();
        while engine.index.read().len() < 3 && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(engine.index.read().len(), 3); // racine, Documents, rapport.pdf
        assert!(changes.load(Ordering::SeqCst) >= 1);
        engine.shutdown();
        let reloaded = Index::load_dir(&paths.index_dir()).unwrap();
        assert_eq!(reloaded.len(), 3);
    }
}
