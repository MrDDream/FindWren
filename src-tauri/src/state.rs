//! État partagé de l'application : moteur, paramètres, résultats par onglet, tâches de fond.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use findwren_core::config::{Paths, Settings};
use findwren_core::content::ContentIndex;
use findwren_core::dupes::{find_duplicates, DupGroup, DupMode, DupOptions, HashCache};
use findwren_core::query::{Kind, Query, Range};
use findwren_core::{
    parse, row, search, Category, Compiled, Engine, Now, Row, SearchOptions, SearchResult, SortKey, UiFilters,
};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::thumbs::Thumbs;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchRequest {
    pub tab: String,
    pub query: String,
    #[serde(default)]
    pub filters: UiFilters,
    #[serde(default)]
    pub sort: SortKey,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub total: usize,
    pub counts: HashMap<&'static str, usize>,
    pub elapsed_ms: f64,
    pub cancelled: bool,
    /// La requête utilise `contenu:` alors que l'indexation du contenu est désactivée.
    pub content_unavailable: bool,
    pub error: Option<String>,
}

pub struct TabResult {
    pub res: SearchResult,
    pub highlight: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DupesSnapshot {
    pub running: bool,
    pub paused: bool,
    pub mode: DupMode,
    pub done: usize,
    pub total: usize,
    pub groups: Vec<DupGroup>,
    pub finished_at: i64,
    pub error: Option<String>,
}

impl Default for DupesSnapshot {
    fn default() -> Self {
        DupesSnapshot {
            running: false,
            paused: false,
            mode: DupMode::Hash,
            done: 0,
            total: 0,
            groups: Vec::new(),
            finished_at: 0,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ContentStatus {
    pub enabled: bool,
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub documents: usize,
    pub error: Option<String>,
}

pub struct AppState {
    pub app: AppHandle,
    pub engine: Arc<Engine>,
    pub paths: Paths,
    pub settings: RwLock<Settings>,
    pub results: RwLock<HashMap<String, TabResult>>,
    cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub dupes: Mutex<DupesSnapshot>,
    dupes_cancel: Mutex<Option<Arc<AtomicBool>>>,
    pub hash_cache: Arc<Mutex<HashCache>>,
    pub content: RwLock<Option<Arc<ContentIndex>>>,
    pub content_status: Mutex<ContentStatus>,
    content_cancel: Mutex<Option<Arc<AtomicBool>>>,
    pub thumbs: Thumbs,
    pub quitting: AtomicBool,
    /// Raccourcis globaux refusés par le système.
    pub shortcut_errors: Mutex<Vec<crate::shortcuts::ShortcutError>>,
}

fn counts_map(c: &[usize; 9]) -> HashMap<&'static str, usize> {
    Category::ALL.iter().map(|cat| (cat.key(), c[*cat as usize])).collect()
}

impl AppState {
    pub fn new(app: AppHandle, engine: Arc<Engine>, paths: Paths, settings: Settings) -> Self {
        let hash_cache = Arc::new(Mutex::new(HashCache::load(&paths.hashes_file())));
        let thumbs = Thumbs::new(paths.thumbs_dir());
        AppState {
            app,
            engine,
            settings: RwLock::new(settings),
            results: RwLock::new(HashMap::new()),
            cancels: Mutex::new(HashMap::new()),
            dupes: Mutex::new(DupesSnapshot::default()),
            dupes_cancel: Mutex::new(None),
            hash_cache,
            content: RwLock::new(None),
            content_status: Mutex::new(ContentStatus::default()),
            content_cancel: Mutex::new(None),
            thumbs,
            quitting: AtomicBool::new(false),
            shortcut_errors: Mutex::new(Vec::new()),
            paths,
        }
    }

    /// Surveille l'arrivée de nouveaux disques (clé USB, disque externe, lecteur réseau monté).
    pub fn watch_drives(self: &Arc<Self>) {
        let st = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("findwren-lecteurs".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_secs(20));
            let Some(st) = st.upgrade() else { break };
            if st.quitting.load(Ordering::Relaxed) {
                break;
            }
            let added = st.settings.write().discover_volumes();
            if added.is_empty() {
                continue;
            }
            log::info!("nouveaux disques : {}", added.join(", "));
            st.save_settings();
            let settings = st.settings.read().clone();
            st.engine.configure_async(&settings);
            let _ = st.app.emit("settings-changed", &settings);
        });
    }

