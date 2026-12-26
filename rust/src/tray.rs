//! The icon in the notification area and its menu: Overboard's only permanent presence.

use tiny_skia::Pixmap;

use crate::distribution::app_info::VERSION;
use crate::geom::{Matrix, Rect, pt};
use crate::input::TOGGLE_LABEL;
use crate::paint::{Color, Painter, Pen, rounded_path, to_rgba};
use crate::preferences::{BACK, FORWARD, NONE};

pub use platform::Tray;

pub const ICON_SIDE: u32 = 32;

/// Draws the icon, as straight RGBA: a dark rounded square crossed by a pen stroke, red while drawing.
pub fn icon(drawing: bool) -> Vec<u8> {
    let mut pixels = Pixmap::new(ICON_SIDE, ICON_SIDE).expect("not empty");
    let mut painter = Painter::new(pixels.as_mut(), Matrix::IDENTITY);
    if let Some(path) = rounded_path(Rect::new(1.0, 1.0, 30.0, 30.0), 7.0) {
        painter.fill(&path, &Matrix::IDENTITY, Color::rgb(0x1e, 0x1e, 0x1e));
    }
    let color = if drawing { Color::rgb(0xff, 0x4d, 0x4d) } else { Color::WHITE };
    painter.line(pt(9.0, 23.0), pt(23.0, 9.0), &Matrix::IDENTITY, Pen::new(color, 5.0));
    to_rgba(&pixels)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Download,
    ToggleDrawing,
    ShowBoard,
    /// Chooses a mouse button for the board, or for drawing.
    Button { board: bool, button: u8 },
    Autostart,
    CheckForUpdates,
    Association,
    Releases,
    Quit,
}

