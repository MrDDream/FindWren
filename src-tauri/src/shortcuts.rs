//! Raccourcis clavier globaux (lanceur rapide).

use std::str::FromStr;

use findwren_core::config::Settings;
use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

/// Raccourci global qui n'a pas pu être enregistré (déjà pris par une autre application…).
#[derive(Debug, Clone, Serialize)]
pub struct ShortcutError {
    pub action: String,
    pub keys: String,
    pub message: String,
}

/// Enregistre les raccourcis globaux décrits dans les paramètres ; renvoie ceux qui ont échoué.
pub fn register(app: &AppHandle, settings: &Settings) -> Vec<ShortcutError> {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let mut errors = Vec::new();
    for s in settings.shortcuts.iter().filter(|s| s.global && !s.keys.trim().is_empty()) {
        if let Err(e) = gs.register(s.keys.as_str()) {
            log::warn!("raccourci global « {} » indisponible : {e}", s.keys);
            let message = if e.to_string().to_lowercase().contains("already") {
                "Déjà utilisé par une autre application (PowerToys, menu système…)".to_owned()
            } else {
                e.to_string()
            };
            errors.push(ShortcutError { action: s.action.clone(), keys: s.keys.clone(), message });
        }
    }
    errors
}

/// Action associée au raccourci global pressé.
pub fn action_of(settings: &Settings, pressed: &Shortcut) -> Option<String> {
    settings
        .shortcuts
        .iter()
        .filter(|s| s.global)
        .find(|s| Shortcut::from_str(&s.keys).is_ok_and(|k| k == *pressed))
        .map(|s| s.action.clone())
}
