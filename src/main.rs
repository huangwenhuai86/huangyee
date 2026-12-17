// Keep a console for debug logs. Release builds run without a console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod calc;
mod channel;
mod commands;
mod config;
mod config_write;
mod dark_mode;
#[path = "dock/status_options.rs"]
mod status_options;
mod deferred;
mod dock;
mod drag;
mod ease;
mod editor;
mod files;
mod history;
mod hotkey;
mod i18n;
mod indexer;
mod install;
mod launch;
mod memlog;
mod messages;
mod migration;
mod minimize;
mod morph;
mod native_settings;
mod panic_log;
mod render;
mod screens;
mod search;
mod settings_config;
mod settings_system;
mod surface;
mod system;
mod taskbar;
mod theme;
mod tray;
mod tray_host;
mod update;
mod update_notice;
mod util;
mod win_key;

#[global_allocator]
static ALLOC: memlog::Counting = memlog::Counting;

fn main() {
    panic_log::install();
    // Memory instrumentation stays compiled in but off by default; set
    // WISP_MEMLOG to write the periodic allocation log to memlog.txt.
    if std::env::var_os("WISP_MEMLOG").is_some() {
        memlog::start();
    }
    let args: Vec<String> = std::env::args().collect();
    match migration::dispatch(&args) {
        Ok(true) => return,
        Err(error) => {
            util::error_box(&error);
            return;
        }
        Ok(false) => {}
    }
    if let Err(e) = app::run() {
        util::error_box(&crate::i18n::fmt_ordered(
            crate::i18n::tr("Huangyee could not start:\n{}"),
            &[&e.message()],
        ));
    }
}