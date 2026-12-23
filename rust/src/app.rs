//! Lives in the notification area: drawing mode and the board are shown on demand.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

use crate::board::file;
use crate::board::window::{BoardEvent, BoardWindow};
use crate::distribution::single_instance::SingleInstance;
use crate::distribution::updates::{self, Release};
use crate::distribution::{app_info, autostart, file_association};
use crate::ink::settings::ToolSettings;
use crate::input::{self, GlobalInput};
use crate::overlay::{self, Overlay, ScreenCapture};
use crate::preferences::Preferences;
use crate::tray::{Command, State, Tray};
use crate::ui::Action;
use crate::window::foreground;

const FIRST_UPDATE_CHECK: Duration = Duration::from_secs(10);
/// The taskbar may not be ready yet when Overboard starts with the session.
const TRAY_RETRY: Duration = Duration::from_secs(3);
const TRAY_ATTEMPTS: u32 = 20;
const UPDATE_CHECKS: Duration = Duration::from_secs(24 * 60 * 60);

/// What other threads tell the application.
enum AppEvent {
    Input(input::Event),
    Tray(Command),
    Board(BoardEvent),
    Captured(Vec<ScreenCapture>),
    /// A board file opened from the system, or Overboard launched again.
    Launched(Option<PathBuf>),
    Update(Release),
}

struct App {
    proxy: EventLoopProxy<AppEvent>,
    settings: ToolSettings,
    preferences: Preferences,
    overlay: Option<Overlay>,
    board: Option<BoardWindow>,
    input: Option<GlobalInput>,
    tray: Option<Tray>,
    /// How many more times to try showing the icon, and when.
    tray_attempts: u32,
    next_tray_attempt: Instant,
    state: State,
    update: Option<Release>,
    next_update_check: Instant,
}

/// Runs until the user quits. `file`: a board to open.
pub fn run(instance: SingleInstance, file: Option<PathBuf>) -> Result<(), winit::error::EventLoopError> {
    let mut builder = EventLoop::with_user_event();
    #[cfg(target_os = "linux")]
    {
        // Under Wayland too, through XWayland: Wayland lets no application cover the screen or place its windows.
        winit::platform::x11::EventLoopBuilderExtX11::with_x11(&mut builder);
    }
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        // No icon in the Dock.
        builder.with_activation_policy(ActivationPolicy::Accessory);
    }
    let event_loop = builder.build()?;
    let proxy = event_loop.create_proxy();
    let sender = sender(&proxy, AppEvent::Launched);
    #[cfg(target_os = "macos")]
    let _delegate = finder::receive_files(sender.clone());
    instance.listen(move |file| sender(file));
    if file.is_some() {
        let _ = proxy.send_event(AppEvent::Launched(file));
    }
    // The first text would otherwise wait for the fonts.
    std::thread::spawn(crate::text::preload);

    let preferences = Preferences::load();
    let mut app = App {
        proxy,
        settings: ToolSettings::default(),
        preferences,
        overlay: None,
        board: None,
        input: None,
        tray: None,
        tray_attempts: TRAY_ATTEMPTS,
        next_tray_attempt: Instant::now(),
        state: State::default(),
        update: None,
        next_update_check: Instant::now() + FIRST_UPDATE_CHECK,
    };
    event_loop.run_app(&mut app)
}

/// Sends to the application from any thread.
fn sender<T: 'static>(
    proxy: &EventLoopProxy<AppEvent>,
    wrap: impl Fn(T) -> AppEvent + Send + Sync + 'static,
) -> Arc<dyn Fn(T) + Send + Sync> {
    let proxy = proxy.clone();
    // Fails only once the application has ended.
    Arc::new(move |event| drop(proxy.send_event(wrap(event))))
}

impl App {
    fn start(&mut self) {
        let send = sender(&self.proxy, AppEvent::Input);
        let input = GlobalInput::start(move |event| send(event));
        input.set_buttons(self.preferences.toggle_mouse_button, self.preferences.board_mouse_button);
        self.input = Some(input);

        self.read_state();
    }

