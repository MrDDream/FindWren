//! État partagé de l'application : liaison avec le moteur, paramètres de l'interface, vignettes.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use findwren_core::config::{EngineSettings, Paths, Settings};
use findwren_core::{IndexStatus, Row};
use findwren_host::{
    Client, ContentStatus, DupesSnapshot, Event, Host, Request, Response, SearchRequest, SearchResponse,
};
use parking_lot::{Mutex, RwLock};
use tauri::{AppHandle, Emitter};

use crate::backend::{Backend, ServiceState};
use crate::thumbs::Thumbs;

pub struct AppState {
    pub app: AppHandle,
    pub backend: Backend,
    /// Dossiers de l'interface (paramètres, vignettes).
    pub paths: Paths,
    /// Paramètres complets ; la partie moteur est tenue à jour depuis le moteur.
    pub settings: Arc<RwLock<Settings>>,
    pub thumbs: Thumbs,
    pub quitting: AtomicBool,
    /// Raccourcis globaux refusés par le système.
    pub shortcut_errors: Mutex<Vec<crate::shortcuts::ShortcutError>>,
}

fn unexpected(r: Response) -> String {
    format!("réponse inattendue du moteur : {r:?}")
}

/// Relaie les événements du moteur vers les fenêtres.
fn forward(app: &AppHandle, settings: &Arc<RwLock<Settings>>, file: &std::path::Path, ev: Event) {
    let _ = match ev {
        Event::Status(s) => app.emit("index-status", s),
        Event::Changed => app.emit("index-changed", ()),
        Event::Dupes(d) => app.emit("dupes", d),
        Event::Content(c) => app.emit("content-status", c),
        Event::Settings(e) => {
            let full = {
                let mut s = settings.write();
                s.set_engine_part(e);
                let _ = s.save(file);
                s.clone()
            };
            app.emit("settings-changed", full)
        }
    };
}

/// Le moteur doit-il être le service Windows ? (`FINDWREN_MODE=local|service` pour forcer.)
fn use_service() -> bool {
    match std::env::var("FINDWREN_MODE").as_deref() {
        Ok("local") => false,
        Ok("service") => true,
        _ => cfg!(windows) && crate::backend::service_installed(),
    }
}

impl AppState {
    /// Charge les paramètres et se relie au moteur (service, ou hôte local à défaut).
    pub fn start(app: AppHandle) -> Arc<AppState> {
        let paths = Paths::default_paths();
        let file = paths.settings_file();
        let settings = Arc::new(RwLock::new(Settings::load(&file)));
        let _ = settings.read().save(&file);

        let on_event: Arc<dyn Fn(Event) + Send + Sync> = {
            let (app, settings, file) = (app.clone(), settings.clone(), file.clone());
            Arc::new(move |ev| forward(&app, &settings, &file, ev))
        };

        let backend = if use_service() {
            let on_state: Arc<dyn Fn(ServiceState) + Send + Sync> = {
                let app = app.clone();
                Arc::new(move |s| {
                    let _ = app.emit("service-state", s);
                })
            };
            // À chaque connexion (la première, puis après un redémarrage du service) : synchronisation
            // des paramètres, puis relance des recherches affichées. Appelé hors du thread principal.
            let on_connect: crate::backend::OnConnect = {
                let (app, settings, file, paths) = (app.clone(), settings.clone(), file.clone(), paths.clone());
                Arc::new(move |client: &Client, fresh: bool| {
                    if fresh {
                        // Premier contact avec le service : il reprend les volumes et exclusions de
                        // l'interface, et l'ancien index propre à l'utilisateur n'a plus lieu d'être.
                        let engine = settings.read().engine_part();
                        if let Err(e) = client.call(Request::SetSettings(engine)) {
                            log::warn!("transmission des paramètres au service : {e}");
                        }
                        for old in [paths.index_dir(), paths.content_dir()] {
                            let _ = std::fs::remove_dir_all(old);
                        }
                        let _ = std::fs::remove_file(paths.hashes_file());
                    } else {
                        match client.call(Request::GetSettings) {
                            Ok(Response::Settings(e)) => {
                                let full = {
                                    let mut s = settings.write();
                                    s.set_engine_part(e);
                                    let _ = s.save(&file);
                                    s.clone()
                                };
                                let _ = app.emit("settings-changed", full);
                            }
                            Ok(other) => log::warn!("paramètres du service : réponse inattendue {other:?}"),
                            Err(e) => log::warn!("paramètres du service : {e}"),
                        }
                    }
                    let _ = app.emit("index-changed", ());
                })
            };
            log::info!("mode service : connexion au service FindWren en arrière-plan");
            Backend::remote(on_event, on_state, on_connect)
        } else {
            let save: findwren_host::host::SaveSettings = {
                let (settings, file) = (settings.clone(), file.clone());
                Box::new(move |e: &EngineSettings| {
                    let mut s = settings.write();
                    if s.engine_part() != *e {
                        s.set_engine_part(e.clone());
                        let _ = s.save(&file);
                    }
                })
            };
            let engine = settings.read().engine_part();
            Backend::local(Host::start(paths.clone(), Some(engine), save, on_event))
        };

        Arc::new(AppState {
            app,
            backend,
            thumbs: Thumbs::new(paths.thumbs_dir()),
            paths,
            settings,
            quitting: AtomicBool::new(false),
            shortcut_errors: Mutex::new(Vec::new()),
        })
    }

