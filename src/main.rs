//! Editroom, rebuilt on cpui: fast, powerful video editing, rendered on the CPU.

mod app;
mod shot;
mod theme;
mod ui;

use cpui::Options;

/// The window's design size; `design/redesign-mock.png` is 1560 × 1020 at 2×.
const WINDOW_W: f32 = 1480.0;
const WINDOW_H: f32 = 900.0;

fn main() -> Result<(), cpui::Error> {
    let args: Vec<String> = std::env::args().collect();

    // `--shot <png>`: draw one frame into memory instead of opening a window, for comparing the
    // interface with the design.
    if let Some(at) = args.iter().position(|a| a == "--shot") {
        let path = args
            .get(at + 1)
            .cloned()
            .unwrap_or_else(|| "shot.png".to_owned());
        let mut app = app::EditroomApp::default();
        app.viewport = Some((WINDOW_W, WINDOW_H));
        let theme = theme::cpui_theme(theme::AppTheme::Dark.palette(true));
        let snapshot = shot::render(&mut app, WINDOW_W, WINDOW_H, 2.0, theme);
        shot::write_png(&snapshot, &path).expect("a PNG");
        println!("wrote {path} ({}×{})", snapshot.width, snapshot.height);
        return Ok(());
    }

    let app = app::EditroomApp::default();
    let options = Options::new("Editroom")
        .size(WINDOW_W, WINDOW_H)
        .min_size(960.0, 600.0)
        // The bar is drawn by `ui::title_bar`, as Editroom draws it on macOS.
        .decorations(false)
        .theme(theme::cpui_theme(theme::AppTheme::Dark.palette(true)))
        .themes(
            theme::cpui_theme(theme::Palette::LIGHT),
            theme::cpui_theme(theme::Palette::DARK),
        );
    cpui::run(options, app)
}
