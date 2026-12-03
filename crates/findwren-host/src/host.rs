//! Hôte du moteur : index, onglets de recherche, doublons, contenu et paramètres du moteur.
//! Il tourne dans le service Windows (droits nécessaires à la lecture NTFS) ou, à défaut,
//! dans le processus de l'interface.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use findwren_core::config::{EngineSettings, Paths};
use findwren_core::content::ContentIndex;
use findwren_core::dupes::{find_duplicates, DupMode, DupOptions, HashCache};
use findwren_core::netshare::{self, Credentials};
use findwren_core::query::{Kind, Query, Range};
use findwren_core::{
    parse, row, search, search_top, Category, Compiled, Engine, EngineEvent, Now, Row, SearchOptions, SearchResult,
    SortKey, FIRST_SORTED,
};
use parking_lot::{Mutex, RwLock};

use crate::proto::{ContentStatus, DupesSnapshot, Event, Request, Response, SearchRequest, SearchResponse, ShareCred};

type Emit = Arc<dyn Fn(Event) + Send + Sync>;
/// Enregistre les paramètres du moteur (fichier du service, ou paramètres de l'interface en mode local).
pub type SaveSettings = Box<dyn Fn(&EngineSettings) + Send + Sync>;

struct TabResult {
    res: SearchResult,
    highlight: Option<String>,
}

pub struct Host {
    pub engine: Arc<Engine>,
    pub paths: Paths,
    settings: RwLock<EngineSettings>,
    save_settings: SaveSettings,
    /// Aucun paramètre n'était enregistré au démarrage.
    fresh: AtomicBool,
    /// Résultats par onglet ; le verrou propre à chaque onglet permet de compléter son tri sans
    /// bloquer les autres.
    results: RwLock<HashMap<String, Arc<Mutex<TabResult>>>>,
    cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    dupes: Mutex<DupesSnapshot>,
    dupes_cancel: Mutex<Option<Arc<AtomicBool>>>,
    hash_cache: Mutex<HashCache>,
    content: RwLock<Option<Arc<ContentIndex>>>,
    content_status: Mutex<ContentStatus>,
    content_cancel: Mutex<Option<Arc<AtomicBool>>>,
    emit: Emit,
    stopping: AtomicBool,
}

fn counts_map(c: &[usize; 9]) -> HashMap<String, usize> {
    Category::ALL.iter().map(|cat| (cat.key().to_owned(), c[*cat as usize])).collect()
}

impl Host {
    /// Démarre le moteur et les tâches de fond.
    pub fn start(
        paths: Paths,
        settings: Option<EngineSettings>,
        save_settings: SaveSettings,
        emit: Arc<dyn Fn(Event) + Send + Sync>,
    ) -> Arc<Host> {
        Self::start_with(paths, settings, save_settings, emit, true)
    }

