//! Client : l'interface parle à l'hôte du service par le canal local.

use std::collections::HashMap;
use std::io::{self, BufReader, BufWriter};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericNamespaced, Stream};
use parking_lot::Mutex;

use crate::proto::{read_frame, write_frame, ClientMsg, Event, Request, Response, ServerMsg, Shared};

type Pending = Arc<Mutex<HashMap<u64, mpsc::Sender<Response>>>>;

/// Délai maximal d'établissement de la connexion (le tube peut être occupé, ou le service figé).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Délai de réponse à `Hello` : le service doit répondre presque immédiatement.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// Délai de réponse des autres requêtes (large : une recherche sur un très gros index reste rapide).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// Connexion avec délai : sous Windows, `interprocess` attend sans limite qu'une instance du tube
/// se libère ; la tentative se fait donc dans un thread qu'on cesse d'attendre à l'expiration.
fn connect_stream(name: &str, timeout: Duration) -> io::Result<Stream> {
    let name = name.to_owned();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("findwren-connexion".into()).spawn(move || {
        let res = name.to_ns_name::<GenericNamespaced>().and_then(Stream::connect);
        // Si l'attente a expiré, le récepteur n'existe plus : la connexion tardive est refermée.
        let _ = tx.send(res);
    })?;
    match rx.recv_timeout(timeout) {
        Ok(res) => res,
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("le service FindWren ne répond pas (connexion impossible en {} s)", timeout.as_secs()),
        )),
    }
}

pub struct Client {
    writer: Mutex<BufWriter<Shared>>,
    pending: Pending,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
}

impl Client {
    /// Se connecte. `on_event` reçoit les événements ; `on_close` est appelé à la déconnexion.
    pub fn connect(
        name: &str,
        on_event: Arc<dyn Fn(Event) + Send + Sync>,
        on_close: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Client> {
        let shared = Shared(Arc::new(connect_stream(name, CONNECT_TIMEOUT)?));
        let recv = shared.clone();
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        {
            let pending = pending.clone();
            let alive = alive.clone();
            std::thread::Builder::new().name("findwren-service-lecture".into()).spawn(move || {
                let mut reader = BufReader::new(recv);
                loop {
                    match read_frame::<ServerMsg>(&mut reader) {
                        Ok(Some(ServerMsg::Reply { id, resp })) => {
                            if let Some(tx) = pending.lock().remove(&id) {
                                let _ = tx.send(resp);
                            }
                        }
                        Ok(Some(ServerMsg::Event { ev })) => on_event(ev),
                        Ok(None) => break,
                        Err(e) => {
                            log::warn!("liaison avec le service : {e}");
                            break;
                        }
                    }
                }
                alive.store(false, Ordering::SeqCst);
                // Les appels en attente échouent (leurs canaux sont fermés).
                pending.lock().clear();
                on_close();
            })?;
        }
        Ok(Client { writer: Mutex::new(BufWriter::new(shared)), pending, next: AtomicU64::new(1), alive })
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Envoie une requête et attend la réponse (délai selon la requête).
    pub fn call(&self, req: Request) -> io::Result<Response> {
        let timeout = if matches!(req, Request::Hello { .. }) { HELLO_TIMEOUT } else { CALL_TIMEOUT };
        self.call_timeout(req, timeout)
    }

    /// Envoie une requête et attend la réponse au plus `timeout`.
    pub fn call_timeout(&self, req: Request, timeout: Duration) -> io::Result<Response> {
        if !self.is_alive() {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "service FindWren déconnecté"));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.pending.lock().insert(id, tx);
        if let Err(e) = write_frame(&mut *self.writer.lock(), &ClientMsg { id, req }) {
            self.pending.lock().remove(&id);
            return Err(e);
        }
        match rx.recv_timeout(timeout) {
            Ok(r) => Ok(r),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.pending.lock().remove(&id);
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("le service FindWren n'a pas répondu en {} s", timeout.as_secs()),
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(io::Error::new(io::ErrorKind::ConnectionAborted, "service FindWren déconnecté"))
            }
        }
    }
}
