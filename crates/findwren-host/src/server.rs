//! Serveur : expose l'hôte sur un canal local (tube nommé sous Windows, socket Unix ailleurs).

use std::io::{BufReader, BufWriter};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions};
use parking_lot::Mutex;

use crate::host::Host;
use crate::proto::{read_frame, write_frame, ClientMsg, Event, ServerMsg, Shared};

type Writer = Arc<Mutex<BufWriter<Shared>>>;

/// Diffuse les événements de l'hôte à tous les clients connectés.
#[derive(Clone, Default)]
pub struct Broadcaster {
    clients: Arc<Mutex<Vec<(u64, Writer)>>>,
}

impl Broadcaster {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fonction d'émission à passer à [`Host::start`].
    pub fn emitter(&self) -> Arc<dyn Fn(Event) + Send + Sync> {
        let me = self.clone();
        Arc::new(move |ev| me.send(ev))
    }

    fn send(&self, ev: Event) {
        let clients: Vec<(u64, Writer)> = self.clients.lock().clone();
        let msg = ServerMsg::Event { ev };
        for (id, w) in clients {
            if write_frame(&mut *w.lock(), &msg).is_err() {
                self.remove(id);
            }
        }
    }

    fn add(&self, id: u64, w: Writer) {
        self.clients.lock().push((id, w));
    }

    fn remove(&self, id: u64) {
        self.clients.lock().retain(|(c, _)| *c != id);
    }
}

/// Droits du tube nommé : SYSTEM et administrateurs en contrôle total, utilisateurs connectés
/// à la session (interactifs, y compris Bureau à distance) en lecture/écriture.
#[cfg(windows)]
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";

/// Écoute les connexions jusqu'à ce que `stop` passe à vrai (vérifié à chaque connexion).
pub fn serve(host: Arc<Host>, bc: Broadcaster, name: &str, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let ns = name.to_ns_name::<GenericNamespaced>()?;
    #[allow(unused_mut)]
    let mut opts = ListenerOptions::new().name(ns);
    #[cfg(windows)]
    {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        use interprocess::os::windows::security_descriptor::SecurityDescriptor;
        let sddl = widestring::U16CString::from_str(PIPE_SDDL).map_err(std::io::Error::other)?;
        opts = opts.security_descriptor(SecurityDescriptor::deserialize(&sddl)?);
    }
    let listener = opts.create_sync()?;
    log::info!("à l'écoute sur « {name} »");
    let next_id = AtomicU64::new(1);
    for conn in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let conn = match conn {
            Ok(c) => c,
            Err(e) => {
                log::warn!("connexion refusée : {e}");
                continue;
            }
        };
        let id = next_id.fetch_add(1, Ordering::Relaxed);
        let host = host.clone();
        let bc = bc.clone();
        let _ = std::thread::Builder::new().name(format!("findwren-client-{id}")).spawn(move || {
            let shared = Shared(Arc::new(conn));
            let writer: Writer = Arc::new(Mutex::new(BufWriter::new(shared.clone())));
            bc.add(id, writer.clone());
            let prefix = format!("c{id}:");
            let mut reader = BufReader::new(shared);
            loop {
                let msg: ClientMsg = match read_frame(&mut reader) {
                    Ok(Some(m)) => m,
                    Ok(None) => break,
                    Err(e) => {
                        log::warn!("client {id} : {e}");
                        break;
                    }
                };
                let host = host.clone();
                let writer = writer.clone();
                let prefix = prefix.clone();
                // Chaque requête dans son propre thread : une recherche longue ne bloque pas les autres.
                std::thread::spawn(move || {
                    let mut req = msg.req;
                    req.scope_tabs(&prefix);
                    let resp = host.handle(req);
                    let _ = write_frame(&mut *writer.lock(), &ServerMsg::Reply { id: msg.id, resp });
                });
            }
            bc.remove(id);
            host.close_tabs_with_prefix(&prefix);
            log::info!("client {id} déconnecté");
        });
    }
    Ok(())
}

/// Débloque l'attente de connexion de [`serve`] (après avoir positionné `stop`).
pub fn wake(name: &str) {
    if let Ok(ns) = name.to_ns_name::<GenericNamespaced>() {
        let _ = interprocess::local_socket::Stream::connect(ns);
    }
}
