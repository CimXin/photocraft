//! Progress for opening a file in the browser.
//!
//! Drag-and-drop and File › Open read bytes off the UI thread, then import on it. A large PSD
//! spends a long time in that import, and the window cannot repaint while it runs. The web shell
//! turns [`Feedback`] on: the drop or the chosen file is shown at once (reading), and the import
//! waits until "Opening" has been painted for one frame.
//!
//! Console lines (browser DevTools, `log` info) are only emitted for this path:
//!
//! ```text
//! file-open: stage=accepted source=drop file="name.psd"
//! file-open: stage=accepted source=open file="name.psd"
//! file-open: stage=read file="name.psd" bytes=12345 duration_ms=80
//! file-open: stage=import file="name.psd" duration_ms=900
//! file-open: stage=opened file="name.psd" read_ms=80 import_ms=900 total_ms=1000
//! file-open: stage=failed file="name.psd" read_ms=80 import_ms=12 total_ms=100 error="not a psd"
//! file-open: stage=failed file="name.psd" read_ms=4 total_ms=4 error="couldn't read dropped file"
//! ```
//!
//! `source` is `drop` or `open`. `duration_ms` / `read_ms` / `import_ms` are that stage.
//! `total_ms` is from accept to the terminal line. A read that never reaches import omits
//! `import_ms`. File names and errors are Rust debug strings, so a line stays one line.
//!
//! Stamps come from [`monotonic_now`]. The standard instant panics on
//! `wasm32-unknown-unknown` (`time not implemented on this platform`), which aborted a drop
//! or File › Open as soon as the page tried to record `stage=accepted`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::theme::Tokens;
use crate::{PhotocraftApp, i18n};

/// Monotonic instant for file-open stage timings.
///
/// Native builds use the standard library instant: `web_time` re-exports it and pulls in no
/// extra crates. On `wasm32-unknown-unknown`, `std::time::Instant::now` panics with
/// "time not implemented on this platform". There this is `performance.now()`.
pub use web_time::Instant;

/// Now, for a file-open stage stamp. The browser shell and [`pump`] share this so a drop,
/// a File › Open and the import all measure with the same clock.
pub fn monotonic_now() -> Instant {
    Instant::now()
}

/// Where a web open came from. `source=` in the accepted console line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenSource {
    /// A file dropped on the page.
    Drop,
    /// File › Open.
    Open,
}

impl OpenSource {
    /// `drop` or `open`.
    pub fn as_str(self) -> &'static str {
        match self {
            OpenSource::Drop => "drop",
            OpenSource::Open => "open",
        }
    }
}

/// One file whose bytes are in memory and waiting to import.
#[derive(Debug)]
pub struct DeliveredFile {
    pub name: String,
    pub bytes: Vec<u8>,
    pub source: OpenSource,
    /// When the drop or the file picker accepted the file, before the bytes were read.
    pub accepted: Instant,
    /// How long reading those bytes took.
    pub read_ms: u128,
}

/// A file the page is still reading. `id` tells two files with the same name apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadingFile {
    pub id: u64,
    pub name: String,
}

/// Shared with the page's file reader (drop and File › Open).
pub type ReadingList = std::sync::Arc<std::sync::Mutex<Vec<ReadingFile>>>;

static NEXT_READ: AtomicU64 = AtomicU64::new(1);

/// Record that `name` is being read. The matching [`end_reading`] drops it.
pub fn begin_reading(list: &ReadingList, name: &str) -> u64 {
    let id = NEXT_READ.fetch_add(1, Ordering::Relaxed);
    list.lock().unwrap_or_else(|e| e.into_inner()).push(ReadingFile { id, name: name.to_string() });
    id
}

/// The read finished (bytes arrived, or it failed).
pub fn end_reading(list: &ReadingList, id: u64) {
    list.lock().unwrap_or_else(|e| e.into_inner()).retain(|file| file.id != id);
}