    /// Returns when to try again, if the icon cannot be shown yet.
    fn show_tray(&mut self) -> Option<Instant> {
        if self.tray.is_some() || self.tray_attempts == 0 {
            return None;
        }
        if Instant::now() >= self.next_tray_attempt {
            let send = sender(&self.proxy, AppEvent::Tray);
            self.tray = Tray::new(self.state.clone(), move |command| send(command));
            self.tray_attempts -= 1;
            self.next_tray_attempt = Instant::now() + TRAY_RETRY;
            if self.tray.is_none() && self.tray_attempts == 0 {
                eprintln!("Overboard : zone de notification indisponible.");
            }
        }
        (self.tray.is_none() && self.tray_attempts > 0).then_some(self.next_tray_attempt)
    }

    fn read_state(&mut self) {
        self.state = State {
            drawing: self.overlay.is_some(),
            toggle_button: self.preferences.toggle_mouse_button,
            board_button: self.preferences.board_mouse_button,
            autostart: autostart::is_enabled(),
            check_for_updates: self.preferences.check_for_updates,
            association: file_association::is_registered(),
            shortcut_failed: self.state.shortcut_failed,
            update: self.update.as_ref().map(|u| u.version.clone()),
        };
    }

    fn update_tray(&mut self) {
        if let Some(tray) = &self.tray {
            tray.update(self.state.clone());
        }
    }

    // Drawing mode

    fn drawing_changed(&mut self) {
        let drawing = self.overlay.is_some();
        if let Some(input) = &self.input {
            input.set_drawing(drawing);
        }
        self.state.drawing = drawing;
        self.update_tray();
    }

    fn toggle_drawing(&mut self, event_loop: &ActiveEventLoop) {
        self.overlay = match self.overlay.take() {
            Some(_) => None,
            None => Overlay::open(event_loop, &self.settings),
        };
        self.drawing_changed();
    }

    fn stop_drawing(&mut self) {
        if self.overlay.take().is_some() {
            self.drawing_changed();
        }
    }

    fn send_to_board(&mut self) {
        let Some(overlay) = self.overlay.take() else { return };
        let screens = overlay.into_annotated();
        self.drawing_changed();
        let send = sender(&self.proxy, AppEvent::Captured);
        std::thread::spawn(move || send(overlay::capture(screens)));
    }

    fn escape(&mut self) {
        if self.overlay.as_mut().is_some_and(Overlay::escape) {
            self.stop_drawing();
        }
    }

    // The board

    fn show_board(&mut self, event_loop: &ActiveEventLoop) {
        if self.board.is_none() {
            self.board = BoardWindow::open(event_loop, sender(&self.proxy, AppEvent::Board));
            if let Some(board) = &mut self.board {
                board.update(event_loop, &mut self.settings);
                board.window().set_visible(true);
            }
        }
        if let Some(board) = &self.board {
            if board.window().is_minimized() == Some(true) {
                board.window().set_minimized(false);
            }
            foreground::bring(board.window());
        }
    }

    /// The board's mouse button: in drawing mode, sends the annotated screen to the board; otherwise shows the
    /// board, or puts it away when it is already in front.
    fn toggle_board(&mut self, event_loop: &ActiveEventLoop) {
        if self.overlay.is_some() {
            return self.send_to_board();
        }
        match self.board.as_ref().map(BoardWindow::window) {
            Some(window) if window.is_minimized() != Some(true) && foreground::contains(window) => {
                window.set_minimized(true);
            }
            _ => self.show_board(event_loop),
        }
    }

    // The menu

    fn command(&mut self, command: Command, event_loop: &ActiveEventLoop) {
        match command {
            Command::ToggleDrawing => return self.toggle_drawing(event_loop),
            Command::ShowBoard => return self.show_board(event_loop),
            Command::Quit => return event_loop.exit(),
            Command::Releases => app_info::open_url(app_info::RELEASES_URL),
            Command::Download => app_info::open_url(self.update.as_ref().map_or(app_info::RELEASES_URL, |u| &u.url)),
            Command::Autostart => {
                autostart::set(!autostart::is_enabled());
            }
            Command::Association => {
                file_association::set(!file_association::is_registered().unwrap_or_default());
            }
            Command::Button { board, button } => {
                self.preferences.choose(board, button);
                self.preferences.save();
                if let Some(input) = &self.input {
                    input.set_buttons(self.preferences.toggle_mouse_button, self.preferences.board_mouse_button);
                }
            }
            Command::CheckForUpdates => {
                self.preferences.check_for_updates = !self.preferences.check_for_updates;
                self.preferences.save();
                self.check_for_update();
            }
        }
        self.read_state();
        self.update_tray();
    }

