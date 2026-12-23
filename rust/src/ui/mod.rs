//! What is shown over the drawing: tool palette, help, questions.

pub mod dialog;
pub mod hud;
pub mod icon;
pub mod toolbar;
pub mod view;

use crate::ink::canvas::Canvas;
use crate::ink::settings::{Tool, ToolSettings};
use crate::paint::Color;

const PANEL: Color = Color::argb(240, 24, 24, 27);
const FOREGROUND: Color = Color::rgb(0xe4, 0xe4, 0xe7);
const HOVER: Color = Color::argb(36, 255, 255, 255);
const ACCENT: Color = Color::rgb(0x25, 0x63, 0xeb);

/// What a button asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Tool(Tool),
    Color(Color),
    Smaller,
    Larger,
    Undo,
    Redo,
    Clear,
    /// Leaves drawing mode.
    Close,
    SendToBoard,
    OpenBoard,
    NewBoard,
    Open,
    Save,
    SaveAs,
    ShowAll,
    Export,
    ToggleDark,
    ToggleGrid,
    /// The answer to a question.
    Answer(dialog::Answer),
}

/// Does what any drawing window can do by itself. Gives back the rest.
pub fn apply(action: Action, settings: &mut ToolSettings, canvas: &mut Canvas) -> Option<Action> {
    match action {
        Action::Tool(tool) => settings.tool = tool,
        Action::Color(color) => settings.color = color,
        Action::Smaller => settings.grow(-1.0),
        Action::Larger => settings.grow(1.0),
        Action::Undo => canvas.undo(),
        Action::Redo => canvas.redo(),
        Action::Clear => canvas.clear(),
        other => return Some(other),
    }
    None
}