/// What the icon and the menu show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub drawing: bool,
    pub toggle_button: u8,
    pub board_button: u8,
    pub autostart: bool,
    pub check_for_updates: bool,
    /// None where it cannot be chosen.
    pub association: Option<bool>,
    pub shortcut_failed: bool,
    /// A newer version, if one was found.
    pub update: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Entry {
    Item { label: String, command: Command, checked: Option<bool> },
    Menu { label: &'static str, entries: Vec<Entry> },
    Separator,
}

impl State {
    fn tooltip(&self) -> String {
        if self.drawing {
            "Overboard : dessin actif".into()
        } else if self.shortcut_failed {
            format!("Overboard : raccourci {TOGGLE_LABEL} indisponible")
        } else if let Some(version) = &self.update {
            format!("Overboard : version {version} disponible")
        } else {
            "Overboard".into()
        }
    }

    fn entries(&self) -> Vec<Entry> {
        let item = |label: &str, command| Entry::Item { label: label.into(), command, checked: None };
        let check = |label: &str, command, checked| Entry::Item { label: label.into(), command, checked: Some(checked) };
        let buttons = |label, board, chosen| {
            let choices = [(NONE, "Aucun"), (BACK, "Bouton latéral arrière"), (FORWARD, "Bouton latéral avant")];
            let choice = |(button, label)| check(label, Command::Button { board, button }, button == chosen);
            Entry::Menu { label, entries: choices.into_iter().map(choice).collect() }
        };
        let mut entries = Vec::new();
        if let Some(version) = &self.update {
            entries.push(item(&format!("Nouvelle version {version} : télécharger"), Command::Download));
            entries.push(Entry::Separator);
        }
        entries.extend([
            check(&format!("Dessiner sur l'écran ({TOGGLE_LABEL})"), Command::ToggleDrawing, self.drawing),
            item("Tableau blanc", Command::ShowBoard),
            Entry::Separator,
            buttons("Bouton de souris pour dessiner", false, self.toggle_button),
            buttons("Bouton de souris pour le tableau", true, self.board_button),
            check("Lancer au démarrage de la session", Command::Autostart, self.autostart),
            check("Rechercher les mises à jour", Command::CheckForUpdates, self.check_for_updates),
        ]);
        if let Some(registered) = self.association {
            entries.push(check("Ouvrir les fichiers .overboard avec Overboard", Command::Association, registered));
        }
        entries.extend([
            Entry::Separator,
            item(&format!("Overboard {VERSION} : versions sur GitHub"), Command::Releases),
            item("Quitter Overboard", Command::Quit),
        ]);
        entries
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::sync::Arc;

    use ksni::blocking::{Handle, TrayMethods};
    use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
    use ksni::{Icon, MenuItem, ToolTip};

    use super::*;

    struct Service {
        state: State,
        send: Arc<dyn Fn(Command) + Send + Sync>,
    }

    impl Service {
        fn items(&self, entries: Vec<Entry>) -> Vec<MenuItem<Self>> {
            // An underscore would mark the next letter as a shortcut.
            let escape = |label: &str| label.replace('_', "__");
            let to_item = |entry| match entry {
                Entry::Separator => MenuItem::Separator,
                Entry::Menu { label, entries } => {
                    SubMenu { label: escape(label), submenu: self.items(entries), ..Default::default() }.into()
                }
                Entry::Item { label, command, checked } => {
                    let label = escape(&label);
                    let activate = Box::new(move |service: &mut Self| (service.send)(command));
                    match checked {
                        None => StandardItem { label, activate, ..Default::default() }.into(),
                        Some(checked) => CheckmarkItem { label, checked, activate, ..Default::default() }.into(),
                    }
                }
            };
            entries.into_iter().map(to_item).collect()
        }
    }

    impl ksni::Tray for Service {
        fn id(&self) -> String {
            "overboard".into()
        }

        fn title(&self) -> String {
            "Overboard".into()
        }

        fn icon_pixmap(&self) -> Vec<Icon> {
            let mut data = icon(self.state.drawing);
            // Alpha first.
            data.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel.rotate_right(1));
            vec![Icon { width: ICON_SIDE as i32, height: ICON_SIDE as i32, data }]
        }

        fn tool_tip(&self) -> ToolTip {
            ToolTip { title: self.state.tooltip(), ..Default::default() }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            (self.send)(Command::ToggleDrawing);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            self.items(self.state.entries())
        }
    }

    pub struct Tray(Handle<Service>);

    impl Tray {
        /// None where there is no session bus. The desktop may show its icons later, or never.
        pub fn new(state: State, send: impl Fn(Command) + Send + Sync + 'static) -> Option<Tray> {
            let service = Service { state, send: Arc::new(send) };
            service.assume_sni_available(true).spawn().ok().map(Tray)
        }

        pub fn update(&self, state: State) {
            self.0.update(|service| service.state = state);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use super::*;

    pub struct Tray {
        tray: TrayIcon,
        /// What the entries of the menu do, by the number that is their name.
        commands: Arc<Mutex<Vec<Command>>>,
        state: RefCell<State>,
    }

    fn to_icon(drawing: bool) -> Option<Icon> {
        Icon::from_rgba(icon(drawing), ICON_SIDE, ICON_SIDE).ok()
    }

    fn to_items(entries: Vec<Entry>, commands: &mut Vec<Command>) -> Vec<Box<dyn IsMenuItem>> {
        let mut to_item = |entry| -> Box<dyn IsMenuItem> {
            match entry {
                Entry::Separator => Box::new(PredefinedMenuItem::separator()),
                Entry::Menu { label, entries } => {
                    let menu = Submenu::new(label, true);
                    for item in to_items(entries, commands) {
                        let _ = menu.append(&*item);
                    }
                    Box::new(menu)
                }
                Entry::Item { label, command, checked } => {
                    let id = commands.len().to_string();
                    commands.push(command);
                    match checked {
                        None => Box::new(MenuItem::with_id(id, label, true, None)),
                        Some(checked) => Box::new(CheckMenuItem::with_id(id, label, true, checked, None)),
                    }
                }
            }
        };
        entries.into_iter().map(&mut to_item).collect()
    }

    fn to_menu(state: &State, commands: &mut Vec<Command>) -> Box<Menu> {
        commands.clear();
        let menu = Menu::new();
        for item in to_items(state.entries(), commands) {
            let _ = menu.append(&*item);
        }
        Box::new(menu)
    }

    impl Tray {
        pub fn new(state: State, send: impl Fn(Command) + Send + Sync + 'static) -> Option<Tray> {
            let send = Arc::new(send);
            let mut commands = Vec::new();
            let menu = to_menu(&state, &mut commands);
            let commands = Arc::new(Mutex::new(commands));
            let (chosen, on_menu) = (commands.clone(), send.clone());
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                let number = event.id.0.parse::<usize>().ok();
                let command = number.and_then(|n| chosen.lock().ok()?.get(n).copied());
                if let Some(command) = command {
                    on_menu(command);
                }
            })));
            TrayIconEvent::set_event_handler(Some(move |event| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event
                    && cfg!(windows)
                {
                    send(Command::ToggleDrawing);
                }
            }));
            let tray = TrayIconBuilder::new()
                .with_icon(to_icon(state.drawing)?)
                .with_tooltip(state.tooltip())
                .with_menu(menu)
                // As usual on each system.
                .with_menu_on_left_click(cfg!(target_os = "macos"))
                .build()
                .ok()?;
            Some(Tray { tray, commands, state: RefCell::new(state) })
        }

        pub fn update(&self, state: State) {
            // Always: the system checks and unchecks the entries clicked by itself.
            if let Ok(mut commands) = self.commands.lock() {
                self.tray.set_menu(Some(to_menu(&state, &mut commands)));
            }
            let _ = self.tray.set_tooltip(Some(state.tooltip()));
            if self.state.replace(state.clone()).drawing != state.drawing {
                let _ = self.tray.set_icon(to_icon(state.drawing));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(entries: &[Entry]) -> Vec<Command> {
        let mut found = Vec::new();
        for entry in entries {
            match entry {
                Entry::Item { command, checked: Some(true), .. } => found.push(*command),
                Entry::Menu { entries, .. } => found.extend(checked(entries)),
                _ => {}
            }
        }
        found
    }

    #[test]
    fn the_menu_shows_the_state() {
        let state = State { toggle_button: FORWARD, board_button: BACK, association: Some(true), ..State::default() };
        let buttons = [Command::Button { board: false, button: FORWARD }, Command::Button { board: true, button: BACK }];
        assert_eq!(checked(&state.entries()), [buttons[0], buttons[1], Command::Association]);
        assert_eq!(state.tooltip(), "Overboard");

        let state = State { update: Some("9.0.0".into()), drawing: true, ..State::default() };
        assert!(matches!(&state.entries()[0], Entry::Item { command: Command::Download, .. }));
        assert_eq!(state.tooltip(), "Overboard : dessin actif");
    }
}
