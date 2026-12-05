//! The game's log, and its panics, in the browser console.

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn console_error(message: &str);

    #[wasm_bindgen(js_namespace = console, js_name = warn)]
    fn console_warn(message: &str);

    #[wasm_bindgen(js_namespace = console, js_name = info)]
    fn console_info(message: &str);
}

struct Console;

impl ::log::Log for Console {
    fn enabled(&self, metadata: &::log::Metadata<'_>) -> bool {
        // The game's own log down to info; other crates' (wgpu, naga) only
        // their warnings and errors, which are what explain a failing GPU.
        let level = if metadata.target().starts_with("oss_") {
            ::log::Level::Info
        } else {
            ::log::Level::Warn
        };
        metadata.level() <= level
    }

    fn log(&self, record: &::log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = format!("{}: {}", record.target(), record.args());
        match record.level() {
            ::log::Level::Error => console_error(&message),
            ::log::Level::Warn => console_warn(&message),
            _ => console_info(&message),
        }
    }

    fn flush(&self) {}
}

static CONSOLE: Console = Console;

/// The console as the log, and panics reported there. Safe to call twice.
pub(super) fn install() {
    if ::log::set_logger(&CONSOLE).is_ok() {
        ::log::set_max_level(::log::LevelFilter::Info);
    }
    std::panic::set_hook(Box::new(|info| console_error(&info.to_string())));
}
