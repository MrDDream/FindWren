//! Intégration système : démarrage avec Windows, « Ouvrir avec ».

use std::process::Command;

#[cfg(windows)]
fn hidden(cmd: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

/// Active ou désactive le lancement à l'ouverture de session.
///
/// Sous Windows on passe par une tâche planifiée « avec les privilèges les plus élevés » :
/// FindWren a besoin des droits administrateur et une simple clé `Run` afficherait l'invite UAC
/// à chaque démarrage.
#[cfg(windows)]
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Ok(()); // jamais de tâche planifiée pointant vers un exécutable de développement
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = if enabled {
        hidden(Command::new("schtasks").args([
            "/Create",
            "/F",
            "/TN",
            "FindWren",
            "/SC",
            "ONLOGON",
            "/RL",
            "HIGHEST",
            "/TR",
            &format!("\"{}\" --hidden", exe.display()),
        ]))
        .output()
    } else {
        hidden(Command::new("schtasks").args(["/Delete", "/F", "/TN", "FindWren"])).output()
    }
    .map_err(|e| e.to_string())?;
    if out.status.success() || !enabled {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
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