    /// (Ré)enregistre les raccourcis globaux et prévient l'interface de ceux qui sont refusés.
    pub fn register_shortcuts(&self) {
        let settings = self.settings.read().clone();
        let errors = crate::shortcuts::register(&self.app, &settings);
        *self.shortcut_errors.lock() = errors.clone();
        let _ = self.app.emit("shortcut-errors", &errors);
    }

    pub fn save_settings(&self) {
        if let Err(e) = self.settings.read().save(&self.paths.settings_file()) {
            log::warn!("enregistrement des paramètres impossible : {e}");
        }
    }

    /// Exécute une recherche pour un onglet ; la recherche précédente du même onglet est annulée.
    pub fn run_search(&self, req: SearchRequest) -> SearchResponse {
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(prev) = self.cancels.lock().insert(req.tab.clone(), cancel.clone()) {
            prev.store(true, Ordering::Relaxed);
        }
        let now = Now::current();
        let mut q = parse(&req.query, now);
        req.filters.apply(&mut q, now);
        let include_hidden = self.settings.read().options.include_hidden;

        let content_paths = match &q.content {
            None => None,
            Some(text) => {
                let ci = self.content.read().clone();
                match ci {
                    None => return SearchResponse { content_unavailable: true, ..Default::default() },
                    Some(ci) => match ci.search(text, 5000) {
                        Ok(p) => Some(Arc::new(p)),
                        Err(e) => return SearchResponse { error: Some(e.to_string()), ..Default::default() },
                    },
                }
            }
        };

        let idx = self.engine.index.read();
        let mut c = Compiled::new(&q, &idx);
        if let Some(p) = content_paths {
            c = c.with_content_paths(p);
        }
        let opts = SearchOptions { sort: req.sort, desc: req.desc, include_hidden };
        match search(&idx, &c, &opts, &cancel) {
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
                    self.results.write().insert(req.tab.clone(), TabResult { res, highlight: c.highlight.clone() });
                }
                resp
            }
        }
    }

    pub fn rows(&self, tab: &str, offset: usize, limit: usize) -> Vec<Row> {
        let results = self.results.read();
        let Some(r) = results.get(tab) else { return Vec::new() };
        let idx = self.engine.index.read();
        // Index réorganisé depuis la recherche (volume relu, compactage) : les références ne sont
        // plus valables ; l'interface relance la recherche à la réception de « index-changed ».
        if r.res.layout != idx.layout() {
            return Vec::new();
        }
        let end = offset.saturating_add(limit).min(r.res.refs.len());
        if offset >= end {
            return Vec::new();
        }
        r.res.refs[offset..end].iter().filter_map(|e| row(&idx, *e, r.highlight.as_deref())).collect()
    }

    pub fn close_tab(&self, tab: &str) {
        self.results.write().remove(tab);
        if let Some(c) = self.cancels.lock().remove(tab) {
            c.store(true, Ordering::Relaxed);
        }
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
        let _ = self.app.emit("dupes", self.dupes_snapshot(false));
        let st = self.clone();
        std::thread::spawn(move || {
            let opts = DupOptions { mode, min_size: 1, include_hidden: st.settings.read().options.include_hidden };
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
                    let _ = st.app.emit("dupes", st.dupes_snapshot(false));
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
                    let _ = st.app.emit("dupes", st.dupes_snapshot(false));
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
            let _ = st.app.emit("dupes", st.dupes_snapshot(false));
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
        let _ = self.app.emit("content-status", self.content_snapshot());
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
        let ci = match self.content.read().clone() {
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
        let include_hidden = self.settings.read().options.include_hidden;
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
