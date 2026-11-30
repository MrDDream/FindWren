//! Intégration système : démarrage avec Windows, « Ouvrir avec ».

use std::process::Command;

#[cfg(windows)]
fn hidden(cmd: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

/// Active ou désactive le lancement à l'ouverture de session (clé `Run` de l'utilisateur).
///
/// L'interface n'a plus besoin des droits administrateur (le service s'en charge) : une simple
/// clé de registre suffit, sans invite UAC ni tâche planifiée.
#[cfg(windows)]
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Ok(()); // jamais de démarrage automatique pointant vers un exécutable de développement
    }
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let out = if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        hidden(Command::new("reg").args([
            "add",
            KEY,
            "/v",
            "FindWren",
            "/t",
            "REG_SZ",
            "/d",
            &format!("\"{}\" --hidden", exe.display()),
            "/f",
        ]))
        .output()
    } else {
        hidden(Command::new("reg").args(["delete", KEY, "/v", "FindWren", "/f"])).output()
    }
    .map_err(|e| e.to_string())?;
    if out.status.success() || !enabled {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Démarre le service FindWren (Windows demande l'autorisation administrateur).
#[cfg(windows)]
pub fn start_service() -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let svc = exe.with_file_name("findwren-service.exe");
    if !svc.exists() {
        return Err("findwren-service.exe introuvable : réinstallez FindWren".into());
    }
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, file, args) = (w("runas"), w(&svc.to_string_lossy()), w("start"));
    let h = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        )
    };
    // Valeur > 32 : succès (convention historique de ShellExecute).
    if h.0 as isize > 32 {
        Ok(())
    } else {
        Err("Démarrage du service refusé ou annulé".into())
    }
}

#[cfg(not(windows))]
pub fn start_service() -> Result<(), String> {
    Err("Le service n'existe que sous Windows".into())
}

#[cfg(not(windows))]
pub fn set_autostart(_enabled: bool) -> Result<(), String> {
    Ok(())
}

/// Boîte « Ouvrir avec » de Windows.
#[cfg(windows)]
pub fn open_with(path: &str) -> Result<(), String> {
    hidden(Command::new("rundll32.exe").args(["shell32.dll,OpenAs_RunDLL", path]))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(not(windows))]
pub fn open_with(path: &str) -> Result<(), String> {
    Command::new("xdg-open").arg(path).spawn().map(|_| ()).map_err(|e| e.to_string())
}
