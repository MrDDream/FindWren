//! Journal de l'application : `%LOCALAPPDATA%\FindWren\findwren.log` (en plus de la sortie d'erreur),
//! paniques journalisées avec leur pile d'appels, et message à l'écran quand FindWren ne peut pas
//! démarrer (sans cela, l'application publiée — sans console — disparaîtrait sans rien dire).

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

/// Au-delà, le journal est remis à zéro au lancement.
const MAX_LOG: u64 = 5 << 20;

/// Écrit à la fois dans le fichier journal et sur la sortie d'erreur.
struct Tee(Option<File>);

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(f) = &mut self.0 {
            let _ = f.write_all(buf);
        }
        let _ = std::io::stderr().write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(f) = &mut self.0 {
            let _ = f.flush();
        }
        Ok(())
    }
}

/// Chemin du journal de l'application.
pub fn log_file() -> PathBuf {
    findwren_core::config::Paths::default_paths().data.join("findwren.log")
}

/// Met en place le journal et l'interception des paniques.
pub fn init() {
    let path = log_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG) {
        let _ = std::fs::remove_file(&path);
    }
    let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok();
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .target(env_logger::Target::Pipe(Box::new(Tee(file))))
        .try_init();
    log::info!("FindWren {} : lancement", env!("CARGO_PKG_VERSION"));

    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("sans nom").to_owned();
        let bt = std::backtrace::Backtrace::force_capture();
        log::error!("panique dans le thread « {name} » : {info}\n{bt}");
        default(info);
        // Une panique du thread principal arrête l'application : on le dit à l'utilisateur.
        if name == "main" {
            fatal(&info.to_string());
        }
    }));
}

/// Signale une erreur fatale : journal, puis boîte de message sous Windows.
pub fn fatal(msg: &str) {
    log::error!("erreur fatale : {msg}");
    show_error(&format!(
        "FindWren a rencontré une erreur et doit s'arrêter :\n\n{msg}\n\nJournal : {}",
        log_file().display()
    ));
}

#[cfg(windows)]
fn show_error(text: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (w(text), w("FindWren"));
    unsafe {
        let _ = MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONERROR);
    }
}

#[cfg(not(windows))]
fn show_error(_text: &str) {}
