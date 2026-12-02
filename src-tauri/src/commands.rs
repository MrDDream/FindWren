//! Commandes appelées par l'interface.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use findwren_core::config::Settings;
use findwren_core::dupes::DupMode;
use findwren_core::volumes::{space, DriveKind};
use findwren_core::{IndexStatus, Row};
use findwren_host::{
    ContentStatus, DupesSnapshot, Request, Response, SearchRequest, SearchResponse, Secret, ShareCred,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::backend::ServiceState;
use crate::state::AppState;
use crate::{fileops, shortcuts, system};

type St<'a> = State<'a, Arc<AppState>>;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[tauri::command]
pub async fn search(state: St<'_>, req: SearchRequest) -> Result<SearchResponse, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.search(req)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn rows(state: St<'_>, tab: String, offset: usize, limit: usize) -> Result<Vec<Row>, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.rows(&tab, offset, limit.min(10_000)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn close_tab(state: St<'_>, tab: String) {
    state.notify(Request::CloseTab { tab });
}

#[tauri::command]
pub async fn index_status(state: St<'_>) -> Result<IndexStatus, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.status()).await.map_err(|e| e.to_string())?
}

/// Liaison avec le moteur (service Windows ou moteur intégré).
#[tauri::command]
pub fn service_state(state: St<'_>) -> ServiceState {
    state.backend.state()
}

/// Démarre le service (demande d'élévation à Windows).
#[tauri::command]
pub fn service_start() -> Result<(), String> {
    system::start_service()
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

    if old.engine_part() != settings.engine_part() {
        state.backend.call(Request::SetSettings(settings.engine_part()))?;
    }
    if old.shortcuts != settings.shortcuts {
        state.register_shortcuts();
    }
    if old.options.start_with_windows != settings.options.start_with_windows {
        system::set_autostart(settings.options.start_with_windows)?;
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
pub async fn recent_files(state: St<'_>) -> Result<Vec<Row>, String> {
    let st = state.inner().clone();
    let list: Vec<String> = st.settings.read().recent_files.iter().map(|r| r.path.clone()).collect();
    tauri::async_runtime::spawn_blocking(move || st.resolve(list)).await.map_err(|e| e.to_string())?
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
    if !paths.is_empty() {
        state.notify(Request::Forget { paths: paths.to_vec() });
    }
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
        if !created.is_empty() {
            st.notify(Request::Created { paths: created.iter().map(|p| p.to_string_lossy().into_owned()).collect() });
        }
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
    let new_path = dest.to_string_lossy().into_owned();
    state.notify(Request::Renamed { path, new_path: new_path.clone() });
    let _ = app.emit("index-changed", ());
    Ok(new_path)
}

// ---------- Shell Windows ----------

/// Poignée de la fenêtre principale (0 hors Windows).
fn main_hwnd(app: &AppHandle) -> isize {
    #[cfg(windows)]
    {
        app.get_webview_window("main").and_then(|w| w.hwnd().ok()).map_or(0, |h| h.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        0
    }
}

/// Exécute `f` sur le thread de la fenêtre (boucle de messages du Shell) et attend son résultat.
/// Les commandes qui l'utilisent sont asynchrones : elles ne tournent pas elles-mêmes sur ce thread.
async fn on_main<T: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce(isize) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let hwnd = main_hwnd(app);
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(f(hwnd));
    })
    .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??
}

/// Copie (ou coupe) des fichiers dans le presse-papiers, comme dans l'Explorateur.
#[tauri::command]
pub async fn copy_files(app: AppHandle, paths: Vec<String>, cut: bool) -> Result<(), String> {
    on_main(&app, move |_| crate::shell::copy_files(&paths, cut)).await
}

/// Boîte « Propriétés » de Windows.
#[tauri::command]
pub async fn show_properties(app: AppHandle, path: String) -> Result<(), String> {
    on_main(&app, move |hwnd| crate::shell::properties(hwnd, &path)).await
}

/// Menu contextuel de l'Explorateur, au curseur.
#[tauri::command]
pub async fn shell_menu(app: AppHandle, paths: Vec<String>) -> Result<(), String> {
    on_main(&app, move |hwnd| crate::shell::context_menu(hwnd, &paths)).await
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
pub fn rebuild_index(state: St<'_>) -> Result<(), String> {
    state.backend.call(Request::Rebuild)?;
    state.thumbs.clear();
    Ok(())
}

/// Format d'export, d'après l'extension du fichier choisi.
#[derive(Clone, Copy, PartialEq)]
enum ExportFormat {
    /// CSV pour Excel en français (séparateur « ; », BOM UTF-8).
    Csv,
    /// Un chemin par ligne.
    Txt,
    /// Liste de fichiers d'Everything (`.efu`).
    Efu,
}

fn write_rows(w: &mut impl Write, fmt: ExportFormat, rows: &[Row]) -> std::io::Result<()> {
    let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    // FILETIME : centaines de nanosecondes depuis 1601.
    let ft = |t: i64| (t + 11_644_473_600).max(0) as u64 * 10_000_000;
    for r in rows {
        match fmt {
            ExportFormat::Csv => {
                let date = chrono::DateTime::from_timestamp(r.mtime, 0)
                    .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_default();
                write!(
                    w,
                    "{};{};{};{}\r\n",
                    q(&r.name),
                    q(&r.dir),
                    if r.is_dir { String::new() } else { r.size.to_string() },
                    date
                )?;
            }
            ExportFormat::Txt => write!(w, "{}\r\n", r.path)?,
            ExportFormat::Efu => {
                let attrs =
                    (if r.is_dir { 16 } else { 0 }) | (if r.hidden { 2 } else { 0 }) | (if r.system { 4 } else { 0 });
                write!(
                    w,
                    "{},{},{},{},{}\r\n",
                    q(&r.path),
                    if r.is_dir { String::new() } else { r.size.to_string() },
                    ft(r.mtime),
                    ft(r.ctime),
                    attrs
                )?;
            }
        }
    }
    Ok(())
}

/// Exporte les résultats d'un onglet, ou les éléments donnés, par lots de 10 000 lignes
/// (jamais tout en mémoire). Le format suit l'extension : `.csv`, `.txt` ou `.efu`.
#[tauri::command]
pub async fn export_results(
    state: St<'_>,
    tab: String,
    paths: Option<Vec<String>>,
    dest: String,
) -> Result<usize, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let ext = Path::new(&dest).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let fmt = match ext.as_str() {
            "txt" => ExportFormat::Txt,
            "efu" => ExportFormat::Efu,
            _ => ExportFormat::Csv,
        };
        let e = |e: std::io::Error| e.to_string();
        let mut w = std::io::BufWriter::new(std::fs::File::create(&dest).map_err(e)?);
        match fmt {
            ExportFormat::Csv => {
                w.write_all("\u{feff}Nom;Dossier;Taille (octets);Modifié\r\n".as_bytes()).map_err(e)?
            }
            ExportFormat::Efu => w.write_all(b"Filename,Size,Date Modified,Date Created,Attributes\r\n").map_err(e)?,
            ExportFormat::Txt => {}
        }
        let mut written = 0usize;
        match paths {
            Some(list) => {
                for chunk in list.chunks(10_000) {
                    let rows = st.resolve(chunk.to_vec())?;
                    write_rows(&mut w, fmt, &rows).map_err(e)?;
                    written += rows.len();
                }
            }
            None => loop {
                let rows = st.rows(&tab, written, 10_000)?;
                if rows.is_empty() {
                    break;
                }
                write_rows(&mut w, fmt, &rows).map_err(e)?;
                written += rows.len();
            },
        }
        w.flush().map_err(e)?;
        Ok(written)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Exporte les résultats d'un onglet en CSV (export de l'index depuis les paramètres).
#[tauri::command]
pub async fn export_csv(state: St<'_>, tab: String, dest: String) -> Result<usize, String> {
    export_results(state, tab, None, dest).await
}

#[tauri::command]
pub fn dupes_start(state: St<'_>, mode: DupMode) -> Result<(), String> {
    state.backend.call(Request::DupesStart { mode }).map(|_| ())
}

#[tauri::command]
pub fn dupes_cancel(state: St<'_>) -> Result<(), String> {
    state.backend.call(Request::DupesCancel).map(|_| ())
}

#[tauri::command]
pub async fn dupes_state(state: St<'_>) -> Result<DupesSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.dupes(true)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn content_status(state: St<'_>) -> Result<ContentStatus, String> {
    state.content()
}

// ---------- Partages réseau ----------

/// Chemin réseau d'un emplacement choisi : UNC tel quel, lecteur mappé converti (`Z:\x` →
/// `\\serveur\partage\x`), `None` pour un emplacement local. Calculé ici, dans la session de
/// l'utilisateur, car le service ne voit pas ses lecteurs mappés.
#[tauri::command]
pub fn network_location(path: String) -> Option<String> {
    findwren_core::netshare::network_path(&path)
}

/// Vérifie l'accès à un partage avec ces identifiants ; le moteur les enregistre s'il réussit.
#[tauri::command]
pub async fn share_connect(state: St<'_>, path: String, user: String, password: String) -> Result<(), String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        st.backend.call(Request::ShareConnect { path, user, password: Secret(password) }).map(|_| ())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn share_forget(state: St<'_>, share: String) -> Result<(), String> {
    state.backend.call(Request::ShareForget { share }).map(|_| ())
}

#[tauri::command]
pub fn shares_list(state: St<'_>) -> Result<Vec<ShareCred>, String> {
    match state.backend.call(Request::Shares)? {
        Response::Shares(v) => Ok(v),
        r => Err(format!("réponse inattendue du moteur : {r:?}")),
    }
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