/// Names currently being read, in the order they were accepted.
pub fn reading_names(list: &ReadingList) -> Vec<String> {
    list.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|file| file.name.clone()).collect()
}

/// `file-open: stage=accepted source=drop file="name.psd"`
pub fn log_accepted(source: OpenSource, name: &str) {
    log::info!("{}", accepted_line(source, name));
}

/// `file-open: stage=read file="name.psd" bytes=12345 duration_ms=80`
pub fn log_read(name: &str, bytes: usize, duration_ms: u128) {
    log::info!("{}", read_line(name, bytes, duration_ms));
}

/// A read failed before import. `import_ms` is omitted.
pub fn log_failed_read(name: &str, read_ms: u128, total_ms: u128, error: &str) {
    log::info!("{}", failed_line(name, read_ms, None, total_ms, error));
}

fn accepted_line(source: OpenSource, name: &str) -> String {
    format!("file-open: stage=accepted source={} file={}", source.as_str(), quote(name))
}

fn read_line(name: &str, bytes: usize, duration_ms: u128) -> String {
    format!("file-open: stage=read file={} bytes={bytes} duration_ms={duration_ms}", quote(name))
}

fn import_line(name: &str, duration_ms: u128) -> String {
    format!("file-open: stage=import file={} duration_ms={duration_ms}", quote(name))
}

fn opened_line(name: &str, read_ms: u128, import_ms: u128, total_ms: u128) -> String {
    format!("file-open: stage=opened file={} read_ms={read_ms} import_ms={import_ms} total_ms={total_ms}", quote(name))
}

fn failed_line(name: &str, read_ms: u128, import_ms: Option<u128>, total_ms: u128, error: &str) -> String {
    match import_ms {
        Some(import_ms) => {
            format!("file-open: stage=failed file={} read_ms={read_ms} import_ms={import_ms} total_ms={total_ms} error={}", quote(name), quote(error))
        }
        None => format!("file-open: stage=failed file={} read_ms={read_ms} total_ms={total_ms} error={}", quote(name), quote(error)),
    }
}

/// One log field, quoted so spaces and newlines stay inside it.
fn quote(s: &str) -> String {
    format!("{s:?}")
}

/// A file accepted and read, not imported yet.
struct Pending {
    name: String,
    bytes: Vec<u8>,
    accepted: Instant,
    read_ms: u128,
}

/// Web open progress. Off unless the browser shell calls [`enable`].
#[derive(Default)]
pub(crate) struct Feedback {
    enabled: bool,
    drag_over: bool,
    reading: Vec<String>,
    queue: VecDeque<Pending>,
    /// The queue's first file was drawn as "Opening".
    painted: bool,
    /// The status text this module last wrote, so a finished drag doesn't erase "Opened".
    shown_status: Option<String>,
}

/// The browser shell calls this once at startup.
pub fn enable(app: &mut PhotocraftApp) {
    app.open_feedback.enabled = true;
}

impl PhotocraftApp {
    /// File › Open on the web asks the page to report progress. Desktop leaves this off.
    pub(crate) fn open_progress(&self) -> bool {
        self.open_feedback.enabled
    }
}

/// Take files that arrived since the last frame, import one when its "Opening" card has been
/// painted, and refresh the status line. With progress off, files open immediately.
pub(crate) fn drive(app: &mut PhotocraftApp, ctx: &egui::Context, incoming: Vec<DeliveredFile>) {
    if !app.open_feedback.enabled {
        for file in incoming {
            if let Err(e) = app.open_bytes(&file.name, &file.bytes) {
                app.open_failed(&file.name, &e);
            }
        }
        return;
    }
    i18n::set_current(i18n::Lang::from_pref(&app.session.prefs().interface.language));
    app.open_feedback.drag_over = ctx.input(|i| !i.raw.hovered_files.is_empty());
    app.open_feedback.reading = app.services.open_reading.as_ref().map(reading_names).unwrap_or_default();
    pump(app);
    for file in incoming {
        app.open_feedback.queue.push_back(Pending { name: file.name, bytes: file.bytes, accepted: file.accepted, read_ms: file.read_ms });
    }
    sync_status(app);
    if busy(app) {
        ctx.request_repaint();
    }
}