    fn check_for_update(&mut self) {
        // Unchecking the menu item means no request at all, not just no notification.
        if !self.preferences.check_for_updates || self.update.is_some() {
            return;
        }
        let send = sender(&self.proxy, AppEvent::Update);
        std::thread::spawn(move || updates::find_newer_release().into_iter().for_each(|release| send(release)));
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if cause == StartCause::Init {
            self.start();
        }
    }

    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Input(input::Event::Toggle) => self.toggle_drawing(event_loop),
            AppEvent::Input(input::Event::Board) => self.toggle_board(event_loop),
            AppEvent::Input(input::Event::Escape) => self.escape(),
            AppEvent::Input(input::Event::Failed) => {
                self.state.shortcut_failed = true;
                self.update_tray();
            }
            AppEvent::Tray(command) => self.command(command, event_loop),
            AppEvent::Board(event) => {
                if let Some(board) = &mut self.board {
                    board.received(event);
                }
            }
            AppEvent::Captured(captures) => {
                self.show_board(event_loop);
                if let Some(board) = &mut self.board {
                    board.add_captures(captures);
                }
            }
            AppEvent::Launched(file) => {
                self.show_board(event_loop);
                if let (Some(board), Some(file)) = (&mut self.board, file.filter(|f| file::is_board(f))) {
                    board.open_file(file);
                }
            }
            AppEvent::Update(release) => {
                self.update = Some(release);
                self.read_state();
                self.update_tray();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(overlay) = self.overlay.as_mut().filter(|o| o.owns(id)) {
            match overlay.event(id, event, &mut self.settings) {
                Some(Action::Close) => self.stop_drawing(),
                Some(Action::SendToBoard) => self.send_to_board(),
                Some(Action::OpenBoard) => {
                    self.stop_drawing();
                    self.show_board(event_loop);
                }
                _ => {}
            }
        } else if let Some(board) = self.board.as_mut().filter(|b| b.window().id() == id)
            && board.event(event, &mut self.settings)
        {
            board.close();
            self.board = None;
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if Instant::now() >= self.next_update_check {
            self.next_update_check = Instant::now() + UPDATE_CHECKS;
            self.check_for_update();
        }
        let next = [
            Some(self.next_update_check),
            self.show_tray(),
            self.overlay.as_mut().and_then(|o| o.update(event_loop, &self.settings)),
            self.board.as_mut().and_then(|b| b.update(event_loop, &mut self.settings)),
        ];
        event_loop.set_control_flow(next.into_iter().flatten().min().map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(board) = &mut self.board {
            board.close();
        }
        // Windows are to be gone before the event loop is.
        (self.overlay, self.board, self.tray) = (None, None, None);
    }
}

/// Board files opened from the Finder.
#[cfg(target_os = "macos")]
mod finder {
    use std::path::PathBuf;
    use std::sync::Arc;

    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{NSApplication, NSApplicationDelegate};
    use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSURL};

    type Sender = Arc<dyn Fn(Option<PathBuf>) + Send + Sync>;

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Sender]
        #[name = "OverboardDelegate"]
        pub struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl NSApplicationDelegate for Delegate {
            #[unsafe(method(application:openURLs:))]
            fn open(&self, _: &NSApplication, urls: &NSArray<NSURL>) {
                let path = urls.iter().find_map(|url| url.path());
                self.ivars()(path.map(|p| PathBuf::from(p.to_string())));
            }
        }
    );

    /// As long as the value returned lives.
    pub fn receive_files(send: Sender) -> Option<Retained<Delegate>> {
        let main = MainThreadMarker::new()?;
        let delegate = Delegate::alloc(main).set_ivars(send);
        let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
        NSApplication::sharedApplication(main).setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        Some(delegate)
    }
}
