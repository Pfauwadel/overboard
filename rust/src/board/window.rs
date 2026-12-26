//! An infinite whiteboard in a regular window. The board is saved continuously to an autosave file, so closing never
//! loses anything, and to a .overboard file on demand.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{fs, io};

use tiny_skia::Pixmap;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::NamedKey;
use winit::window::{Icon, Theme, Window};

use super::autosave::Autosave;
use super::file::{self, BoardContent, BoardSession, EXTENSION};
use crate::distribution::app_info;
use crate::geom::{Point, Rect, Vector, pt};
use crate::ink::canvas::Canvas;
use crate::ink::element::Element;
use crate::ink::settings::ToolSettings;
use crate::ink::{picture, shortcuts};
use crate::keys::KeyPress;
use crate::overlay::ScreenCapture;
use crate::paint::{Picture, encode_png};
use crate::tray;
use crate::ui::dialog::{Answer, SaveChangesDialog};
use crate::ui::hud::Part;
use crate::ui::toolbar::{Entry, Toolbar};
use crate::ui::view::{Background, View, paper};
use crate::ui::{self, Action};
use crate::window::shell::{Request, Shell};

const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);

const EXTRA: [Entry; 7] = [
    (Action::NewBoard, "Nouveau tableau (Ctrl+N)", "M6 3 H14 L19 8 V21 H6 Z M14 3 V8 H19"),
    (Action::Open, "Ouvrir (Ctrl+O)", "M3 6 H9 L11 8 H21 V19 H3 Z"),
    (Action::Save, "Enregistrer (Ctrl+S)", "M5 4 H16 L20 8 V20 H5 Z M8 4 V9 H15 V4 M8 20 V14 H16 V20"),
    (Action::ShowAll, "Tout voir (Ctrl+0)", "M4 9 V4 H9 M15 4 H20 V9 M20 15 V20 H15 M9 20 H4 V15"),
    (Action::Export, "Exporter en PNG (Ctrl+E)", "M4 5 H20 V19 H4 Z M4 16 L9 11 L13 15 L16 12 L20 16"),
    (Action::ToggleDark, "Fond clair ou sombre (B)", "M20 14 A8 8 0 1 1 10 4 A6 6 0 0 0 20 14 Z"),
    (Action::ToggleGrid, "Grille (Ctrl+G)", "M4 4 H20 V20 H4 Z M9.3 4 V20 M14.7 4 V20 M4 9.3 H20 M4 14.7 H20"),
];

/// What replaces the board, once its changes are saved or given up.
#[derive(Clone, Debug)]
enum Replacement {
    New,
    /// A board to choose.
    Choose,
    File(PathBuf),
}

/// What a file is chosen for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Open,
    Save,
    Export,
}

/// What comes back from other threads, through the event loop.
#[derive(Debug)]
pub enum BoardEvent {
    /// None if the user cancelled.
    Chosen(Purpose, Option<PathBuf>),
    AutosaveFailed,
}

type Sender = Arc<dyn Fn(BoardEvent) + Send + Sync>;