    pub fn save_settings(&self) {
        if let Err(e) = self.settings.read().save(&self.paths.settings_file()) {
            log::warn!("enregistrement des paramètres impossible : {e}");
        }
    }

    /// (Ré)enregistre les raccourcis globaux et prévient l'interface de ceux qui sont refusés.
    pub fn register_shortcuts(&self) {
        let settings = self.settings.read().clone();
        let errors = crate::shortcuts::register(&self.app, &settings);
        *self.shortcut_errors.lock() = errors.clone();
        let _ = self.app.emit("shortcut-errors", &errors);
    }

    // ---------- Appels au moteur ----------

    pub fn search(&self, req: SearchRequest) -> Result<SearchResponse, String> {
        match self.backend.call(Request::Search(req))? {
            Response::Search(r) => Ok(r),
            r => Err(unexpected(r)),
        }
    }

    pub fn rows(&self, tab: &str, offset: usize, limit: usize) -> Result<Vec<Row>, String> {
        match self.backend.call(Request::Rows { tab: tab.to_owned(), offset, limit })? {
            Response::Rows(r) => Ok(r),
            r => Err(unexpected(r)),
        }
    }

    pub fn resolve(&self, paths: Vec<String>) -> Result<Vec<Row>, String> {
        match self.backend.call(Request::Resolve { paths })? {
            Response::Rows(r) => Ok(r),
            r => Err(unexpected(r)),
        }
    }

    pub fn status(&self) -> Result<IndexStatus, String> {
        match self.backend.call(Request::Status)? {
            Response::Status(s) => Ok(s),
            r => Err(unexpected(r)),
        }
    }

    pub fn dupes(&self, groups: bool) -> Result<DupesSnapshot, String> {
        match self.backend.call(Request::DupesState { groups })? {
            Response::Dupes(d) => Ok(d),
            r => Err(unexpected(r)),
        }
    }

    pub fn content(&self) -> Result<ContentStatus, String> {
        match self.backend.call(Request::ContentStatus)? {
            Response::Content(c) => Ok(c),
            r => Err(unexpected(r)),
        }
    }

    /// Requête sans résultat (les erreurs sont seulement journalisées).
    pub fn notify(&self, req: Request) {
        if let Err(e) = self.backend.call(req) {
            log::warn!("moteur : {e}");
        }
    }
}
