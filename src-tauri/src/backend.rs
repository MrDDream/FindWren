//! Accès au moteur : le service Windows (par le tube nommé) ou, à défaut, un hôte dans ce processus.
//!
//! - Windows avec le service installé : l'interface tourne sans droits administrateur et délègue
//!   l'indexation au service, qui la fait avec les droits du système.
//! - Sinon (développement, Linux, installation sans service) : l'hôte tourne ici ; sans droits
//!   administrateur, les volumes NTFS sont alors analysés de façon classique.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use findwren_host::{Client, Event, Host, Request, Response, SOCKET_NAME};
use parking_lot::Mutex;
use serde::Serialize;

pub type OnEvent = Arc<dyn Fn(Event) + Send + Sync>;

/// État de la liaison avec le moteur, affiché par l'interface.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServiceState {
    /// `service` (moteur dans le service Windows) ou `local` (moteur dans l'application).
    pub mode: &'static str,
    /// Liaison établie avec le service (toujours vrai en mode local).
    pub connected: bool,
    /// Service inscrit auprès de Windows.
    pub installed: bool,
}

pub enum Backend {
    Local(Arc<Host>),
    Remote(Arc<Remote>),
}

pub struct Remote {
    client: Mutex<Option<Arc<Client>>>,
    on_event: OnEvent,
    on_state: Arc<dyn Fn(ServiceState) + Send + Sync>,
    stopping: AtomicBool,
}

impl Remote {
    /// Tente une connexion ; `Ok(fresh)` si elle réussit.
    fn connect(self: &Arc<Self>) -> std::io::Result<bool> {
        let me = Arc::downgrade(self);
        let on_close = Arc::new(move || {
            if let Some(me) = me.upgrade() {
                *me.client.lock() = None;
                (me.on_state)(ServiceState { mode: "service", connected: false, installed: true });
            }
        });
        let c = Client::connect(SOCKET_NAME, self.on_event.clone(), on_close)?;
        let fresh = match c.call(Request::Hello { version: env!("CARGO_PKG_VERSION").into() })? {
            Response::Hello { version, fresh } => {
                log::info!("connecté au service FindWren {version}");
                fresh
            }
            other => return Err(std::io::Error::other(format!("réponse inattendue : {other:?}"))),
        };
        *self.client.lock() = Some(Arc::new(c));
        (self.on_state)(ServiceState { mode: "service", connected: true, installed: true });
        Ok(fresh)
    }

    /// Se reconnecte en arrière-plan quand la liaison est perdue (service redémarré…).
    fn supervise(self: &Arc<Self>, on_reconnect: Arc<dyn Fn() + Send + Sync>) {
        let me = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("findwren-liaison".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            let Some(me) = me.upgrade() else { return };
            if me.stopping.load(Ordering::Relaxed) {
                return;
            }
            if me.client.lock().as_ref().is_some_and(|c| c.is_alive()) {
                continue;
            }
            if me.connect().is_ok() {
                on_reconnect();
            }
        });
    }
}

impl Backend {
    /// Hôte dans ce processus.
    pub fn local(host: Arc<Host>) -> Backend {
        Backend::Local(host)
    }

    /// Liaison avec le service. Renvoie aussi `fresh` (le service n'a encore aucun paramètre) ;
    /// `None` si la première connexion échoue (la liaison est retentée en arrière-plan).
    pub fn remote(
        on_event: OnEvent,
        on_state: Arc<dyn Fn(ServiceState) + Send + Sync>,
        on_reconnect: Arc<dyn Fn() + Send + Sync>,
    ) -> (Backend, Option<bool>) {
        let r = Arc::new(Remote { client: Mutex::new(None), on_event, on_state, stopping: AtomicBool::new(false) });
        let fresh = r.connect().ok();
        r.supervise(on_reconnect);
        (Backend::Remote(r), fresh)
    }

    pub fn state(&self) -> ServiceState {
        match self {
            Backend::Local(_) => ServiceState { mode: "local", connected: true, installed: service_installed() },
            Backend::Remote(r) => ServiceState {
                mode: "service",
                connected: r.client.lock().as_ref().is_some_and(|c| c.is_alive()),
                installed: true,
            },
        }
    }

    /// Envoie une requête au moteur.
    pub fn call(&self, req: Request) -> Result<Response, String> {
        let resp = match self {
            Backend::Local(h) => h.handle(req),
            Backend::Remote(r) => {
                let c = r.client.lock().clone().ok_or("Le service FindWren est arrêté")?;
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
