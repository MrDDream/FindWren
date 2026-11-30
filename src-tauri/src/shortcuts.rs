//! Raccourci clavier global (lanceur rapide).

use findwren_core::config::Settings;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::GlobalShortcutExt;

/// Enregistre les raccourcis globaux décrits dans les paramètres.
pub fn register(app: &AppHandle, settings: &Settings) {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    for s in settings.shortcuts.iter().filter(|s| s.global && !s.keys.trim().is_empty()) {
        if let Err(e) = gs.register(s.keys.as_str()) {
            log::warn!("raccourci global « {} » indisponible : {e}", s.keys);
        }
    }
}