pub struct BoardWindow {
    shell: Shell,
    autosave: Autosave,
    send: Sender,
    /// The .overboard file the board was opened from or saved to, and whether it changed since.
    path: Option<PathBuf>,
    modified: bool,
    /// The zoom last shown to the user.
    shown_zoom: f64,
    autosave_at: Option<Instant>,
    replacement: Option<Replacement>,
    /// A file is being chosen: one at a time.
    choosing: bool,
    exported: Option<Pixmap>,
    /// Files being dropped, announced one by one.
    dropped: Vec<PathBuf>,
    dropped_at: Point,
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

impl BoardWindow {
    /// Reopens the board as it was left.
    pub fn open(event_loop: &ActiveEventLoop, send: Sender) -> Option<BoardWindow> {
        let icon = Icon::from_rgba(tray::icon(false), tray::ICON_SIDE, tray::ICON_SIDE).ok();
        let attributes = Window::default_attributes()
            .with_title("Overboard")
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_min_inner_size(LogicalSize::new(480.0, 360.0))
            .with_maximized(true)
            .with_window_icon(icon);
        let background = Background::Paper { dark: false, grid: true };
        let view = View::new(Canvas::new(true), Toolbar::new(None, &EXTRA), background);
        let autosave = Autosave::new(app_info::data_directory().join(format!("tableau.{EXTENSION}")));
        let mut board = BoardWindow {
            shell: Shell::new(event_loop, attributes, view, false)?,
            autosave,
            send,
            path: None,
            modified: false,
            shown_zoom: 1.0,
            autosave_at: None,
            replacement: None,
            choosing: false,
            exported: None,
            dropped: Vec::new(),
            dropped_at: Point::default(),
        };
        board.restore(event_loop.system_theme() == Some(Theme::Dark));
        board.shell.view.hud.show(
            Duration::from_secs(4),
            &[
                Part::Key("Espace + glisser"),
                Part::Text("déplacer"),
                Part::Key("Ctrl + molette"),
                Part::Text("zoom"),
                Part::Key("Ctrl+0"),
                Part::Text("tout voir"),
            ],
        );
        Some(board)
    }

    pub fn window(&self) -> &Window {
        &self.shell.window
    }

    fn canvas(&mut self) -> &mut Canvas {
        &mut self.shell.view.canvas
    }

    fn message(&mut self, text: &str) {
        self.shell.view.hud.message(text);
    }

    fn name(&self) -> String {
        let stem = self.path.as_deref().and_then(Path::file_stem);
        stem.map_or_else(|| "Tableau".into(), |s| s.to_string_lossy().into_owned())
    }

    /// Whether replacing the board would lose work that only lives in the autosave.
    fn has_unsaved_work(&self) -> bool {
        if self.path.is_none() { !self.shell.view.canvas.elements().is_empty() } else { self.modified }
    }

    fn style(&self) -> (bool, bool) {
        match self.shell.view.background() {
            Background::Paper { dark, grid } => (dark, grid),
            Background::Screen => (false, false),
        }
    }

    fn set_style(&mut self, dark: bool, grid: bool) {
        self.canvas().paper = Some(paper(dark));
        self.canvas().set_dark(dark);
        self.shell.view.toolbar.grid = grid;
        self.shell.view.set_background(Background::Paper { dark, grid });
        self.shell.window.set_theme(Some(if dark { Theme::Dark } else { Theme::Light }));
    }

    // The board and its files

    fn restore(&mut self, dark: bool) {
        let empty = BoardContent { elements: Vec::new(), dark, grid: true, offset: Vector::ZERO, zoom: 1.0 };
        let autosave = self.autosave.path().to_owned();
        match file::read(&autosave) {
            Ok((content, session)) => {
                self.show(content);
                let session = session.unwrap_or_default();
                (self.path, self.modified) = (session.path.map(PathBuf::from), session.modified);
            }
            Err(_) => {
                self.show(empty);
                if autosave.exists() {
                    // Keep the unreadable file aside rather than overwriting it.
                    let _ = fs::rename(&autosave, autosave.with_extension(format!("{EXTENSION}.bak")));
                }
            }
        }
        self.update_title();
    }

    fn show(&mut self, content: BoardContent) {
        self.canvas().load(content.elements);
        self.canvas().set_view(content.offset, content.zoom);
        self.set_style(content.dark, content.grid);
        // Neither is something the user did.
        self.canvas().take_changed();
        self.canvas().take_view_changed();
        self.shown_zoom = self.canvas().zoom();
    }

    fn content(&self) -> BoardContent {
        let (dark, grid) = self.style();
        let canvas = &self.shell.view.canvas;
        BoardContent { elements: canvas.elements().to_vec(), dark, grid, offset: canvas.offset(), zoom: canvas.zoom() }
    }

    fn session(&self) -> BoardSession {
        let path = self.path.as_ref().map(|p| p.to_string_lossy().into_owned());
        BoardSession { path, modified: self.modified }
    }

    fn update_title(&self) {
        let mark = if self.path.is_some() && self.modified { " •" } else { "" };
        self.shell.window.set_title(&format!("{}{mark} — Overboard", self.name()));
    }

