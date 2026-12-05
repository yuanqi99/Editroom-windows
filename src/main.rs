//! Editroom, rebuilt on cpui: fast, powerful video editing, rendered on the CPU.

mod app;
mod engine;
mod magic;
mod mcp;
mod model;
mod shot;
mod theme;
mod ui;

use std::path::PathBuf;

use cpui::Options;

/// The window's design size; `design/redesign-mock.png` is 1560 × 1020 at 2×.
const WINDOW_W: f32 = 1480.0;
const WINDOW_H: f32 = 900.0;

fn main() -> Result<(), cpui::Error> {
    let args: Vec<String> = std::env::args().collect();
    let value_of = |flag: &str| {
        args.iter()
            .position(|argument| argument == flag)
            .and_then(|at| args.get(at + 1))
            .cloned()
    };
    // A switch with no value: present or not. alue_of would answer None when the flag is last,
    // which reads as "not given".
    let flag = |name: &str| args.iter().any(|argument| argument == name);

    // `--mcp [project.room]`: serve the MCP tools on stdin/stdout, no window involved.
    if args.iter().any(|argument| argument == "--mcp") {
        let project = value_of("--mcp")
            .filter(|value| !value.starts_with("--"))
            .map(PathBuf::from);
        if let Err(error) = mcp::serve(project) {
            eprintln!("mcp: {error}");
        }
        return Ok(());
    }

    // `--transcribe <media>`: write the transcript cache beside the file, for the caption track.
    if let Some(path) = value_of("--transcribe") {
        let media = std::path::Path::new(&path);
        let model = value_of("--model").unwrap_or_else(|| "base".to_owned());
        match engine::transcribe::transcribe(media, &model) {
            Ok(transcript) => {
                if let Err(error) = engine::transcribe::save_cached(media, &transcript) {
                    eprintln!("cannot cache the transcript: {error}");
                }
                println!(
                    "{} words, language {}",
                    transcript.words.len(),
                    transcript.language
                );
                let preview: Vec<String> = transcript
                    .words
                    .iter()
                    .take(8)
                    .map(|word| format!("{:.2}:{}", word.start, word.text))
                    .collect();
                println!("{}", preview.join(" "));
            }
            Err(error) => eprintln!("cannot transcribe: {error}"),
        }
        return Ok(());
    }

    // `--probe <file>`: what ffprobe makes of a media file, without opening the editor.
    if let Some(path) = value_of("--probe") {
        match engine::probe(std::path::Path::new(&path)) {
            Ok(info) => println!(
                "{} | {:.3}s | {}x{} @ {:.3} fps | audio {}",
                info.name, info.duration, info.width, info.height, info.fps, info.has_audio
            ),
            Err(error) => eprintln!("{error}"),
        }
        return Ok(());
    }

    // The project to edit: one from disk, or the design's sample edit.
    let mut editor = match value_of("--open") {
        Some(path) => {
            let mut editor = app::EditroomApp::new();
            if let Err(error) = editor.open(PathBuf::from(&path)) {
                eprintln!("cannot open {path}: {error}");
                return Ok(());
            }
            editor
        }
        None => app::EditroomApp::with_sample_project(),
    };

    // `--name <title>`: a title for the sample edit, which has no file to take one from.
    if let Some(name) = value_of("--name") {
        editor.project_label = Some(name);
    }

    // `--at <seconds>`: where the playhead starts, so a still can be compared at a known time.
    if let Some(at) = value_of("--at").and_then(|text| text.parse::<f64>().ok()) {
        editor.clock.seek(at);
    }

    // `--magic <request>`: read the request into edits and apply them, then say what happened.
    // `--print` reports the plan without touching the project; `--export` writes the result.
    // With `EDITROOM_LLM_URL` set the model plans it; otherwise the local reader does.
    if let Some(request) = value_of("--magic") {
        let local = magic::plan(&request, &editor.project);
        let plan = match magic::Config::from_env() {
            Some(config) => match magic::llm::complete(&config, &editor.project, &request) {
                Ok(reply) => match magic::llm::to_plan(&reply, &editor.project) {
                    Ok(plan) => {
                        println!("planned by {} ({} edit(s))", config.model, plan.edits.len());
                        plan
                    }
                    Err(error) => {
                        eprintln!("the model's reply was not a plan ({error}); using the local reader");
                        local
                    }
                },
                Err(error) => {
                    eprintln!("no model ({error}); using the local reader");
                    local
                }
            },
            None => local,
        };
        println!("plan: {} edit(s)", plan.edits.len());
        for edit in &plan.edits {
            println!("  · {}", edit.label());
        }
        for understood in &plan.understood {
            println!("  understood: {understood}");
        }
        for ignored in &plan.ignored {
            println!("  could not read: {ignored}");
        }
        if !flag("--print") {
            // The show applies one edit per beat, so an interrupted run leaves the edits that had
            // played — the same rule the panel follows when it animates them.
            let mut show = magic::Show::new(&plan);
            if flag("--animate") {
                let start = std::time::Instant::now();
                loop {
                    let now = std::time::Instant::now();
                    for index in show.tick(now) {
                        let step = magic::apply(
                            &mut editor.project,
                            &mut editor.history,
                            std::slice::from_ref(&plan.edits[index]),
                        );
                        for line in &step.done {
                            println!("  done: {line}");
                        }
                        for line in &step.skipped {
                            println!("  skipped: {line}");
                        }
                    }
                    if !show.is_running() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(16));
                    let _ = start;
                }
            } else {
                for index in show.finish() {
                    let step = magic::apply(
                        &mut editor.project,
                        &mut editor.history,
                        std::slice::from_ref(&plan.edits[index]),
                    );
                    for line in &step.done {
                        println!("  done: {line}");
                    }
                    for line in &step.skipped {
                        println!("  skipped: {line}");
                    }
                }
            }
            editor.dirty = true;
            if let Some(path) = value_of("--save-as") {
                let mut project = editor.project.clone();
                match model::file::save(std::path::Path::new(&path), &mut project) {
                    Ok(()) => println!("saved {path}"),
                    Err(error) => eprintln!("cannot save: {error}"),
                }
            }
            if let Some(path) = value_of("--export") {
                let settings = engine::Settings::for_project(&editor.project, &path);
                match engine::plan(&editor.project, &settings) {
                    Ok(export) => match engine::run_export(&export, |_| {}) {
                        Ok(()) => println!("wrote {}", export.output.display()),
                        Err(error) => eprintln!("export failed: {error}"),
                    },
                    Err(error) => eprintln!("cannot plan the export: {error}"),
                }
            }
        }
        return Ok(());
    }

    // `--fcpxml <file>`: write the edit as an FCPXML document, for finishing in Final Cut Pro.
    if let Some(path) = value_of("--fcpxml") {
        match engine::fcpxml::write(&editor.project, std::path::Path::new(&path)) {
            Ok(()) => println!("wrote {path}"),
            Err(error) => eprintln!("cannot write the FCPXML: {error}"),
        }
        return Ok(());
    }

    // `--export <file>`: write the edit with ffmpeg, no window involved.
    if let Some(path) = value_of("--export") {
        let mut settings = engine::Settings::for_project(&editor.project, &path);
        if let Some(target) = value_of("--loudness").and_then(|text| text.parse::<f64>().ok()) {
            settings.loudness = Some(target);
        }
        if let Some(shape) = value_of("--shape") {
            settings.shape = match shape.as_str() {
                "vertical" => engine::Shape::Vertical,
                "square" => engine::Shape::Square,
                "portrait" => engine::Shape::Portrait,
                _ => engine::Shape::Original,
            };
            let (w, h) = settings.shape.size(
                editor.project.width,
                editor.project.height,
                value_of("--height").and_then(|text| text.parse::<u32>().ok()),
            );
            settings.width = w;
            settings.height = h;
        }
        if let Some(quality) = value_of("--quality") {
            settings.quality = if quality == "web" {
                engine::Quality::Web
            } else {
                engine::Quality::High
            };
        }
        if flag("--hevc") {
            settings.codec = engine::Codec::Hevc;
        }
        if flag("--captions") {
            settings.captions = true;
        }
        match engine::plan(&editor.project, &settings) {
            Ok(plan) => {
                println!("{}", plan.command());
                let mut last = -1_i32;
                let outcome = engine::run_export(&plan, |fraction| {
                    let percent = (fraction * 100.0).round() as i32;
                    if percent / 10 != last / 10 {
                        last = percent;
                        eprintln!("export {percent}%");
                    }
                });
                match outcome {
                    Ok(()) => {
                        println!("wrote {}", plan.output.display());
                        if settings.loudness.is_some() {
                            match engine::measure_loudness(&plan.output) {
                                Ok(loudness) => println!(
                                    "loudness {:.1} LUFS, true peak {:.1} dBFS",
                                    loudness.lufs, loudness.true_peak
                                ),
                                Err(error) => eprintln!("cannot measure the result: {error}"),
                            }
                        }
                    }
                    Err(error) => eprintln!("export failed: {error}"),
                }
            }
            Err(error) => eprintln!("cannot plan the export: {error}"),
        }
        return Ok(());
    }

    // `--shot <png>`: draw one frame into memory instead of opening a window, for comparing the
    // interface with the design.
    if let Some(path) = value_of("--shot") {
        editor.viewport = Some((WINDOW_W, WINDOW_H));
        let theme = theme::cpui_theme(theme::AppTheme::Dark.palette(true));
        let snapshot = shot::render(&mut editor, WINDOW_W, WINDOW_H, 2.0, theme);
        shot::write_png(&snapshot, &path).expect("a PNG");
        println!("wrote {path} ({}×{})", snapshot.width, snapshot.height);
        return Ok(());
    }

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
    cpui::run(options, editor)
}
