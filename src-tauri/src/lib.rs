//! The Overhead desktop app: a thin layer over `overhead-core` with one
//! long-lived sampler, a menu bar item and the windows.

mod claude;
mod clear;
mod commands;
mod engine;
mod error;
pub mod hook;
mod names;
mod owners;
mod settings;
mod state;
mod timeline;
mod tray;
mod view;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use overhead_core::category::Category;
use overhead_core::ledger::Ledger;
use tauri::menu::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};
use tauri_specta::{Builder, collect_commands, collect_events};

use crate::claude::ClaudeSettings;
use crate::state::AppState;

/// The command and event registry. `export_bindings` writes TypeScript from it.
pub fn specta_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            commands::app_info,
            commands::view,
            commands::room,
            commands::run_now,
            commands::settle_paused,
            commands::clear_sheet,
            commands::clear,
            commands::settings,
            commands::change_setting,
            commands::timeline,
            commands::open_window,
            commands::quit,
        ])
        .events(collect_events![engine::Updated])
        .constant(
            "categoryLabel",
            Category::ALL
                .map(|c| (c, c.label()))
                .into_iter()
                .collect::<std::collections::BTreeMap<_, _>>(),
        )
        // Memory sizes and times fit in a JavaScript number.
        .dangerously_cast_bigints_to_number()
        .disable_serde_phases()
}

pub fn run() {
    let builder = specta_builder();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .invoke_handler(builder.invoke_handler())
        .menu(menu)
        .on_menu_event(|app, event| {
            let window = match event.id().as_ref() {
                "open" => commands::Win::Main,
                "settings" => commands::Win::Settings,
                "timeline" => commands::Win::Timeline,
                _ => return,
            };
            commands::open_window(app.clone(), window).ok();
        })
        .setup(move |app| {
            builder.mount_events(app);
            let dir = Ledger::default_dir().ok_or("no home folder to keep state in")?;
            // Made-up data for screenshots, in development builds only.
            let demo = cfg!(debug_assertions)
                && std::env::var_os("OVERHEAD_DEMO").is_some_and(|v| !v.is_empty());
            let state = Arc::new(AppState::new(
                Ledger::open(dir)?,
                ClaudeSettings::locate(),
                hook_program(std::env::current_exe()?),
                demo,
            ));
            app.manage(state.clone());
            // SIGINT, SIGTERM and SIGHUP quit the app the normal way, which
            // resumes what it paused.
            let handle = app.handle().clone();
            if let Err(e) = ctrlc::set_handler(move || handle.exit(0)) {
                eprintln!("overhead: can't catch quit signals: {e}");
            }
            tray::create(app.handle())?;
            if !demo {
                engine::spawn(app.handle().clone(), state);
            }
            // The window starts hidden. Show it without forcing focus, so a
            // launch with `open -g` stays in the background.
            if let Some(window) = app.get_webview_window("main") {
                window.show()?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the main window keeps the menu bar item running.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                api.prevent_close();
                window.hide().ok();
            }
        })
        .build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(e) => {
            eprintln!("overhead: {e}");
            std::process::exit(1);
        }
    };
    app.run(|app, event| {
        // A pause never outlives the app that made it. The sampler stops
        // first, so no pause lands after the resume.
        if let RunEvent::Exit = event
            && let Some(state) = app.try_state::<Arc<AppState>>()
        {
            state.stop_sampler();
            engine::resume_everything(&state);
        }
        #[cfg(target_os = "macos")]
        if let RunEvent::Reopen { .. } = event {
            commands::open_window(app.clone(), commands::Win::Main).ok();
        }
    });
}

/// The program the installed hook runs: the small `overhead-cli` bundled
/// beside the app, which starts in milliseconds, or the app binary itself
/// in a development build, which links the whole UI and starts slower.
fn hook_program(app: std::path::PathBuf) -> std::path::PathBuf {
    let cli = app.with_file_name("overhead-cli");
    if cli.exists() { cli } else { app }
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let about = AboutMetadata {
        name: Some("Overhead".into()),
        ..AboutMetadata::default()
    };
    Menu::with_items(
        app,
        &[
            &Submenu::with_items(
                app,
                "Overhead",
                true,
                &[
                    &PredefinedMenuItem::about(app, None, Some(about))?,
                    &PredefinedMenuItem::separator(app)?,
                    &MenuItem::with_id(app, "settings", "Settings…", true, Some("CmdOrCtrl+,"))?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::hide(app, None)?,
                    &PredefinedMenuItem::quit(app, Some("Quit Overhead"))?,
                ],
            )?,
            &Submenu::with_items(
                app,
                "Edit",
                true,
                &[
                    &PredefinedMenuItem::copy(app, None)?,
                    &PredefinedMenuItem::select_all(app, None)?,
                ],
            )?,
            &Submenu::with_items(
                app,
                "Window",
                true,
                &[
                    &MenuItem::with_id(app, "open", "Open Overhead", true, Some("CmdOrCtrl+O"))?,
                    &MenuItem::with_id(app, "timeline", "Timeline…", true, None::<&str>)?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::minimize(app, None)?,
                    &PredefinedMenuItem::close_window(app, None)?,
                ],
            )?,
        ],
    )
}
