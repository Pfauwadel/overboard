//! Keyboard shortcuts shared by every drawing window: tools, colors, size, undo, selection and clear.

use winit::keyboard::NamedKey;

use super::canvas::Canvas;
use super::settings::{PALETTE, Tool, ToolSettings};
use crate::geom::pt;
use crate::keys::KeyPress;

/// Applies the shortcut for `key`, if any. Returns whether there was one.
pub fn handle(key: &KeyPress, settings: &mut ToolSettings, canvas: &mut Canvas) -> bool {
    let (command, shift) = (key.modifiers.command, key.modifiers.shift);
    let named = key.named();
    let letter = key.character();

    let tool = match letter {
        // Shift+H and Shift+V mirror the selection (V alone is the selection tool).
        _ if command => None,
        Some('v' | 'h') if shift => None,
        Some('p') => Some(Tool::Pen),
        Some('s') => Some(Tool::Highlighter),
        Some('g') => Some(Tool::Eraser),
        Some('t') => Some(Tool::Text),
        Some('l') => Some(Tool::Line),
        Some('f') => Some(Tool::Arrow),
        Some('r') => Some(Tool::Rectangle),
        Some('e') => Some(Tool::Ellipse),
        Some('k') => Some(Tool::Laser),
        Some('o') => Some(Tool::Spotlight),
        Some('v') => Some(Tool::Select),
        _ => None,
    };
    if let Some(tool) = tool {
        settings.tool = tool;
        return true;
    }
    if let Some(digit @ 1..=6) = key.digit()
        && !command
    {
        settings.color = PALETTE[digit - 1];
        return true;
    }

    // Arrow keys move the selection: one pixel, ten with Shift.
    let step = if shift { 10.0 } else { 1.0 };
    let nudge = match named {
        Some(NamedKey::ArrowLeft) => Some(pt(-step, 0.0)),
        Some(NamedKey::ArrowRight) => Some(pt(step, 0.0)),
        Some(NamedKey::ArrowUp) => Some(pt(0.0, -step)),
        Some(NamedKey::ArrowDown) => Some(pt(0.0, step)),
        _ => None,
    };
    if let Some(offset) = nudge {
        if canvas.has_selection() {
            canvas.nudge(offset);
        }
        return canvas.has_selection();
    }

    match (command, letter) {
        (false, Some(c @ ('h' | 'v'))) if shift => canvas.flip(c == 'h'),
        (false, Some('c')) if canvas.can_crop() => canvas.start_crop(),
        (true, Some('z')) if !shift => canvas.undo(),
        (true, Some('y' | 'z')) => canvas.redo(),
        (true, Some('a')) => canvas.select_all(settings),
        (true, Some('c')) => canvas.copy(),
        (true, Some('x')) => canvas.cut(),
        (true, Some('v')) => canvas.paste(settings),
        (true, Some('d')) => canvas.duplicate(settings),
        _ => match named {
            Some(NamedKey::Enter) if canvas.is_cropping() => canvas.end_crop(true),
            // Delete removes the selection if there is one, otherwise everything.
            Some(NamedKey::Delete | NamedKey::Backspace) => {
                if canvas.has_selection() {
                    canvas.delete_selection();
                } else {
                    canvas.clear();
                }
            }
            _ if key.is_plus() => settings.grow(1.0),
            _ if key.is_minus() => settings.grow(-1.0),
            _ => return false,
        },
    }
    true
}