    fn mark_modified(&mut self) {
        if !std::mem::replace(&mut self.modified, true) {
            self.update_title();
        }
        self.autosave_at = Some(Instant::now() + AUTOSAVE_DELAY);
    }

    fn save_session(&mut self) {
        self.canvas().commit_text();
        self.autosave_at = None;
        let send = self.send.clone();
        self.autosave.save(self.content(), self.session(), move || send(BoardEvent::AutosaveFailed));
    }

    /// Writes the autosave before returning: the board is about to close.
    pub fn close(&mut self) {
        self.canvas().commit_text();
        self.follow_changes();
        self.autosave.save_now(self.content(), self.session());
    }

    fn replace_with(&mut self, content: BoardContent, path: Option<PathBuf>) {
        self.show(content);
        (self.path, self.modified) = (path, false);
        self.update_title();
        self.save_session();
    }

    /// Replaces the board, offering first to save it.
    fn replace(&mut self, replacement: Replacement) {
        if self.choosing || self.shell.view.dialog.is_some() {
            return;
        }
        self.canvas().commit_text();
        self.replacement = Some(replacement);
        if self.has_unsaved_work() {
            // The space bar may be released while the question is asked.
            self.canvas().hold_pan_key(false);
            self.shell.view.dialog = Some(SaveChangesDialog::new(&self.name()));
        } else {
            self.finish_replacing();
        }
        self.shell.view.invalidate();
    }

    fn finish_replacing(&mut self) {
        match self.replacement.take() {
            None => {}
            Some(Replacement::New) => {
                let (dark, grid) = self.style();
                let empty = BoardContent { elements: Vec::new(), dark, grid, offset: Vector::ZERO, zoom: 1.0 };
                self.replace_with(empty, None);
            }
            Some(Replacement::Choose) => self.choose(Purpose::Open),
            Some(Replacement::File(path)) => self.read(path),
        }
    }

    fn answer(&mut self, answer: Answer) {
        self.shell.view.dialog = None;
        self.shell.view.invalidate();
        match answer {
            Answer::Save => self.save(false),
            Answer::Discard => self.finish_replacing(),
            Answer::Cancel => self.replacement = None,
        }
    }

    fn read(&mut self, path: PathBuf) {
        match file::read(&path) {
            Ok((content, _)) => self.replace_with(content, Some(path)),
            Err(error) => self.message(&format!("Impossible d'ouvrir {} : {error}", name_of(&path))),
        }
    }

    /// Opens a board file given from outside (double-click, dropped file), offering to save the current board first.
    pub fn open_file(&mut self, path: PathBuf) {
        let full = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        // Already the open board: nothing to reload.
        if self.path.as_deref().is_some_and(|open| full(open) == full(&path)) {
            return;
        }
        self.replace(Replacement::File(path));
    }

    /// Saves to the board's file, asking for one if it has none (or `elsewhere`).
    fn save(&mut self, elsewhere: bool) {
        self.canvas().commit_text();
        match self.path.clone() {
            Some(path) if !elsewhere => self.write(path),
            _ => self.choose(Purpose::Save),
        }
    }

    fn write(&mut self, path: PathBuf) {
        self.follow_changes();
        if let Err(error) = file::write(&path, &self.content(), None) {
            self.replacement = None;
            self.message(&format!("Impossible d'enregistrer : {error}"));
            return;
        }
        self.message(&format!("Enregistré : {}", name_of(&path)));
        (self.path, self.modified) = (Some(path), false);
        self.update_title();
        self.save_session();
        self.finish_replacing();
    }

