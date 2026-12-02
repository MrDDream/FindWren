//! Service Windows de FindWren.
//!
//! Le service tourne sous le compte système : il peut lire directement la MFT et suivre le journal
//! USN, sans que l'interface ait besoin des droits administrateur. Il expose le moteur sur un tube
//! nommé (`\\.\pipe\findwren-moteur`) auquel l'interface se connecte.
//!
//! Commandes :
//! - `install` / `uninstall` : inscription auprès du gestionnaire de services (installeur) ;
//! - `start` / `stop` : démarrage et arrêt ;
//! - `console` : exécution au premier plan (tests, développement, y compris hors Windows) ;
//! - sans argument : point d'entrée appelé par le gestionnaire de services.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use findwren_core::config::{EngineSettings, Paths};
use findwren_host::{serve, Broadcaster, Host, SOCKET_NAME};

#[cfg_attr(not(windows), allow(dead_code))]
const SERVICE_NAME: &str = "FindWren";

fn init_log(paths: &Paths, to_file: bool) {
    let mut b = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    if to_file {
        let _ = std::fs::create_dir_all(&paths.data);
        let file = paths.data.join("service.log");
        // Journal remis à zéro au-delà de 5 Mo.
        if std::fs::metadata(&file).is_ok_and(|m| m.len() > 5 << 20) {
            let _ = std::fs::remove_file(&file);
        }
        if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
            b.target(env_logger::Target::Pipe(Box::new(f)));
        }
    }
    let _ = b.try_init();
}

/// Les paniques (dans n'importe quel thread) sont écrites dans le journal, avec la pile d'appels :
/// sans cela, un thread du service qui s'arrête ne laisse aucune trace.
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("sans nom");
        let bt = std::backtrace::Backtrace::force_capture();
        log::error!("panique dans le thread « {name} » : {info}\n{bt}");
        default(info);
    }));
}

/// Démarre l'hôte et le serveur ; renvoie une fonction d'arrêt.
fn start_host(paths: Paths, name: &str) -> anyhow::Result<impl FnOnce()> {
    log::info!("hôte : chargement des paramètres");
    let settings_file = paths.engine_file();
    let settings = EngineSettings::load(&settings_file);
    log::info!("hôte : démarrage ({})", if settings.is_some() { "paramètres trouvés" } else { "premier démarrage" });
    let bc = Broadcaster::new();
    let save = {
        let f = settings_file.clone();
        Box::new(move |s: &EngineSettings| {
            if let Err(e) = s.save(&f) {
                log::warn!("enregistrement des paramètres du moteur impossible : {e}");
            }
        })
    };
    let host = Host::start(paths, settings, save, bc.emitter());
    log::info!("hôte : lancement du serveur");
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let (host, bc, stop, name) = (host.clone(), bc.clone(), stop.clone(), name.to_owned());
        std::thread::Builder::new().name("findwren-serveur".into()).spawn(move || {
            if let Err(e) = serve(host, bc, &name, stop) {
                log::error!("serveur arrêté : {e}");
            }
        })?
    };
    let name = name.to_owned();
    Ok(move || {
        log::info!("arrêt du service");
        stop.store(true, Ordering::SeqCst);
        findwren_host::server::wake(&name);
        let _ = server.join();
        host.shutdown();
    })
}