/// Draw the drag-over scrim or the reading / opening card. Sets the "painted" bit the next
/// [`drive`] needs before it imports.
pub(crate) fn show(app: &mut PhotocraftApp, ctx: &egui::Context) {
    if !app.open_feedback.enabled {
        return;
    }
    i18n::set_current(i18n::Lang::from_pref(&app.session.prefs().interface.language));
    let Some(message) = app.open_feedback.message() else { return };
    paint_scrim(ctx);
    let waiting = !app.open_feedback.queue.is_empty() || !app.open_feedback.reading.is_empty();
    // Painted directly, not in an egui Area: an Area hides itself on its first frame, which is
    // the only frame the user sees before a blocking import.
    paint_card(ctx, &message, waiting);
    if waiting {
        ctx.set_cursor_icon(egui::CursorIcon::Wait);
    }
    if !app.open_feedback.queue.is_empty() {
        app.open_feedback.painted = true;
        ctx.request_repaint();
    } else if !app.open_feedback.reading.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

fn busy(app: &PhotocraftApp) -> bool {
    let feedback = &app.open_feedback;
    feedback.drag_over || !feedback.reading.is_empty() || !feedback.queue.is_empty()
}

/// Import the file whose "Opening" card was drawn, and no other. The rest wait for their own frame.
fn pump(app: &mut PhotocraftApp) {
    if !app.open_feedback.painted {
        return;
    }
    app.open_feedback.painted = false;
    let Some(file) = app.open_feedback.queue.pop_front() else { return };
    let started = monotonic_now();
    let result = app.open_bytes(&file.name, &file.bytes);
    let import_ms = started.elapsed().as_millis();
    let total_ms = file.accepted.elapsed().as_millis();
    log::info!("{}", import_line(&file.name, import_ms));
    match result {
        Ok(_) => log::info!("{}", opened_line(&file.name, file.read_ms, import_ms, total_ms)),
        Err(e) => {
            log::info!("{}", failed_line(&file.name, file.read_ms, Some(import_ms), total_ms, &e));
            app.open_failed(&file.name, &e);
        }
    }
}

fn sync_status(app: &mut PhotocraftApp) {
    if let Some(message) = app.open_feedback.message() {
        app.ui.status = message.clone();
        app.ui.status_error = false;
        app.open_feedback.shown_status = Some(message);
        return;
    }
    if app.open_feedback.shown_status.take().is_some_and(|shown| shown == app.ui.status) {
        app.ui.status.clear();
        app.ui.status_error = false;
    }
}

impl Feedback {
    fn message(&self) -> Option<String> {
        if let Some(head) = self.queue.front() {
            return Some(i18n::fmt(tl!("Opening {name}…"), &[("name", &head.name)]));
        }
        match self.reading.as_slice() {
            [] => {}
            [name] => return Some(i18n::fmt(tl!("Reading {name}…"), &[("name", name)])),
            names => {
                let count = names.len().to_string();
                return Some(i18n::fmt(tl!("Reading {count} files…"), &[("count", &count)]));
            }
        }
        self.drag_over.then(|| tl!("Drop to open").to_string())
    }
}

fn paint_scrim(ctx: &egui::Context) {
    let rect = ctx.content_rect();
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let t = Tokens::get(ctx);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("file-open-scrim")));
    painter.rect_filled(rect, 0.0, t.scrim);
    let inset = rect.shrink(12.0);
    if inset.width() > 1.0 && inset.height() > 1.0 {
        painter.rect_stroke(inset, t.radius_lg, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
    }
}

