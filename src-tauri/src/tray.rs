//! The menu bar item and its popover: a small borderless window anchored
//! under the item, hidden again when it loses focus.

use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, PhysicalPosition, Rect, WebviewUrl, WebviewWindowBuilder};

use crate::view::View;

pub const ID: &str = "overhead";
const POPOVER: &str = "tray";
const WIDTH: f64 = 360.0;
/// The app counts memory as macOS does: 1 GB is 2^30 bytes.
const GIB: f64 = 1_073_741_824.0;

pub fn create(app: &AppHandle) -> tauri::Result<TrayIcon> {
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;
    TrayIconBuilder::with_id(ID)
        .icon_templated(icon)
        .tooltip("Overhead")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                toggle(tray.app_handle(), rect).ok();
            }
        })
        .build(app)
}

/// "6.4 GB" or "Full", beside the icon.
pub fn set_title(app: &AppHandle, view: &View) {
    let title = if view.full {
        "Full".to_owned()
    } else {
        format!("{:.1} GB", view.memory.free as f64 / GIB)
    };
    if let Some(tray) = app.tray_by_id(ID) {
        tray.set_title(Some(title)).ok();
    }
}

fn toggle(app: &AppHandle, rect: Rect) -> tauri::Result<()> {
    let window = match app.get_webview_window(POPOVER) {
        Some(window) => window,
        None => popover(app)?,
    };
    if window.is_visible()? {
        return window.hide();
    }
    let scale = window.scale_factor()?;
    let at = rect.position.to_physical::<f64>(scale);
    let size = rect.size.to_physical::<f64>(scale);
    let width = WIDTH * scale;
    window.set_position(PhysicalPosition::new(
        at.x + size.width / 2.0 - width / 2.0,
        at.y + size.height + 4.0 * scale,
    ))?;
    window.show()?;
    window.set_focus()
}

fn popover(app: &AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let builder = WebviewWindowBuilder::new(app, POPOVER, WebviewUrl::App("tray".into()))
        .title("Overhead")
        .inner_size(WIDTH, 240.0)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .transparent(true)
        .shadow(true);
    #[cfg(target_os = "macos")]
    let builder = builder.effects(
        tauri::window::EffectsBuilder::new()
            .effect(tauri::window::Effect::Popover)
            .state(tauri::window::EffectState::Active)
            .radius(12.0)
            .build(),
    );
    let window = builder.build()?;
    let hide = window.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::Focused(false) = event {
            hide.hide().ok();
        }
    });
    Ok(window)
}
