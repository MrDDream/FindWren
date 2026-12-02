//! Accès au moteur : le service Windows (par le tube nommé) ou, à défaut, un hôte dans ce processus.
//!
//! - Windows avec le service installé : l'interface tourne sans droits administrateur et délègue
//!   l'indexation au service, qui la fait avec les droits du système.
//! - Sinon (développement, Linux, installation sans service) : l'hôte tourne ici ; sans droits
//!   administrateur, les volumes NTFS sont alors analysés de façon classique.
//!
//! La liaison avec le service s'établit toujours en arrière-plan : le démarrage de l'application
//! (et donc l'affichage de la fenêtre) n'attend jamais le service.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use findwren_host::{Client, Event, Host, Request, Response, SOCKET_NAME};
use parking_lot::Mutex;
use serde::Serialize;

pub type OnEvent = Arc<dyn Fn(Event) + Send + Sync>;
pub type OnState = Arc<dyn Fn(ServiceState) + Send + Sync>;
/// Appelé à chaque connexion réussie, avant que l'interface en soit prévenue : `fresh` indique
/// que le service n'a encore aucun paramètre (premier contact).
pub type OnConnect = Arc<dyn Fn(&Client, bool) + Send + Sync>;

/// Durée pendant laquelle l'interface affiche « connexion au service… » plutôt que « service arrêté ».
const CONNECTING_GRACE: Duration = Duration::from_secs(8);

/// État de la liaison avec le moteur, affiché par l'interface.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServiceState {
    /// `service` (moteur dans le service Windows) ou `local` (moteur dans l'application).
    pub mode: &'static str,
    /// Liaison établie avec le service (toujours vrai en mode local).
    pub connected: bool,
    /// Première connexion en cours (juste après le lancement de l'application).
    pub connecting: bool,
    /// Service inscrit auprès de Windows.
    pub installed: bool,
}

pub enum Backend {
    Local(Arc<Host>),
    Remote(Arc<Remote>),
}

pub struct Remote {
    /// Connexion active et son numéro : une ancienne connexion qui se ferme ne doit pas effacer la nouvelle.
    client: Mutex<Option<(u64, Arc<Client>)>>,
    generation: AtomicU64,
    on_event: OnEvent,
    on_state: OnState,
    on_connect: OnConnect,
    started: Instant,
    ever_connected: AtomicBool,
    stopping: AtomicBool,
}

impl Remote {
    fn current(&self) -> Option<Arc<Client>> {
        self.client.lock().as_ref().map(|(_, c)| c.clone())
    }

    fn state(&self) -> ServiceState {
        let connected = self.current().is_some_and(|c| c.is_alive());
        ServiceState {
            mode: "service",
            connected,
            connecting: !connected
                && !self.ever_connected.load(Ordering::Relaxed)
                && self.started.elapsed() < CONNECTING_GRACE,
            installed: true,
        }
    }

    /// Tente une connexion (délais d'attente bornés : jamais de blocage indéfini).
    fn connect(self: &Arc<Self>) -> std::io::Result<()> {
        let gen = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let me = Arc::downgrade(self);
        let on_close = Arc::new(move || {
            let Some(me) = me.upgrade() else { return };
            let mine = {
                let mut cur = me.client.lock();
                let mine = cur.as_ref().is_some_and(|(g, _)| *g == gen);
                if mine {
                    *cur = None;
                }
                mine
            };
            if mine {
                log::warn!("liaison avec le service FindWren perdue");
                (me.on_state)(me.state());
            }
        });
        let c = Arc::new(Client::connect(SOCKET_NAME, self.on_event.clone(), on_close)?);
        let fresh = match c.call(Request::Hello { version: env!("CARGO_PKG_VERSION").into() })? {
            Response::Hello { version, fresh } => {
                log::info!("connecté au service FindWren {version}");
                fresh
            }
            other => return Err(std::io::Error::other(format!("réponse inattendue : {other:?}"))),
        };
        // Synchronisation des paramètres avant d'annoncer la connexion à l'interface.
        (self.on_connect)(&c, fresh);
        *self.client.lock() = Some((gen, c));
        self.ever_connected.store(true, Ordering::Relaxed);
        (self.on_state)(self.state());
        Ok(())
    }

    /// Se connecte en arrière-plan, puis se reconnecte quand la liaison est perdue (service redémarré…).
    fn supervise(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("findwren-liaison".into()).spawn(move || {
            let mut delay = Duration::from_secs(2);
            let mut grace_signaled = false;
            loop {
                let Some(me) = me.upgrade() else { return };
                if me.stopping.load(Ordering::Relaxed) {
                    return;
                }
                if !me.current().is_some_and(|c| c.is_alive()) {
                    match me.connect() {
                        Ok(()) => delay = Duration::from_secs(2),
                        Err(e) => {
                            log::warn!("service FindWren injoignable : {e}");
                            // Service qui ne répond pas (délai dépassé) : les tentatives sont espacées.
                            if e.kind() == std::io::ErrorKind::TimedOut {
                                delay = (delay * 2).min(Duration::from_secs(30));
                            }
                        }
                    }
                }
                // Fin du délai de grâce sans connexion : l'interface passe à « service arrêté ».
                if !grace_signaled && me.started.elapsed() >= CONNECTING_GRACE {
                    grace_signaled = true;
                    if !me.ever_connected.load(Ordering::Relaxed) {
                        (me.on_state)(me.state());
                    }
                }
                drop(me);
                std::thread::sleep(delay);
            }
        });
    }
}

impl Backend {
    /// Hôte dans ce processus.
    pub fn local(host: Arc<Host>) -> Backend {
        Backend::Local(host)
    }

    /// Liaison avec le service. Ne bloque jamais : la connexion se fait en arrière-plan, et
    /// `on_connect` est appelé à chaque connexion réussie.
    pub fn remote(on_event: OnEvent, on_state: OnState, on_connect: OnConnect) -> Backend {
        let r = Arc::new(Remote {
            client: Mutex::new(None),
            generation: AtomicU64::new(0),
            on_event,
            on_state,
            on_connect,
            started: Instant::now(),
            ever_connected: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
        });
        r.supervise();
        Backend::Remote(r)
    }

    pub fn state(&self) -> ServiceState {
        match self {
            Backend::Local(_) => {
                ServiceState { mode: "local", connected: true, connecting: false, installed: service_installed() }
            }
            Backend::Remote(r) => r.state(),
        }
    }

    /// Envoie une requête au moteur.
    pub fn call(&self, req: Request) -> Result<Response, String> {
        let resp = match self {
            Backend::Local(h) => h.handle(req),
            Backend::Remote(r) => {
                let c = r.current().ok_or_else(|| {
                    if r.state().connecting {
                        "Connexion au service FindWren en cours…".to_owned()
                    } else {
                        "Le service FindWren est arrêté".to_owned()
                    }
                })?;
                c.call(req).map_err(|e| format!("Service FindWren : {e}"))?
            }
        };
        match resp {
            Response::Error(e) => Err(e),
            r => Ok(r),
        }
    }

    pub fn shutdown(&self) {
        match self {
            Backend::Local(h) => h.shutdown(),
            Backend::Remote(r) => r.stopping.store(true, Ordering::Relaxed),
        }
    }
}

/// Le service FindWren est-il inscrit auprès de Windows ?
#[cfg(windows)]
pub fn service_installed() -> bool {
    use windows_service::service::ServiceAccess;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .and_then(|m| m.open_service("FindWren", ServiceAccess::QUERY_STATUS))
        .is_ok()
}

#[cfg(not(windows))]
pub fn service_installed() -> bool {
    false
}
