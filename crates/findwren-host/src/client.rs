//! Client : l'interface parle à l'hôte du service par le canal local.

use std::collections::HashMap;
use std::io::{self, BufReader, BufWriter};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericNamespaced, Stream};
use parking_lot::Mutex;

use crate::proto::{read_frame, write_frame, ClientMsg, Event, Request, Response, ServerMsg, Shared};

type Pending = Arc<Mutex<HashMap<u64, mpsc::Sender<Response>>>>;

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
        let ns = name.to_ns_name::<GenericNamespaced>()?;
        let shared = Shared(Arc::new(Stream::connect(ns)?));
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

    /// Envoie une requête et attend la réponse.
    pub fn call(&self, req: Request) -> io::Result<Response> {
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
        rx.recv().map_err(|_| io::Error::new(io::ErrorKind::ConnectionAborted, "service FindWren déconnecté"))
    }
}