fn paint_card(ctx: &egui::Context, message: &str, spinner: bool) {
    let rect = ctx.content_rect();
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let t = Tokens::get(ctx);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("file-open-card")));
    let galley = painter.layout_no_wrap(message.to_owned(), egui::FontId::proportional(16.0), t.text);
    let pad = egui::vec2(28.0, 18.0);
    let spinner_w = if spinner { 28.0 } else { 0.0 };
    let text_size = galley.size();
    let size = egui::vec2((text_size.x + spinner_w).max(180.0), text_size.y.max(18.0)) + pad * 2.0;
    let card = egui::Rect::from_center_size(rect.center(), size);
    painter.rect_filled(card, t.radius_lg, t.card);
    painter.rect_stroke(card, t.radius_lg, egui::Stroke::new(1.0, t.card_border), egui::StrokeKind::Inside);
    if spinner {
        let spin_at = egui::pos2(card.left() + pad.x + 8.0, card.center().y);
        paint_spinner(&painter, spin_at, 7.0, t.accent, ctx.input(|i| i.time) as f32);
    }
    let text_pos = egui::pos2(card.left() + pad.x + spinner_w, card.center().y - text_size.y * 0.5);
    painter.galley(text_pos, galley, t.text);
}

/// Eight dots chasing each other. It keeps moving while bytes are read, and freezes during the
/// import, which runs on this same thread.
fn paint_spinner(painter: &egui::Painter, center: egui::Pos2, radius: f32, color: egui::Color32, time: f32) {
    let dots = 8;
    for i in 0..dots {
        let turn = time * 5.0 + i as f32 / dots as f32 * std::f32::consts::TAU;
        let at = center + egui::vec2(turn.cos(), turn.sin()) * radius;
        let alpha = 0.25 + 0.75 * (i + 1) as f32 / dots as f32;
        painter.circle_filled(at, 2.2, color.gamma_multiply(alpha));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use photocraft_color::{ColorMode, SampleType};
    use photocraft_doc::Document;
    use photocraft_geom::Size;
    use std::sync::atomic::AtomicU32;

    fn test_app() -> (PhotocraftApp, std::sync::Arc<AtomicU32>) {
        let calls = std::sync::Arc::new(AtomicU32::new(0));
        let counted = calls.clone();
        let services = Services {
            import: Some(Box::new(move |name: &str, bytes: &[u8], _depth: usize| {
                counted.fetch_add(1, Ordering::SeqCst);
                if bytes == b"bad" {
                    return Err("not an image".into());
                }
                Ok((Document::new(name, Size::new(4, 4), ColorMode::Rgb, SampleType::U8), Vec::new()))
            })),
            ..Default::default()
        };
        (PhotocraftApp::new(photocraft_engine::Session::new(), services), calls)
    }

    fn file(name: &str, bytes: &[u8]) -> DeliveredFile {
        DeliveredFile { name: name.to_string(), bytes: bytes.to_vec(), source: OpenSource::Drop, accepted: monotonic_now(), read_ms: 7 }
    }

    fn input(size: egui::Vec2) -> egui::RawInput {
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() }
    }

    fn texts(output: &egui::FullOutput) -> Vec<String> {
        fn collect(shape: &egui::Shape, text: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text_shape) => text.push(text_shape.galley.text().to_string()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, text)),
                _ => {}
            }
        }
        let mut text = Vec::new();
        for shape in &output.shapes {
            collect(&shape.shape, &mut text);
        }
        text
    }

    /// Paint one frame and return the text on it. The texture delta has to be cleared: dropping
    /// it unread panics.
    fn paint(ctx: &egui::Context, app: &mut PhotocraftApp) -> Vec<String> {
        let output = ctx.run_ui(input(egui::vec2(800.0, 600.0)), |ui| show(app, ui.ctx()));
        let drawn = texts(&output);
        output.drop_without_applying_deltas();
        drawn
    }

    #[test]
    fn stage_lines_name_the_file_and_each_duration() {
        assert_eq!(accepted_line(OpenSource::Drop, "photo.psd"), r#"file-open: stage=accepted source=drop file="photo.psd""#);
        assert_eq!(accepted_line(OpenSource::Open, "a \"b\".psd"), "file-open: stage=accepted source=open file=\"a \\\"b\\\".psd\"");
        assert_eq!(read_line("photo.psd", 12345, 80), r#"file-open: stage=read file="photo.psd" bytes=12345 duration_ms=80"#);
        assert_eq!(import_line("photo.psd", 900), r#"file-open: stage=import file="photo.psd" duration_ms=900"#);
        assert_eq!(opened_line("photo.psd", 80, 900, 1000), r#"file-open: stage=opened file="photo.psd" read_ms=80 import_ms=900 total_ms=1000"#);
        assert_eq!(
            failed_line("photo.psd", 80, Some(12), 100, "not a psd"),
            r#"file-open: stage=failed file="photo.psd" read_ms=80 import_ms=12 total_ms=100 error="not a psd""#
        );
        assert_eq!(
            failed_line("photo.psd", 4, None, 4, "couldn't read\ndropped file"),
            "file-open: stage=failed file=\"photo.psd\" read_ms=4 total_ms=4 error=\"couldn't read\\ndropped file\""
        );
    }

    #[test]
    fn simplified_chinese_open_progress_strings() {
        let zh = i18n::Lang::from_code("zh-hans").expect("zh-hans");
        assert_eq!(i18n::tr(zh, "Drop to open"), "拖放到此处打开");
        assert_eq!(i18n::tr(zh, "Reading {name}…"), "正在读取 {name}…");
        assert_eq!(i18n::fmt(i18n::tr(zh, "Reading {count} files…"), &[("count", "3")]), "正在读取 3 个文件…");
        assert_eq!(i18n::fmt(i18n::tr(zh, "Opening {name}…"), &[("name", "a.psd")]), "正在打开 a.psd…");
        assert_eq!(i18n::fmt(i18n::tr(zh, "Opened {name}"), &[("name", "a.psd")]), "已打开 a.psd");
        assert_eq!(i18n::fmt(i18n::tr(zh, "Couldn't open {name}: {error}"), &[("name", "a.psd"), ("error", "bad")]), "无法打开 a.psd：bad");
    }

    #[test]
    fn progress_off_opens_in_the_same_call() {
        let (mut app, calls) = test_app();
        let ctx = egui::Context::default();
        drive(&mut app, &ctx, vec![file("cat.psd", b"x")]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(app.session.documents().len(), 1);
    }

    #[test]
    fn import_waits_until_opening_has_been_painted() {
        let (mut app, calls) = test_app();
        enable(&mut app);
        let ctx = egui::Context::default();
        PhotocraftApp::setup_context(&ctx, crate::theme::ThemeKind::Pro);
        drive(&mut app, &ctx, vec![file("cat.psd", b"x")]);
        assert_eq!(calls.load(Ordering::SeqCst), 0, "bytes in hand must not import before a painted frame");
        assert_eq!(app.ui.status, "Opening cat.psd…");
        assert!(app.session.documents().is_empty());

        let drawn = paint(&ctx, &mut app);
        assert!(app.open_feedback.painted);
        assert!(drawn.iter().any(|text| text.contains("Opening cat.psd…")), "{drawn:?}");

        drive(&mut app, &ctx, vec![]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(app.session.active().map(|doc| doc.doc.name.as_str()), Some("cat.psd"));
        assert_eq!(app.ui.status, "Opened cat.psd");
        assert!(!app.ui.status_error);
        assert!(app.open_feedback.queue.is_empty());
    }

    #[test]
    fn each_file_gets_its_own_painted_opening_frame() {
        let (mut app, calls) = test_app();
        enable(&mut app);
        let ctx = egui::Context::default();
        PhotocraftApp::setup_context(&ctx, crate::theme::ThemeKind::Pro);
        drive(&mut app, &ctx, vec![file("one.psd", b"x"), file("two.psd", b"y")]);
        assert_eq!(app.ui.status, "Opening one.psd…");
        let drawn = paint(&ctx, &mut app);
        assert!(drawn.iter().any(|text| text.contains("Opening one.psd…")), "{drawn:?}");
        drive(&mut app, &ctx, vec![]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(app.ui.status, "Opening two.psd…");
        assert!(app.session.documents().iter().any(|doc| doc.doc.name == "one.psd"));
        let drawn = paint(&ctx, &mut app);
        assert!(drawn.iter().any(|text| text.contains("Opening two.psd…")), "{drawn:?}");
        drive(&mut app, &ctx, vec![]);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(app.session.documents().iter().any(|doc| doc.doc.name == "two.psd"));
    }

    #[test]
    fn a_failed_import_is_an_error_after_the_opening_frame() {
        let (mut app, calls) = test_app();
        enable(&mut app);
        let ctx = egui::Context::default();
        PhotocraftApp::setup_context(&ctx, crate::theme::ThemeKind::Pro);
        drive(&mut app, &ctx, vec![file("broken.psd", b"bad")]);
        let drawn = paint(&ctx, &mut app);
        assert!(drawn.iter().any(|text| text.contains("Opening broken.psd…")), "{drawn:?}");
        drive(&mut app, &ctx, vec![]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(app.session.documents().is_empty());
        assert!(app.ui.status_error);
        assert_eq!(app.ui.status, "Couldn't open broken.psd: not an image");
    }

    #[test]
    fn reading_and_drag_over_use_the_status_bar_and_the_card() {
        let (mut app, _) = test_app();
        enable(&mut app);
        app.session.edit_prefs(|prefs| prefs.interface.language = "zh-hans".into());
        let list = ReadingList::default();
        let id = begin_reading(&list, "photo.psd");
        app.services.open_reading = Some(list.clone());
        let ctx = egui::Context::default();
        PhotocraftApp::setup_context(&ctx, crate::theme::ThemeKind::Pro);
        drive(&mut app, &ctx, vec![]);
        assert_eq!(app.ui.status, "正在读取 photo.psd…");
        let drawn = paint(&ctx, &mut app);
        assert!(drawn.iter().any(|text| text.contains("正在读取 photo.psd…")), "{drawn:?}");

        end_reading(&list, id);
        begin_reading(&list, "a.psd");
        begin_reading(&list, "b.psd");
        drive(&mut app, &ctx, vec![]);
        assert_eq!(app.ui.status, "正在读取 2 个文件…");

        list.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let mut hover = input(egui::vec2(900.0, 600.0));
        hover.hovered_files.push(egui::HoveredFile { path: Some("photo.psd".into()), ..Default::default() });
        let output = ctx.run_ui(hover, |ui| {
            drive(&mut app, ui.ctx(), vec![]);
            assert_eq!(app.ui.status, "拖放到此处打开");
            show(&mut app, ui.ctx());
        });
        let drawn = texts(&output);
        output.drop_without_applying_deltas();
        assert!(drawn.iter().any(|text| text.contains("拖放到此处打开")), "{drawn:?}");
    }

    /// The same arithmetic the drop handler, File › Open and [`pump`] log. It has to return on
    /// `wasm32-unknown-unknown`: `std::time::Instant::now` panics there before a stage line.
    #[test]
    fn stage_clock_reports_durations_for_each_log_field() {
        let accepted = monotonic_now();
        let read_at = monotonic_now();
        let read_ms = read_at.elapsed().as_millis();
        let started = monotonic_now();
        let import_ms = started.elapsed().as_millis();
        let total_ms = accepted.elapsed().as_millis();
        assert!(read_ms <= total_ms);
        assert!(import_ms <= total_ms);
        assert!(total_ms < 60_000, "stage clock returned {total_ms} ms");
        let opened = opened_line("photo.psd", read_ms, import_ms, total_ms);
        assert!(opened.contains(&format!("read_ms={read_ms}")));
        assert!(opened.contains(&format!("import_ms={import_ms}")));
        assert!(opened.contains(&format!("total_ms={total_ms}")));
        let failed = failed_line("photo.psd", read_ms, None, total_ms, "couldn't read dropped file");
        assert!(failed.contains(&format!("read_ms={read_ms}")));
        assert!(failed.contains(&format!("total_ms={total_ms}")));
        assert!(!failed.contains("import_ms"));
    }

    /// A comment may name the panicking call. The guard looks at code.
    #[test]
    fn std_instant_detector_ignores_comments_and_duration() {
        let noted = "// std::time::Instant::now panics on wasm32-unknown-unknown\npub use web_time::Instant;\nlet t = Instant::now();\n";
        let code = code_without_comments(noted);
        assert!(!mentions_std_instant(&code), "{code}");
        assert!(!mentions_std_instant("std::time::Duration::from_millis(16)"));
        assert!(mentions_std_instant("let t = std::time::Instant::now();"));
        assert!(mentions_std_instant("use std::time::Instant;"));
        assert!(mentions_std_instant("use std::time::{Duration, Instant};"));
        assert!(!mentions_std_instant("use web_time::Instant;\nlet t = Instant::now();"));
    }

    /// Drop, File › Open and import must not call the standard instant. That call compiles for
    /// wasm32 and panics at runtime, so `cargo check --target wasm32-unknown-unknown` stays green
    /// while the page dies on the first dropped file.
    #[test]
    fn file_open_stages_do_not_call_the_unsupported_clock() {
        let ui = code_without_comments(production_source(include_str!("open_feedback.rs")));
        assert!(!mentions_std_instant(&ui), "open_feedback timings must use web_time::Instant\n{ui}");
        assert!(ui.contains("web_time::Instant"), "the file-open instant is web_time::Instant");
        assert!(ui.contains("fn monotonic_now"), "stamps go through monotonic_now");
        assert_eq!(ui.matches("Instant::now()").count(), 1, "only monotonic_now calls Instant::now\n{ui}");

        let web = code_without_comments(include_str!("../../../apps/photocraft-web/src/web.rs"));
        assert!(!mentions_std_instant(&web), "the browser shell must stamp with open_feedback::monotonic_now\n{web}");
        assert!(!web.contains("SystemTime::now"), "file-open timings must not call SystemTime::now");
        assert!(!web.contains("Instant::now()"));
        assert_eq!(web.matches("open_feedback::monotonic_now()").count(), 4, "accept and read, for a drop and for File › Open");
    }

    fn production_source(src: &str) -> &str {
        src.split_once("#[cfg(test)]").map(|(prod, _)| prod).unwrap_or(src)
    }

    fn mentions_std_instant(code: &str) -> bool {
        if code.contains("std::time::Instant") {
            return true;
        }
        // `use std::time::{Duration, Instant}` does not contain the path `std::time::Instant`.
        code.split("use std::time::").skip(1).any(|rest| {
            let Some(rest) = rest.strip_prefix('{') else { return false };
            let inside = rest.split('}').next().unwrap_or("");
            inside.split(',').any(|name| name.trim() == "Instant")
        })
    }

    /// `//` and `/* */` removed, strings kept, so a note that names the panicking call is not a hit.
    fn code_without_comments(src: &str) -> String {
        let mut out = String::with_capacity(src.len());
        let mut chars = src.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '/' if chars.peek() == Some(&'/') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if n == '\n' {
                            out.push('\n');
                            break;
                        }
                    }
                }
                '/' if chars.peek() == Some(&'*') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '*' && chars.peek() == Some(&'/') {
                            chars.next();
                            break;
                        }
                    }
                }
                '"' => {
                    out.push('"');
                    while let Some(n) = chars.next() {
                        out.push(n);
                        if n == '\\' {
                            if let Some(escaped) = chars.next() {
                                out.push(escaped);
                            }
                        } else if n == '"' {
                            break;
                        }
                    }
                }
                _ => out.push(c),
            }
        }
        out
    }
}
