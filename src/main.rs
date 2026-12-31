// No console window behind the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use gpui::Application;
use std::path::PathBuf;

fn main() {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let launch = kerf::ui::launch(&args);
    Application::new().with_assets(kerf::ui::Assets).run(move |cx| {
        kerf::ui::init(cx);
        kerf::ui::open_window(cx, launch);
    });
}
