//! Application FindWren : fenêtres, zone de notification, raccourci global et commandes.

mod backend;
mod commands;
mod fileops;
mod logging;
mod shell;
mod shortcuts;
mod state;
mod system;
mod thumbs;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_global_shortcut::ShortcutState;

use crate::state::AppState;

/// Affiche et met au premier plan la fenêtre principale.
pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Ouvre ou ferme le lanceur rapide, centré sur l'écran où se trouve le pointeur.
pub fn toggle_launcher(app: &AppHandle) {
    let Some(w) = app.get_webview_window("launcher") else { return };
    if w.is_visible().unwrap_or(false) {
        let _ = w.hide();
        return;
    }
    let monitor = app.cursor_position().ok().and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten());
    match (monitor, w.outer_size()) {
        (Some(m), Ok(size)) => {
            let (mp, ms) = (m.position(), m.size());
            let x = mp.x + (ms.width as i32 - size.width as i32) / 2;
            // Un peu au-dessus du centre, comme les lanceurs habituels.
            let y = mp.y + (ms.height as i32 - size.height as i32) / 3;
            let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
        }
        _ => {
            let _ = w.center();
        }
    }
    let _ = w.show();
    let _ = w.set_focus();
    let _ = app.emit_to("launcher", "launcher-open", ());
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Ouvrir FindWren", true, None::<&str>)?;
    let quick = MenuItem::with_id(app, "quick", "Recherche rapide", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Quitter FindWren", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quick, &sep, &quit])?;
    let mut tray = TrayIconBuilder::with_id("findwren")
        .tooltip("FindWren")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id.as_ref() {
            "open" => show_main(app),
            "quick" => toggle_launcher(app),
            "quit" => {
                if let Some(st) = app.try_state::<Arc<AppState>>() {
                    st.quitting.store(true, Ordering::SeqCst);
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

pub fn run() {
    logging::init();
    let start_hidden = std::env::args().any(|a| a == "--hidden");

    let app = tauri::Builder::default()
        // Une seule instance : relancer FindWren ramène la fenêtre existante.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| show_main(app)))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    let action = app
                        .try_state::<Arc<AppState>>()
                        .and_then(|st| shortcuts::action_of(&st.settings.read(), shortcut));
                    match action.as_deref() {
                        Some("launcher") | None => toggle_launcher(app),
                        Some(_) => show_main(app),
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_drag::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .register_asynchronous_uri_scheme_protocol("thumb", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let Some(st) = app.try_state::<Arc<AppState>>().map(|s| s.inner().clone()) else {
                responder.respond(tauri::http::Response::builder().status(503).body(Vec::new()).unwrap());
                return;
            };
            let uri = request.uri().clone();
            let st2 = st.clone();
            st.thumbs.spawn(move |dropped| {
                let found =
                    if dropped { None } else { thumbs::parse_uri(&uri).and_then(|(p, s)| st2.thumbs.get(&p, s)) };
                let resp = match found {
                    Some(t) => tauri::http::Response::builder()
                        .status(200)
                        .header("Content-Type", t.mime)
                        // L'URL contient la date de modification : le cache peut être long.
                        .header("Cache-Control", "max-age=604800")
                        .body(t.bytes),
                    None => tauri::http::Response::builder().status(if dropped { 503 } else { 404 }).body(Vec::new()),
                };
                responder.respond(resp.unwrap());
            });
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            log::info!("démarrage : liaison avec le moteur");
            let state = AppState::start(handle.clone());
            app.manage(state.clone());
            state.register_shortcuts();
            if let Err(e) = build_tray(&handle) {
                log::warn!("zone de notification indisponible : {e}");
            }
            // Le démarrage automatique suit le paramètre (clé Run de l'utilisateur sous Windows).
            if let Err(e) = system::set_autostart(state.settings.read().options.start_with_windows) {
                log::warn!("démarrage automatique : {e}");
            }
            if !start_hidden {
                show_main(&handle);
            }
            log::info!("démarrage terminé{}", if start_hidden { " (fenêtre cachée)" } else { "" });
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                let app = window.app_handle();
                let Some(st) = app.try_state::<Arc<AppState>>() else { return };
                if st.quitting.load(Ordering::SeqCst) {
                    return;
                }
                api.prevent_close();
                if st.settings.read().options.close_to_tray {
                    let _ = window.hide();
                } else {
                    // Sans zone de notification, fermer la fenêtre quitte l'application
                    // (sinon le lanceur caché garderait un processus orphelin).
                    st.quitting.store(true, Ordering::SeqCst);
                    app.exit(0);
                }
            }
            WindowEvent::Focused(false) if window.label() == "launcher" => {
                let _ = window.hide();
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::search,
            commands::rows,
            commands::close_tab,
            commands::index_status,
            commands::volumes,
            commands::settings_get,
            commands::settings_set,
            commands::tabs_save,
            commands::recent_query_add,
            commands::recent_queries_clear,
            commands::recent_files,
            commands::open_path,
            commands::reveal_path,
            commands::open_with,
            commands::trash_paths,
            commands::delete_check,
            commands::delete_paths,
            commands::shortcut_errors,
            commands::service_state,
            commands::copy_files,
            commands::show_properties,
            commands::shell_menu,
            commands::service_start,
            commands::move_paths,
            commands::rename_path,
            commands::copy_image,
            commands::image_info,
            commands::rebuild_index,
            commands::export_csv,
            commands::export_results,
            commands::dupes_start,
            commands::dupes_cancel,
            commands::dupes_state,
            commands::content_status,
            commands::network_location,
            commands::share_connect,
            commands::share_forget,
            commands::shares_list,
            commands::app_info,
            commands::launcher_hide,
            commands::show_main,
            commands::quit_app,
        ])
        .build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(e) => {
            logging::fatal(&format!("démarrage impossible : {e}"));
            std::process::exit(1);
        }
    };

    app.run(|app, event| {
        if let RunEvent::Exit = event {
            if let Some(st) = app.try_state::<Arc<AppState>>() {
                st.backend.shutdown();
            }
        }
    });
}