fn console() -> anyhow::Result<()> {
    let paths = if cfg!(windows) { Paths::service_paths() } else { Paths::default_paths() };
    init_log(&paths, false);
    install_panic_hook();
    let name = std::env::var("FINDWREN_SOCKET").unwrap_or_else(|_| SOCKET_NAME.to_owned());
    let stop = start_host(paths, &name)?;
    log::info!("service en console : Entrée pour arrêter");
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    stop();
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let arg = std::env::args().nth(1).unwrap_or_default();
    match arg.as_str() {
        "console" => console(),
        #[cfg(windows)]
        "install" => win::install(),
        #[cfg(windows)]
        "uninstall" => win::uninstall(),
        #[cfg(windows)]
        "start" => win::start(),
        #[cfg(windows)]
        "stop" => win::stop(),
        #[cfg(windows)]
        "" | "run" => win::run(),
        _ => {
            eprintln!("usage : findwren-service [install | uninstall | start | stop | console]");
            std::process::exit(2);
        }
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::OsString;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use findwren_core::config::Paths;
    use windows_service::service::{
        ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept, ServiceErrorControl,
        ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState,
        ServiceStatus, ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    use windows_service::{define_windows_service, service_dispatcher};

    use super::{init_log, install_panic_hook, start_host, SERVICE_NAME};

    const SERVICE_TYPE: ServiceType = ServiceType::OWN_PROCESS;

    pub fn install() -> anyhow::Result<()> {
        let manager = ServiceManager::local_computer(
            None::<&str>,
            ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
        )?;
        let access = ServiceAccess::QUERY_STATUS | ServiceAccess::CHANGE_CONFIG | ServiceAccess::START;
        let info = ServiceInfo {
            name: OsString::from(SERVICE_NAME),
            display_name: OsString::from("FindWren — indexation des fichiers"),
            service_type: SERVICE_TYPE,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: std::env::current_exe()?,
            launch_arguments: vec![],
            dependencies: vec![],
            account_name: None, // compte système
            account_password: None,
        };
        // Réinstallation (mise à jour) : on reprend le service existant.
        let service = match manager.open_service(SERVICE_NAME, access) {
            Ok(s) => {
                s.change_config(&info)?;
                s
            }
            Err(_) => manager.create_service(&info, access)?,
        };
        service.set_description(
            "Tient à jour l'index des fichiers de FindWren (lecture de la MFT et du journal USN des volumes NTFS).",
        )?;
        service.set_delayed_auto_start(true)?;
        // Redémarrage automatique en cas d'arrêt inattendu.
        service.update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 3600)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![
                ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(5) },
                ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(30) },
                ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(120) },
            ]),
        })?;
        service.set_failure_actions_on_non_crash_failures(true)?;
        println!("service FindWren installé");
        Ok(())
    }

    fn wait_for(service: &windows_service::service::Service, state: ServiceState) -> anyhow::Result<()> {
        let t0 = Instant::now();
        while service.query_status()?.current_state != state {
            anyhow::ensure!(
                t0.elapsed() < Duration::from_secs(30),
                "le service FindWren n'a pas atteint l'état {state:?} en 30 s"
            );
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(())
    }

    pub fn stop() -> anyhow::Result<()> {
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
        let Ok(service) = manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP) else {
            return Ok(());
        };
        if service.query_status()?.current_state != ServiceState::Stopped {
            let _ = service.stop();
            wait_for(&service, ServiceState::Stopped)?;
        }
        Ok(())
    }

    pub fn start() -> anyhow::Result<()> {
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
        let service = manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::START)?;
        if service.query_status()?.current_state != ServiceState::Running {
            service.start::<&str>(&[])?;
            wait_for(&service, ServiceState::Running)?;
        }
        Ok(())
    }

    pub fn uninstall() -> anyhow::Result<()> {
        stop()?;
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
        if let Ok(service) = manager.open_service(SERVICE_NAME, ServiceAccess::DELETE) {
            service.delete()?;
        }
        println!("service FindWren désinstallé");
        Ok(())
    }

    pub fn run() -> anyhow::Result<()> {
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)?;
        Ok(())
    }

    define_windows_service!(ffi_service_main, service_main);

    fn service_main(_args: Vec<OsString>) {
        let paths = Paths::service_paths();
        init_log(&paths, true);
        install_panic_hook();
        if let Err(e) = run_service(paths) {
            log::error!("service : {e:#}");
        }
    }

    fn status(state: ServiceState, accept: ServiceControlAccept, wait: Duration) -> ServiceStatus {
        ServiceStatus {
            service_type: SERVICE_TYPE,
            current_state: state,
            controls_accepted: accept,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: wait,
            process_id: None,
        }
    }

    fn run_service(paths: Paths) -> anyhow::Result<()> {
        let (tx, rx) = mpsc::channel();
        let handler = move |ev| match ev {
            ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
                let _ = tx.send(());
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        };
        let handle = service_control_handler::register(SERVICE_NAME, handler)?;
        // « En cours d'exécution » est signalé tout de suite : le chargement de l'index se fait en
        // arrière-plan, et le gestionnaire de services n'a pas à attendre (ni `start` à expirer).
        handle.set_service_status(status(
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            Duration::default(),
        ))?;
        log::info!("service démarré (version {})", env!("CARGO_PKG_VERSION"));
        let stop = match start_host(paths, super::SOCKET_NAME) {
            Ok(stop) => stop,
            Err(e) => {
                let mut st = status(ServiceState::Stopped, ServiceControlAccept::empty(), Duration::default());
                st.exit_code = ServiceExitCode::ServiceSpecific(1);
                let _ = handle.set_service_status(st);
                return Err(e);
            }
        };
        log::info!("service prêt");
        let _ = rx.recv();
        // L'enregistrement de l'index peut prendre quelques secondes.
        handle.set_service_status(status(
            ServiceState::StopPending,
            ServiceControlAccept::empty(),
            Duration::from_secs(30),
        ))?;
        stop();
        handle.set_service_status(status(ServiceState::Stopped, ServiceControlAccept::empty(), Duration::default()))?;
        Ok(())
    }
}
