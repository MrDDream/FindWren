//! Commandes appelées par l'interface.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use findwren_core::config::Settings;
use findwren_core::dupes::DupMode;
use findwren_core::volumes::{space, DriveKind};
use findwren_core::{row, IndexStatus, Row};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::state::{AppState, ContentStatus, DupesSnapshot, SearchRequest, SearchResponse};
use crate::{fileops, shortcuts, system};

type St<'a> = State<'a, Arc<AppState>>;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[tauri::command]
pub async fn search(state: St<'_>, req: SearchRequest) -> Result<SearchResponse, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.run_search(req)).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn rows(state: St<'_>, tab: String, offset: usize, limit: usize) -> Result<Vec<Row>, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.rows(&tab, offset, limit.min(10_000)))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn close_tab(state: St<'_>, tab: String) {
    state.close_tab(&tab);
}

#[tauri::command]
pub fn index_status(state: St<'_>) -> IndexStatus {
    state.engine.status()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SideVolume {
    key: String,
    label: String,
    network: bool,
    removable: bool,
    total: u64,
    used: u64,
    pct: u8,
}

/// Emplacements de la barre latérale, avec leur taux de remplissage.
#[tauri::command]
pub async fn volumes(state: St<'_>) -> Result<Vec<SideVolume>, String> {
    let vols = state.settings.read().volumes.clone();
    tauri::async_runtime::spawn_blocking(move || {
        vols.into_iter()
            .filter(|v| v.enabled)
            .map(|v| {
                let root =
                    if v.key.len() == 2 && v.key.ends_with(':') { format!("{}\\", v.key) } else { v.key.clone() };
                let (total, free) = space(&root).unwrap_or((0, 0));
                let used = total.saturating_sub(free);
                SideVolume {
                    pct: if total > 0 { ((used as f64 / total as f64) * 100.0).round() as u8 } else { 0 },
                    key: v.key,
                    label: v.label,
                    network: v.kind == DriveKind::Network || root.starts_with("\\\\"),
                    removable: v.kind == DriveKind::Removable,
                    total,
                    used,
                }
            })
            .collect()
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_get(state: St<'_>) -> Settings {
    state.settings.read().clone()
}

/// Enregistre les paramètres et applique ce qui a changé.
#[tauri::command]
pub fn settings_set(app: AppHandle, state: St<'_>, mut settings: Settings) -> Result<(), String> {
    let old = state.settings.read().clone();
    // Les onglets et l'historique sont gérés par leurs propres commandes.
    settings.tabs = old.tabs.clone();
    settings.recent_queries = old.recent_queries.clone();
    settings.recent_files = old.recent_files.clone();
    *state.settings.write() = settings.clone();
    state.save_settings();

    if old.volumes != settings.volumes || old.exclusions != settings.exclusions {
        state.engine.configure_async(&settings);
    }
    if old.shortcuts != settings.shortcuts {
        state.register_shortcuts();
    }
    if old.options.start_with_windows != settings.options.start_with_windows {
        system::set_autostart(settings.options.start_with_windows)?;
    }
    if old.options.index_content != settings.options.index_content {
        state.inner().set_content_enabled(settings.options.index_content);
    }
    if old.options.include_hidden != settings.options.include_hidden {
        let _ = app.emit("index-changed", ());
    }
    if old.appearance != settings.appearance {
        let _ = app.emit("appearance", &settings.appearance);
    }
    Ok(())
}

/// Raccourcis globaux qui n'ont pas pu être enregistrés.
#[tauri::command]
pub fn shortcut_errors(state: St<'_>) -> Vec<shortcuts::ShortcutError> {
    state.shortcut_errors.lock().clone()
}

#[tauri::command]
pub fn tabs_save(state: St<'_>, tabs: serde_json::Value) {
    state.settings.write().tabs = tabs;
    state.save_settings();
}

#[tauri::command]
pub fn recent_query_add(state: St<'_>, query: String) {
    state.settings.write().push_recent_query(&query, now());
    state.save_settings();
}

#[tauri::command]
pub fn recent_queries_clear(state: St<'_>) {
    state.settings.write().recent_queries.clear();
    state.save_settings();
}

/// Fichiers ouverts récemment (lanceur, portée « Récents »).
#[tauri::command]
pub fn recent_files(state: St<'_>) -> Vec<Row> {
    let list = state.settings.read().recent_files.clone();
    let idx = state.engine.index.read();
    list.iter().filter_map(|r| idx.resolve_path(&r.path).and_then(|e| row(&idx, e, None))).collect()
}

fn remember_opened(state: &AppState, path: &str) {
    state.settings.write().push_recent_file(path, now());
    state.save_settings();
}

#[tauri::command]
pub fn open_path(state: St<'_>, path: String) -> Result<(), String> {
    tauri_plugin_opener::open_path(&path, None::<&str>).map_err(|e| e.to_string())?;
    remember_opened(&state, &path);
    Ok(())
}

#[tauri::command]
pub fn reveal_path(state: St<'_>, path: String) -> Result<(), String> {
    tauri_plugin_opener::reveal_item_in_dir(&path).map_err(|e| e.to_string())?;
    remember_opened(&state, &path);
    Ok(())
}

#[tauri::command]
pub fn open_with(path: String) -> Result<(), String> {
    system::open_with(&path)
}

/// Retire des chemins de l'index (après corbeille, déplacement…).
fn forget(state: &AppState, paths: &[String]) {
    let mut idx = state.engine.index.write();
    for p in paths {
        if let Some(r) = idx.resolve_path(p) {
            if let Some(v) = idx.volume_mut(r.vol()) {
                v.remove(r.idx());
            }
        }
    }
    idx.bump();
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BatchReport {
    done: Vec<String>,
    failed: Vec<(String, String)>,
    /// Avertissements (copie réussie mais original conservé…).
    warnings: Vec<(String, String)>,
}

/// Refuse les éléments protégés (Windows, programmes, racines), sauf si l'utilisateur l'a autorisé.
fn check_protected(state: &AppState, path: &str) -> Result<(), String> {
    if state.settings.read().options.allow_system_changes {
        return Ok(());
    }
    match fileops::protection(path) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteCheck {
    /// Sur un lecteur sans corbeille (réseau, clé USB) : la suppression serait définitive.
    permanent: Vec<String>,
    /// Refusés : éléments protégés, avec la raison.
    protected: Vec<(String, String)>,
}

/// À appeler avant une suppression, pour afficher la bonne confirmation.
#[tauri::command]
pub fn delete_check(state: St<'_>, paths: Vec<String>) -> DeleteCheck {
    let mut out = DeleteCheck { permanent: Vec::new(), protected: Vec::new() };
    for p in paths {
        if let Err(why) = check_protected(&state, &p) {
            out.protected.push((p, why));
        } else if !fileops::has_recycle_bin(&p) {
            out.permanent.push(p);
        }
    }
    out
}

/// Met à la corbeille. Les éléments d'un lecteur sans corbeille ne sont jamais supprimés ici :
/// ils sont renvoyés en échec, l'interface demande alors une suppression définitive explicite.
#[tauri::command]
pub async fn trash_paths(app: AppHandle, state: St<'_>, paths: Vec<String>) -> Result<BatchReport, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut rep = BatchReport::default();
        for p in paths {
            if let Err(why) = check_protected(&st, &p) {
                rep.failed.push((p, why));
                continue;
            }
            if !fileops::has_recycle_bin(&p) {
                rep.failed.push((p, "Pas de corbeille sur ce lecteur".into()));
                continue;
            }
            match trash::delete(&p) {
                Ok(()) => rep.done.push(p),
                Err(e) => rep.failed.push((p, e.to_string())),
            }
        }
        forget(&st, &rep.done);
        let _ = app.emit("index-changed", ());
        rep
    })
    .await
    .map_err(|e| e.to_string())
}

/// Suppression définitive (Maj+Suppr, ou lecteur sans corbeille), après confirmation.
#[tauri::command]
pub async fn delete_paths(app: AppHandle, state: St<'_>, paths: Vec<String>) -> Result<BatchReport, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut rep = BatchReport::default();
        for p in paths {
            if let Err(why) = check_protected(&st, &p) {
                rep.failed.push((p, why));
                continue;
            }
            match fileops::delete_permanently(Path::new(&p)) {
                Ok(()) => rep.done.push(p),
                Err(e) => rep.failed.push((p, e)),
            }
        }
        forget(&st, &rep.done);
        let _ = app.emit("index-changed", ());
        rep
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn move_paths(
    app: AppHandle,
    state: St<'_>,
    paths: Vec<String>,
    dest: String,
) -> Result<BatchReport, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut rep = BatchReport::default();
        let mut created = Vec::new();
        for p in paths {
            if let Err(why) = check_protected(&st, &p) {
                rep.failed.push((p, why));
                continue;
            }
            match fileops::move_into(Path::new(&p), Path::new(&dest)) {
                Ok(m) => {
                    created.push(m.dest);
                    if let Some(w) = m.warning {
                        rep.warnings.push((p, w));
                    } else {
                        rep.done.push(p);
                    }
                }
                Err(e) => rep.failed.push((p, e)),
            }
        }
        forget(&st, &rep.done);
        st.engine.notify_created(&created);
        let _ = app.emit("index-changed", ());
        rep
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rename_path(app: AppHandle, state: St<'_>, path: String, name: String) -> Result<String, String> {
    check_protected(&state, &path)?;
    let dest = fileops::rename(Path::new(&path), &name)?;
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    {
        let mut idx = state.engine.index.write();
        if let Some(r) = idx.resolve_path(&path) {
            if let Some(v) = idx.volume_mut(r.vol()) {
                let parent = v.parent(r.idx());
                v.rename(r.idx(), parent, &name);
            }
        }
        idx.bump();
    }
    let _ = app.emit("index-changed", ());
    Ok(dest.to_string_lossy().into_owned())
}

/// Copie l'image dans le presse-papiers.
#[tauri::command]
pub async fn copy_image(path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let img = image::ImageReader::open(&path)
            .map_err(|e| e.to_string())?
            .with_guessed_format()
            .map_err(|e| e.to_string())?
            .decode()
            .map_err(|e| e.to_string())?
            .to_rgba8();
        let (w, h) = img.dimensions();
        let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
        cb.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: img.into_raw().into() })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
pub struct ImageInfo {
    width: usize,
    height: usize,
}

#[tauri::command]
pub fn image_info(path: String) -> Option<ImageInfo> {
    imagesize::size(&path).ok().map(|s| ImageInfo { width: s.width, height: s.height })
}

#[tauri::command]
pub fn rebuild_index(state: St<'_>) {
    let settings = state.settings.read().clone();
    state.engine.rebuild(&settings);
    state.thumbs.clear();
}

/// Exporte les résultats d'un onglet en CSV (séparateur « ; » pour Excel en français).
#[tauri::command]
pub async fn export_csv(state: St<'_>, tab: String, dest: String) -> Result<usize, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut w = std::io::BufWriter::new(std::fs::File::create(&dest).map_err(|e| e.to_string())?);
        let esc = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        w.write_all("\u{feff}Nom;Dossier;Taille (octets);Modifié\r\n".as_bytes()).map_err(|e| e.to_string())?;
        // Par lots : jamais plus de 10 000 lignes en mémoire, verrou de l'index tenu brièvement.
        let mut written = 0usize;
        loop {
            let rows = st.rows(&tab, written, 10_000);
            if rows.is_empty() {
                break;
            }
            written += rows.len();
            for r in &rows {
                let date = chrono::DateTime::from_timestamp(r.mtime, 0)
                    .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_default();
                write!(
                    w,
                    "{};{};{};{}\r\n",
                    esc(&r.name),
                    esc(&r.dir),
                    if r.is_dir { String::new() } else { r.size.to_string() },
                    date
                )
                .map_err(|e| e.to_string())?;
            }
        }
        w.flush().map_err(|e| e.to_string())?;
        Ok(written)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn dupes_start(state: St<'_>, mode: DupMode) {
    state.inner().dupes_start(mode);
}

#[tauri::command]
pub fn dupes_cancel(state: St<'_>) {
    state.dupes_cancel();
}

#[tauri::command]
pub fn dupes_state(state: St<'_>) -> DupesSnapshot {
    state.dupes_snapshot(true)
}

#[tauri::command]
pub fn content_status(state: St<'_>) -> ContentStatus {
    state.content_snapshot()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    version: String,
    platform: &'static str,
    repository: &'static str,
}

#[tauri::command]
pub fn app_info(app: AppHandle) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        platform: std::env::consts::OS,
        repository: "https://github.com/MrDDream/FindWren",
    }
}

// ---------- Fenêtres ----------

#[tauri::command]
pub fn launcher_hide(app: AppHandle) {
    if let Some(w) = app.get_webview_window("launcher") {
        let _ = w.hide();
    }
}

/// Ouvre la fenêtre principale, éventuellement sur une nouvelle recherche.
#[tauri::command]
pub fn show_main(app: AppHandle, query: Option<String>) {
    crate::show_main(&app);
    if let Some(q) = query {
        let _ = app.emit_to("main", "open-query", q);
    }
}

#[tauri::command]
pub fn quit_app(app: AppHandle, state: St<'_>) {
    state.quitting.store(true, std::sync::atomic::Ordering::SeqCst);
    app.exit(0);
}
