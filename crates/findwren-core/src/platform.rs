//! Petits services système dépendant de la plateforme.

/// Vrai si la machine fonctionne sur batterie (les calculs lourds attendent le secteur).
#[cfg(windows)]
pub fn on_battery() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut st = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut st).is_ok() && st.ACLineStatus == 0 }
}

#[cfg(not(windows))]
pub fn on_battery() -> bool {
    // Linux : /sys/class/power_supply/AC*/online vaut 0 sur batterie.
    let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") else { return false };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("ac") || name.starts_with("adp") {
            if let Ok(s) = std::fs::read_to_string(e.path().join("online")) {
                return s.trim() == "0";
            }
        }
    }
    false
}

/// Passe le thread courant en priorité d'arrière-plan (E/S et processeur).
#[cfg(windows)]
pub fn set_background_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

#[cfg(not(windows))]
pub fn set_background_priority() {}
