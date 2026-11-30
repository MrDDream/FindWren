//! Hôte du moteur FindWren et protocole entre l'interface et l'hôte.
//!
//! - [`host::Host`] : moteur, onglets de recherche, doublons, contenu, paramètres du moteur.
//! - [`server`] / [`client`] : l'hôte exposé par le service Windows sur un tube nommé, et
//!   l'interface (sans droits administrateur) qui s'y connecte.

pub mod client;
pub mod host;
pub mod proto;
pub mod server;

pub use client::Client;
pub use host::Host;
pub use proto::{ContentStatus, DupesSnapshot, Event, Request, Response, SearchRequest, SearchResponse, SOCKET_NAME};
pub use server::{serve, Broadcaster};

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use findwren_core::config::{EngineSettings, Paths, VolumeConfig};
    use findwren_core::volumes::DriveKind;

    use super::*;

    /// L'interface pilote un hôte distant par le canal local : recherche, lignes, événements.
    #[test]
    fn client_talks_to_server() {
        let tree = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tree.path().join("Documents")).unwrap();
        std::fs::write(tree.path().join("Documents/rapport.pdf"), b"%PDF").unwrap();
        std::fs::write(tree.path().join("Documents/notes.txt"), b"x").unwrap();
        let data = tempfile::tempdir().unwrap();
        let paths = Paths { config: data.path().join("cfg"), data: data.path().join("data") };
        let settings = EngineSettings {
            volumes: vec![VolumeConfig {
                key: tree.path().to_string_lossy().into_owned(),
                label: "Test".into(),
                enabled: true,
                kind: DriveKind::Fixed,
                fs: "local".into(),
                rescan_minutes: 60,
            }],
            exclusions: Vec::new(),
            compute_hashes: false,
            index_new_drives: false,
            ..Default::default()
        };
        let saved = Arc::new(AtomicUsize::new(0));
        let s2 = saved.clone();
        let bc = Broadcaster::new();
        // Sans découverte des disques : seul le dossier de test est indexé.
        let host = Host::start_with(
            paths,
            Some(settings),
            Box::new(move |_| {
                s2.fetch_add(1, Ordering::SeqCst);
            }),
            bc.emitter(),
            false,
        );
        let name = format!("findwren-test-{}", std::process::id());
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (host, bc, name, stop) = (host.clone(), bc.clone(), name.clone(), stop.clone());
            std::thread::spawn(move || serve(host, bc, &name, stop).unwrap());
        }
        let events = Arc::new(AtomicUsize::new(0));
        let ev2 = events.clone();
        let client = {
            let t0 = Instant::now();
            loop {
                let ev2 = ev2.clone();
                match Client::connect(
                    &name,
                    Arc::new(move |_| {
                        ev2.fetch_add(1, Ordering::SeqCst);
                    }),
                    Arc::new(|| {}),
                ) {
                    Ok(c) => break c,
                    Err(_) if t0.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(50)),
                    Err(e) => panic!("connexion impossible : {e}"),
                }
            }
        };
        assert!(matches!(
            client.call(Request::Hello { version: "test".into() }).unwrap(),
            Response::Hello { fresh: false, .. }
        ));
        // Attente de l'indexation.
        let t0 = Instant::now();
        loop {
            let Response::Status(st) = client.call(Request::Status).unwrap() else { panic!() };
            if st.state == "ready" && st.entries >= 4 {
                break;
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "indexation trop longue : {st:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        let req = SearchRequest {
            tab: "t1".into(),
            query: "rapport".into(),
            filters: Default::default(),
            sort: findwren_core::SortKey::Name,
            desc: false,
        };
        let Response::Search(r) = client.call(Request::Search(req)).unwrap() else { panic!() };
        assert_eq!(r.total, 1);
        let Response::Rows(rows) = client.call(Request::Rows { tab: "t1".into(), offset: 0, limit: 10 }).unwrap()
        else {
            panic!()
        };
        assert_eq!(rows[0].name, "rapport.pdf");
        // Les onglets sont propres à chaque client : l'hôte les range sous un préfixe.
        assert!(host.rows("t1", 0, 10).is_empty());
        // Paramètres modifiés par l'interface : enregistrés par l'hôte.
        let Response::Settings(mut s) = client.call(Request::GetSettings).unwrap() else { panic!() };
        s.include_hidden = true;
        let before = saved.load(Ordering::SeqCst);
        assert!(matches!(client.call(Request::SetSettings(s)).unwrap(), Response::Ok));
        assert!(saved.load(Ordering::SeqCst) > before);
        // « Fichiers cachés » modifié : l'hôte prévient les clients que les résultats ont changé.
        assert!(events.load(Ordering::SeqCst) > 0, "aucun événement reçu");
        stop.store(true, Ordering::SeqCst);
        server::wake(&name);
        host.shutdown();
    }

    /// Service réellement installé et démarré (CI Windows, après `findwren-service install` et `start`).
    #[test]
    #[ignore]
    fn connects_to_installed_service() {
        let t0 = Instant::now();
        let client = loop {
            match Client::connect(SOCKET_NAME, Arc::new(|_| {}), Arc::new(|| {})) {
                Ok(c) => break c,
                Err(e) if t0.elapsed() > Duration::from_secs(30) => panic!("service injoignable : {e}"),
                Err(_) => std::thread::sleep(Duration::from_millis(250)),
            }
        };
        let Response::Hello { version, .. } = client.call(Request::Hello { version: "ci".into() }).unwrap() else {
            panic!()
        };
        eprintln!("service FindWren {version}");
        // Le service lit la MFT de C: avec les droits du système.
        let t0 = Instant::now();
        loop {
            let Response::Status(st) = client.call(Request::Status).unwrap() else { panic!() };
            if st.state == "ready" && st.entries > 100_000 {
                eprintln!("{} entrées, lecture NTFS : {}", st.entries, st.admin);
                assert!(st.admin, "le service devrait lire la MFT directement");
                break;
            }
            assert!(t0.elapsed() < Duration::from_secs(180), "indexation trop longue : {st:?}");
            std::thread::sleep(Duration::from_millis(500));
        }
        let req = SearchRequest {
            tab: "ci".into(),
            query: "cmd.exe".into(),
            filters: Default::default(),
            sort: findwren_core::SortKey::Name,
            desc: false,
        };
        let Response::Search(r) = client.call(Request::Search(req)).unwrap() else { panic!() };
        assert!(r.total >= 1, "cmd.exe introuvable");
    }
}