    /// Comme [`Host::start`] ; `discover` : ajouter d'office les disques présents et à venir.
    pub fn start_with(
        paths: Paths,
        settings: Option<EngineSettings>,
        save_settings: SaveSettings,
        emit: Arc<dyn Fn(Event) + Send + Sync>,
        discover: bool,
    ) -> Arc<Host> {
        let fresh = settings.is_none();
        let mut settings = settings.unwrap_or_default();
        if discover {
            settings.discover_volumes();
        }
        let emit2 = emit.clone();
        let engine = Engine::start(
            paths.clone(),
            &settings.to_settings(),
            Arc::new(move |ev| match ev {
                EngineEvent::Status(s) => emit2(Event::Status(s)),
                EngineEvent::Changed => emit2(Event::Changed),
            }),
        );
        let t0 = Instant::now();
        let hash_cache = HashCache::load(&paths.hashes_file());
        log::info!("hôte : cache d'empreintes chargé en {:?}", t0.elapsed());
        let host = Arc::new(Host {
            engine,
            hash_cache: Mutex::new(hash_cache),
            paths,
            settings: RwLock::new(settings.clone()),
            save_settings,
            fresh: AtomicBool::new(fresh),
            results: RwLock::new(HashMap::new()),
            cancels: Mutex::new(HashMap::new()),
            dupes: Mutex::new(DupesSnapshot::default()),
            dupes_cancel: Mutex::new(None),
            content: RwLock::new(None),
            content_status: Mutex::new(ContentStatus::default()),
            content_cancel: Mutex::new(None),
            emit,
            stopping: AtomicBool::new(false),
        });
        if !fresh {
            (host.save_settings)(&settings);
        }
        if settings.index_content {
            // L'ouverture de l'index de contenu (Tantivy) peut être lente : hors du démarrage.
            let h = host.clone();
            let _ = std::thread::Builder::new().name("findwren-contenu-ouverture".into()).spawn(move || {
                log::info!("contenu : ouverture");
                h.set_content_enabled(true);
                log::info!("contenu : ouvert");
            });
        }
        // Doublons calculés en tâche de fond une fois l'index prêt.
        if settings.compute_hashes {
            let h = Arc::downgrade(&host);
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(3));
                let Some(h) = h.upgrade() else { return };
                if h.stopping.load(Ordering::Relaxed) {
                    return;
                }
                if h.engine.status().state == "ready" {
                    if !h.dupes.lock().running {
                        h.dupes_start(DupMode::Hash);
                    }
                    return;
                }
            });
        }
        if discover {
            host.watch_drives();
        }
        log::info!("hôte : démarré");
        host
    }

    /// Arrête les tâches de fond et enregistre l'index.
    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.dupes_cancel();
        if let Some(c) = self.content_cancel.lock().take() {
            c.store(true, Ordering::SeqCst);
        }
        self.engine.shutdown();
        let _ = self.hash_cache.lock().save(&self.paths.hashes_file());
    }

    pub fn settings(&self) -> EngineSettings {
        self.settings.read().clone()
    }

    /// Traite une requête de l'interface.
    pub fn handle(self: &Arc<Self>, req: Request) -> Response {
        match req {
            Request::Hello { version } => {
                log::info!("interface connectée (version {version})");
                Response::Hello { version: env!("CARGO_PKG_VERSION").into(), fresh: self.fresh.load(Ordering::Relaxed) }
            }
            Request::Search(r) => Response::Search(self.run_search(r)),
            Request::Rows { tab, offset, limit } => Response::Rows(self.rows(&tab, offset, limit.min(10_000))),
            Request::CloseTab { tab } => {
                self.close_tab(&tab);
                Response::Ok
            }
            Request::Status => Response::Status(self.engine.status()),
            Request::GetSettings => Response::Settings(self.settings()),
            Request::SetSettings(s) => {
                self.set_settings(s);
                Response::Ok
            }
            Request::Resolve { paths } => {
                let idx = self.engine.index.read();
                Response::Rows(
                    paths.iter().filter_map(|p| idx.resolve_path(p).and_then(|e| row(&idx, e, None))).collect(),
                )
            }
            Request::Forget { paths } => {
                self.forget(&paths);
                Response::Ok
            }
            Request::Created { paths } => {
                let paths: Vec<_> = paths.into_iter().map(std::path::PathBuf::from).collect();
                self.engine.notify_created(&paths);
                Response::Ok
            }
            Request::Renamed { path, new_path } => {
                self.renamed(&path, &new_path);
                Response::Ok
            }
            Request::Rebuild => {
                self.engine.rebuild(&self.settings().to_settings());
                Response::Ok
            }
            Request::DupesStart { mode } => {
                self.dupes_start(mode);
                Response::Ok
            }
            Request::DupesCancel => {
                self.dupes_cancel();
                Response::Ok
            }
            Request::DupesState { groups } => Response::Dupes(self.dupes_snapshot(groups)),
            Request::ContentStatus => Response::Content(self.content_snapshot()),
            Request::ShareConnect { path, user, password } => match self.share_connect(&path, &user, &password.0) {
                Ok(()) => Response::Ok,
                Err(e) => Response::Error(e),
            },
            Request::ShareForget { share } => {
                let mut c = Credentials::load(&self.paths.credentials_file());
                match c.remove(&share) {
                    Ok(_) => Response::Ok,
                    Err(e) => Response::err(e),
                }
            }
            Request::Shares => Response::Shares(
                Credentials::load(&self.paths.credentials_file())
                    .list()
                    .into_iter()
                    .map(|(share, user)| ShareCred { share, user })
                    .collect(),
            ),
        }
    }

    // ---------- Partages réseau ----------

    /// Vérifie l'accès au partage avec ces identifiants, puis les enregistre.
    fn share_connect(&self, path: &str, user: &str, password: &str) -> Result<(), String> {
        let share = netshare::cred_target(path).ok_or(r"Chemin réseau attendu : \\serveur\partage ou \\serveur")?;
        let user = user.trim();
        netshare::connect(&share, user, password)?;
        if let Err(e) = netshare::check_access(path, Duration::from_secs(20)) {
            if user.is_empty() && netshare::is_denied(&e) {
                return Err(netshare::error_message(1244));
            }
            return Err(e);
        }
        let mut creds = Credentials::load(&self.paths.credentials_file());
        let res = if user.is_empty() { creds.remove(&share).map(|_| ()) } else { creds.set(&share, user, password) };
        res.map_err(|e| format!("Enregistrement de l'identifiant impossible : {e}"))?;
        log::info!("{share} : accès vérifié{}", if user.is_empty() { String::new() } else { format!(" ({user})") });
        Ok(())
    }

    // ---------- Paramètres ----------

    fn set_settings(self: &Arc<Self>, new: EngineSettings) {
        let old = self.settings();
        *self.settings.write() = new.clone();
        self.fresh.store(false, Ordering::Relaxed);
        (self.save_settings)(&new);
        if old.volumes != new.volumes || old.exclusions != new.exclusions {
            self.engine.configure_async(&new.to_settings());
        }
        if old.index_content != new.index_content {
            self.set_content_enabled(new.index_content);
        }
        if old.include_hidden != new.include_hidden {
            (self.emit)(Event::Changed);
        }
    }

    /// Surveille l'arrivée de nouveaux disques (clé USB, disque externe, lecteur réseau monté).
    fn watch_drives(self: &Arc<Self>) {
        let h = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("findwren-lecteurs".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_secs(20));
            let Some(h) = h.upgrade() else { break };
            if h.stopping.load(Ordering::Relaxed) {
                break;
            }
            let added = h.settings.write().discover_volumes();
            if added.is_empty() {
                continue;
            }
            log::info!("nouveaux disques : {}", added.join(", "));
            let s = h.settings();
            (h.save_settings)(&s);
            h.engine.configure_async(&s.to_settings());
            (h.emit)(Event::Settings(s));
        });
    }

    // ---------- Recherche ----------

    /// Exécute une recherche pour un onglet ; la recherche précédente du même onglet est annulée.
    pub fn run_search(&self, req: SearchRequest) -> SearchResponse {
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(prev) = self.cancels.lock().insert(req.tab.clone(), cancel.clone()) {
            prev.store(true, Ordering::Relaxed);
        }
        let now = Now::current();
        let mut q = parse(&req.query, now);
        req.filters.apply(&mut q, now);
        let include_hidden = self.settings.read().include_hidden;

        let content_paths = match &q.content {
            None => None,
            Some(text) => {
                let ci = self.content.read().clone();
                match ci {
                    None => return SearchResponse { content_unavailable: true, ..Default::default() },
                    Some(ci) => match ci.search(text, 20_000) {
                        Ok(p) => Some(Arc::new(p)),
                        Err(e) => return SearchResponse { error: Some(e.to_string()), ..Default::default() },
                    },
                }
            }
        };

        // `read_recursive` : une écriture en attente (journal USN pendant l'enregistrement de
        // l'index, qui lit la table pendant une seconde) ne fait pas patienter les recherches.
        let idx = self.engine.index.read_recursive();
        let mut c = Compiled::new(&q, &idx);
        if let Some(e) = c.error.take() {
            return SearchResponse { error: Some(e), ..Default::default() };
        }
        if let Some(p) = content_paths {
            c = c.with_content_paths(p);
        }
        let opts = SearchOptions { sort: req.sort, desc: req.desc, include_hidden };
        // Seuls les premiers résultats sont triés ici ; la suite l'est quand on la demande.
        match search_top(&idx, &c, &opts, &cancel, FIRST_SORTED) {
            None => SearchResponse { cancelled: true, ..Default::default() },
            Some(res) => {
                drop(idx);
                let resp = SearchResponse {
                    total: res.refs.len(),
                    counts: counts_map(&res.counts),
                    elapsed_ms: res.elapsed_ms,
                    ..Default::default()
                };
                if !cancel.load(Ordering::Relaxed) {
                    let tr = TabResult { res, highlight: c.highlight.clone() };
                    self.results.write().insert(req.tab.clone(), Arc::new(Mutex::new(tr)));
                }
                resp
            }
        }
    }

    pub fn rows(&self, tab: &str, offset: usize, limit: usize) -> Vec<Row> {
        let Some(r) = self.results.read().get(tab).cloned() else { return Vec::new() };
        let mut r = r.lock();
        let idx = self.engine.index.read_recursive();
        // Index réorganisé depuis la recherche (volume relu, compactage) : les références ne sont
        // plus valables ; l'interface relance la recherche à la réception de « Changed ».
        if r.res.layout != idx.layout() {
            return Vec::new();
        }
        let end = offset.saturating_add(limit).min(r.res.refs.len());
        if offset >= end {
            return Vec::new();
        }
        r.res.ensure_sorted(&idx, end);
        r.res.refs[offset..end].iter().filter_map(|e| row(&idx, *e, r.highlight.as_deref())).collect()
    }

    pub fn close_tab(&self, tab: &str) {
        self.results.write().remove(tab);
        if let Some(c) = self.cancels.lock().remove(tab) {
            c.store(true, Ordering::Relaxed);
        }
    }

    /// Ferme tous les onglets dont l'identifiant commence par `prefix` (client déconnecté).
    pub fn close_tabs_with_prefix(&self, prefix: &str) {
        self.results.write().retain(|k, _| !k.starts_with(prefix));
        self.cancels.lock().retain(|k, c| {
            let keep = !k.starts_with(prefix);
            if !keep {
                c.store(true, Ordering::Relaxed);
            }
            keep
        });
    }

    // ---------- Changements faits par l'interface ----------

    /// Retire des chemins de l'index (après corbeille, déplacement…), s'ils ont bien disparu.
    fn forget(&self, paths: &[String]) {
        let gone: Vec<&String> = paths.iter().filter(|p| std::fs::symlink_metadata(p).is_err()).collect();
        if gone.is_empty() {
            return;
        }
        let mut idx = self.engine.index.write();
        for p in gone {
            if let Some(r) = idx.resolve_path(p) {
                if let Some(v) = idx.volume_mut(r.vol()) {
                    v.remove(r.idx());
                }
            }
        }
        idx.bump();
        drop(idx);
        (self.emit)(Event::Changed);
    }

    /// Applique un renommage fait par l'interface, après vérification sur le disque.
    fn renamed(&self, path: &str, new_path: &str) {
        let np = std::path::Path::new(new_path);
        let same_dir = std::path::Path::new(path).parent() == np.parent();
        if !same_dir || std::fs::symlink_metadata(np).is_err() {
            return;
        }
        let Some(name) = np.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
        let mut idx = self.engine.index.write();
        if let Some(r) = idx.resolve_path(path) {
            if let Some(v) = idx.volume_mut(r.vol()) {
                let parent = v.parent(r.idx());
                v.rename(r.idx(), parent, &name);
            }
        }
        idx.bump();
        drop(idx);
        (self.emit)(Event::Changed);
    }

    // ---------- Doublons ----------

    pub fn dupes_snapshot(&self, with_groups: bool) -> DupesSnapshot {
        let d = self.dupes.lock();
        if with_groups {
            d.clone()
        } else {
            DupesSnapshot { groups: Vec::new(), ..d.clone() }
        }
    }

    pub fn dupes_cancel(&self) {
        if let Some(c) = self.dupes_cancel.lock().take() {
            c.store(true, Ordering::SeqCst);
        }
        self.dupes.lock().running = false;
    }

    pub fn dupes_start(self: &Arc<Self>, mode: DupMode) {
        self.dupes_cancel();
        let cancel = Arc::new(AtomicBool::new(false));
        *self.dupes_cancel.lock() = Some(cancel.clone());
        {
            let mut d = self.dupes.lock();
            d.running = true;
            d.paused = false;
            d.mode = mode;
            d.done = 0;
            d.total = 0;
            d.error = None;
        }
        (self.emit)(Event::Dupes(self.dupes_snapshot(false)));
        let st = self.clone();
        std::thread::spawn(move || {
            let opts = DupOptions { mode, min_size: 1, include_hidden: st.settings.read().include_hidden };
            let last = Mutex::new(Instant::now());
            let progress = |done: usize, total: usize| {
                {
                    let mut d = st.dupes.lock();
                    d.done = done;
                    d.total = total;
                }
                let mut l = last.lock();
                if l.elapsed() > Duration::from_millis(250) || done == total {
                    *l = Instant::now();
                    (st.emit)(Event::Dupes(st.dupes_snapshot(false)));
                }
            };
            let pause = || {
                let p = findwren_core::platform::on_battery();
                let changed = {
                    let mut d = st.dupes.lock();
                    let c = d.paused != p;
                    d.paused = p;
                    c
                };
                if changed {
                    (st.emit)(Event::Dupes(st.dupes_snapshot(false)));
                }
                p
            };
            let res = find_duplicates(&st.engine.index, &opts, &st.hash_cache, &cancel, &pause, &progress);
            let _ = st.hash_cache.lock().save(&st.paths.hashes_file());
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            {
                let mut d = st.dupes.lock();
                d.running = false;
                d.paused = false;
                d.finished_at = chrono::Utc::now().timestamp();
                match res {
                    Some(g) => d.groups = g,
                    None => d.error = Some("analyse interrompue".into()),
                }
            }
            (st.emit)(Event::Dupes(st.dupes_snapshot(false)));
        });
    }

    // ---------- Contenu ----------

    pub fn content_snapshot(&self) -> ContentStatus {
        let mut s = self.content_status.lock().clone();
        if let Some(ci) = self.content.read().as_ref() {
            s.documents = ci.documents();
        }
        s
    }

    fn emit_content(&self) {
        (self.emit)(Event::Content(self.content_snapshot()));
    }

    /// Active ou désactive l'indexation du contenu.
    pub fn set_content_enabled(self: &Arc<Self>, enabled: bool) {
        if let Some(c) = self.content_cancel.lock().take() {
            c.store(true, Ordering::SeqCst);
        }
        self.content_status.lock().enabled = enabled;
        if !enabled {
            *self.content.write() = None;
            self.content_status.lock().running = false;
            self.emit_content();
            return;
        }
        // Le verrou de lecture doit être relâché AVANT le `match` : un garde temporaire dans
        // l'expression examinée vit jusqu'à la fin du `match`, et l'écriture plus bas s'y bloquerait.
        let current = self.content.read().clone();
        let ci = match current {
            Some(ci) => ci,
            None => match ContentIndex::open(&self.paths.content_dir()) {
                Ok(ci) => {
                    let ci = Arc::new(ci);
                    *self.content.write() = Some(ci.clone());
                    ci
                }
                Err(e) => {
                    self.content_status.lock().error = Some(e.to_string());
                    self.emit_content();
                    return;
                }
            },
        };
        let cancel = Arc::new(AtomicBool::new(false));
        *self.content_cancel.lock() = Some(cancel.clone());
        let st = self.clone();
        std::thread::spawn(move || {
            findwren_core::platform::set_background_priority();
            loop {
                // Attend que l'index soit prêt.
                while st.engine.status().state != "ready" {
                    if cancel.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
                let files = st.content_candidates(&cancel);
                st.content_status.lock().running = true;
                st.emit_content();
                let last = Mutex::new(Instant::now());
                let progress = |done: usize, total: usize| {
                    {
                        let mut s = st.content_status.lock();
                        s.done = done;
                        s.total = total;
                    }
                    let mut l = last.lock();
                    if l.elapsed() > Duration::from_millis(500) {
                        *l = Instant::now();
                        st.emit_content();
                    }
                };
                let keep = st.engine.index.read().offline_roots();
                if let Err(e) = ci.update(files, &keep, &cancel, &progress) {
                    st.content_status.lock().error = Some(e.to_string());
                }
                st.content_status.lock().running = false;
                st.emit_content();
                // Nouvelle passe toutes les 10 minutes.
                let t0 = Instant::now();
                while t0.elapsed() < Duration::from_secs(600) {
                    if cancel.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        });
    }

    fn content_candidates(&self, cancel: &AtomicBool) -> Vec<(String, i64, u64)> {
        let include_hidden = self.settings.read().include_hidden;
        let idx = self.engine.index.read();
        let q = Query {
            kind: Kind::Files,
            exts: [
                "txt", "md", "markdown", "rst", "csv", "tsv", "log", "json", "yaml", "yml", "toml", "ini", "xml",
                "html", "htm", "pdf", "docx", "odt", "rtf",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            size: Some(Range { min: 1, max: 64 << 20 }),
            ..Default::default()
        };
        let c = Compiled::new(&q, &idx);
        let opts = SearchOptions { sort: SortKey::Mtime, desc: true, include_hidden };
        let Some(res) = search(&idx, &c, &opts, cancel) else { return Vec::new() };
        res.refs
            .iter()
            .filter_map(|r| {
                let (v, i) = idx.get(*r)?;
                Some((v.path(i), v.mtime(i), v.size(i)))
            })
            .collect()
    }
}