    /// Asks for a file. The answer comes as an event: the board stays usable meanwhile where the system allows it.
    fn choose(&mut self, purpose: Purpose) {
        if std::mem::replace(&mut self.choosing, true) {
            return;
        }
        let (label, extension) =
            if purpose == Purpose::Export { ("Image PNG", "png") } else { ("Tableau Overboard", EXTENSION) };
        let title = match purpose {
            Purpose::Open => "Ouvrir un tableau",
            Purpose::Save => "Enregistrer le tableau",
            Purpose::Export if self.shell.view.canvas.has_selection() => "Exporter la sélection",
            Purpose::Export => "Exporter le tableau",
        };
        let mut dialog =
            rfd::AsyncFileDialog::new().set_title(title).add_filter(label, &[extension]).set_parent(&*self.shell.window);
        if let Some(folder) = self.path.as_deref().and_then(Path::parent).filter(|f| f.is_dir()) {
            dialog = dialog.set_directory(folder);
        }
        let send = self.send.clone();
        let with_extension = move |path: PathBuf| {
            // Not every system adds it.
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension)) {
                return path;
            }
            let mut name = path.into_os_string();
            name.push(format!(".{extension}"));
            PathBuf::from(name)
        };
        if purpose == Purpose::Open {
            let file = dialog.pick_file();
            std::thread::spawn(move || {
                let path = pollster::block_on(file).map(|f| f.path().to_owned());
                send(BoardEvent::Chosen(purpose, path));
            });
        } else {
            let file = dialog.set_file_name(format!("{}.{extension}", self.name())).save_file();
            std::thread::spawn(move || {
                let path = pollster::block_on(file).map(|f| with_extension(f.path().to_owned()));
                send(BoardEvent::Chosen(purpose, path));
            });
        }
    }

    pub fn received(&mut self, event: BoardEvent) {
        match event {
            BoardEvent::AutosaveFailed => self.message("Sauvegarde automatique impossible"),
            BoardEvent::Chosen(purpose, path) => {
                self.choosing = false;
                let exported = self.exported.take();
                match (purpose, path) {
                    (Purpose::Open, Some(path)) => self.read(path),
                    (Purpose::Save, Some(path)) => self.write(path),
                    (Purpose::Export, Some(path)) => {
                        let written = exported.map_or(Err(io::ErrorKind::NotFound.into()), |p| fs::write(&path, encode_png(&p)));
                        self.message(&match written {
                            Ok(()) => format!("Exporté : {}", name_of(&path)),
                            Err(error) => format!("Impossible d'exporter : {error}"),
                        });
                    }
                    (_, None) => self.replacement = None,
                }
            }
        }
    }

    /// Saves the selection, or the whole board, as a PNG picture with the board's background.
    fn export(&mut self) {
        if self.choosing {
            return;
        }
        self.canvas().commit_text();
        self.exported = self.canvas().render_picture();
        if self.exported.is_none() {
            return self.message("Rien à exporter : le tableau est vide");
        }
        self.choose(Purpose::Export);
    }

    /// Places screens sent from drawing mode to the right of the content, as one undoable step, and shows them.
    pub fn add_captures(&mut self, captures: Vec<ScreenCapture>) {
        const GAP: f64 = 80.0;
        self.canvas().commit_text();
        let content = self.canvas().content_bounds();
        let (mut x, y) = content.map_or((0.0, 0.0), |b| (b.right() + GAP, b.y));
        let incomplete = captures.iter().any(|c| c.screenshot.is_none());
        let mut added = Vec::new();
        let mut frames = Vec::new();
        for ScreenCapture { screenshot, size, elements } in captures {
            let frame = Rect::new(x, y, size.width, size.height);
            added.extend(screenshot.map(|picture: Arc<Picture>| Element::image(picture, frame)));
            added.extend(elements.iter().map(|e| e.translate(pt(x, y))));
            frames.push(frame);
            x = frame.right() + GAP;
        }
        self.canvas().add(added);
        if let Some(area) = Rect::union_all(frames) {
            self.canvas().show_area(area);
        }
        if incomplete {
            self.message("Capture d'écran indisponible : seules les annotations ont été envoyées");
        }
    }

    // Input

    /// Returns whether the window was asked to close.
    pub fn event(&mut self, event: WindowEvent, settings: &mut ToolSettings) -> bool {
        match self.shell.event(event, settings) {
            None => {}
            Some(Request::Close) => return true,
            Some(Request::Action(action)) => self.act(action, settings),
            Some(Request::Key(key)) => self.key(&key, settings),
            Some(Request::KeyReleased(NamedKey::Space)) | Some(Request::LostFocus) => self.canvas().hold_pan_key(false),
            Some(Request::KeyReleased(_)) => {}
            Some(Request::Dropped(file, position)) => {
                self.dropped.push(file);
                self.dropped_at = position;
            }
        }
        false
    }

    fn act(&mut self, action: Action, settings: &mut ToolSettings) {
        let Some(action) = ui::apply(action, settings, &mut self.shell.view.canvas) else { return };
        let (dark, grid) = self.style();
        match action {
            Action::NewBoard => self.replace(Replacement::New),
            Action::Open => self.replace(Replacement::Choose),
            Action::Save => self.save(false),
            Action::SaveAs => self.save(true),
            Action::ShowAll => self.canvas().fit_content(),
            Action::Export => self.export(),
            Action::ToggleDark | Action::ToggleGrid => {
                let changes_dark = action == Action::ToggleDark;
                self.set_style(dark ^ changes_dark, grid ^ !changes_dark);
                self.mark_modified();
            }
            Action::Answer(answer) => self.answer(answer),
            _ => {}
        }
    }

    fn key(&mut self, key: &KeyPress, settings: &mut ToolSettings) {
        let (command, letter) = (key.modifiers.command, key.character());
        let action = match letter {
            Some('s') if command && key.modifiers.shift => Action::SaveAs,
            Some('s') if command => Action::Save,
            Some('o') if command => Action::Open,
            Some('n') if command => Action::NewBoard,
            Some('g') if command => Action::ToggleGrid,
            Some('e') if command => Action::Export,
            Some('b') if !command => Action::ToggleDark,
            _ if command && key.digit() == Some(0) => Action::ShowAll,
            _ => return self.other_key(key, settings),
        };
        self.act(action, settings);
    }

    fn other_key(&mut self, key: &KeyPress, settings: &mut ToolSettings) {
        let command = key.modifiers.command;
        let canvas = &mut self.shell.view.canvas;
        match key.named() {
            Some(NamedKey::Space) => canvas.hold_pan_key(true),
            Some(NamedKey::Escape) if canvas.is_cropping() => canvas.end_crop(false),
            Some(NamedKey::Escape) => canvas.clear_selection(),
            _ if command && key.is_plus() => canvas.zoom_by(1.25),
            _ if command && key.is_minus() => canvas.zoom_by(0.8),
            _ => {
                shortcuts::handle(key, settings, canvas);
            }
        }
    }

    fn take_dropped(&mut self, settings: &mut ToolSettings) {
        if self.dropped.is_empty() || self.shell.view.dialog.is_some() {
            return self.dropped.clear();
        }
        let files = std::mem::take(&mut self.dropped);
        if let Some(board) = files.iter().find(|f| file::is_board(f)) {
            return self.open_file(board.clone());
        }
        let position = self.dropped_at;
        self.canvas().add_pictures(&picture::load(&files), position, settings);
    }

    fn follow_changes(&mut self) {
        if self.canvas().take_changed() {
            self.mark_modified();
        }
        if self.canvas().take_view_changed() {
            let zoom = self.canvas().zoom();
            if std::mem::replace(&mut self.shown_zoom, zoom) != zoom {
                let text = format!("{:.0} %", zoom * 100.0);
                self.shell.view.hud.show(Duration::from_secs(1), &[Part::Text(&text)]);
            }
            self.autosave_at = Some(Instant::now() + AUTOSAVE_DELAY);
        }
    }

    /// Shows and saves what changed. Returns when to do it again, if something is due.
    pub fn update(&mut self, event_loop: &ActiveEventLoop, settings: &mut ToolSettings) -> Option<Instant> {
        self.take_dropped(settings);
        self.follow_changes();
        if self.autosave_at.is_some_and(|at| at <= Instant::now()) {
            // Saving validates the text being typed: wait until it is done.
            if self.canvas().is_editing_text() {
                self.autosave_at = Some(Instant::now() + AUTOSAVE_DELAY);
            } else {
                self.save_session();
            }
        }
        [self.shell.update(event_loop, settings), self.autosave_at].into_iter().flatten().min()
    }
}
