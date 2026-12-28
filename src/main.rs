#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("TinyMacro only runs on Windows.");

mod config;
mod engine;
mod format;
mod input_win;
mod keys;
mod model;
mod player;
mod rec;
mod store;
mod timeline;

mod app;
mod assets;
mod input;
mod theme;
mod ui;

use gpui::{App, AppContext, TaskExt, Bounds, TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, px, size};

fn main() {
    player::begin_timer_period();
    gpui_platform::application().with_assets(assets::Assets).run(|cx: &mut App| {
        input::bind_keys(cx);
        cx.set_cursor_hide_mode(gpui::CursorHideMode::Never);
        let bounds = Bounds::centered(None, size(px(theme::WIDTH), px(156.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("TinyMacro".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            is_resizable: false,
            ..Default::default()
        };
        cx.open_window(options, |window, cx| cx.new(|cx| ui::TinyMacro::new(window, cx)))
            .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
