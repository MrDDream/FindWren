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
pub use proto::{
    ContentStatus, DupesSnapshot, Event, Request, Response, SearchRequest, SearchResponse, Secret, ShareCred,
    SOCKET_NAME,
};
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

    /// Exécute `f` dans un thread et échoue (au lieu de bloquer le test) s'il ne rend pas la main.
    fn within<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| panic!("bloqué : {what}"))
    }

    fn content_settings(on: bool) -> EngineSettings {
        EngineSettings {
            volumes: Vec::new(),
            exclusions: Vec::new(),
            index_content: on,
            compute_hashes: false,
            index_new_drives: false,
            ..Default::default()
        }
    }

    /// Contenu activé dès le démarrage : l'hôte démarre et répond (ancien interblocage sur `content`).
    #[test]
    fn starts_with_content_enabled() {
        let data = tempfile::tempdir().unwrap();
        let paths = Paths { config: data.path().join("cfg"), data: data.path().join("data") };
        let host = within("démarrage de l'hôte", move || {
            Host::start_with(paths, Some(content_settings(true)), Box::new(|_| {}), Arc::new(|_| {}), false)
        });
        // Plusieurs interrogations : l'ouverture du contenu se fait en arrière-plan.
        for _ in 0..10 {
            let h = host.clone();
            let r = within("état du contenu", move || h.handle(Request::ContentStatus));
            assert!(matches!(r, Response::Content(_)), "{r:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
        let h = host.clone();
        within("arrêt de l'hôte", move || h.shutdown());
    }

    /// Premier contact de l'interface : activer le contenu par `SetSettings` ne bloque pas l'hôte.
    #[test]
    fn enabling_content_does_not_deadlock() {
        let data = tempfile::tempdir().unwrap();
        let paths = Paths { config: data.path().join("cfg"), data: data.path().join("data") };
        let host = Host::start_with(paths, Some(content_settings(false)), Box::new(|_| {}), Arc::new(|_| {}), false);
        let h = host.clone();
        let r = within("activation du contenu", move || h.handle(Request::SetSettings(content_settings(true))));
        assert!(matches!(r, Response::Ok), "{r:?}");
        let h = host.clone();
        let r = within("état du contenu", move || h.handle(Request::ContentStatus));
        let Response::Content(c) = r else { panic!("{r:?}") };
        assert!(c.enabled);
        let h = host.clone();
        within("arrêt de l'hôte", move || h.shutdown());
    }

    /// Partages réseau : chemin non UNC refusé, mot de passe jamais affiché, liste vide au départ.
    #[test]
    fn share_requests() {
        let data = tempfile::tempdir().unwrap();
        let paths = Paths { config: data.path().join("cfg"), data: data.path().join("data") };
        let settings = EngineSettings { volumes: Vec::new(), compute_hashes: false, ..Default::default() };
        let host = Host::start_with(paths, Some(settings), Box::new(|_| {}), Arc::new(|_| {}), false);
        let req =
            Request::ShareConnect { path: r"C:\Users".into(), user: "moi".into(), password: Secret("s3cret".into()) };
        assert!(!format!("{req:?}").contains("s3cret"));
        assert!(matches!(host.handle(req), Response::Error(e) if e.contains("serveur")));
        assert!(matches!(host.handle(Request::Shares), Response::Shares(v) if v.is_empty()));
        assert!(matches!(host.handle(Request::ShareForget { share: r"\\NAS\x".into() }), Response::Ok));
        host.shutdown();
    }
}
