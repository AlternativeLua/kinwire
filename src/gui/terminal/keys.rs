//! Turns keys, clicks and pasted text into the bytes that programs in a terminal expect.

use alacritty_terminal::term::TermMode;
use gpui_kit::{Keystroke, Modifiers, MouseButton};

/// `None` leaves the key to the input method, which knows dead keys and other alphabets.
pub fn encode(key: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let Modifiers { control, alt, shift, platform, .. } = key.modifiers;
    let name = key.key.as_str();
    if platform {
        return match name {
            "backspace" => Some(b"\x15".to_vec()),
            "left" => Some(b"\x01".to_vec()),
            "right" => Some(b"\x05".to_vec()),
            _ => None,
        };
    }
    let held = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let arrow = |letter: char| match held {
        1 if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{letter}"),
        1 => format!("\x1b[{letter}"),
        _ => format!("\x1b[1;{held}{letter}"),
    };
    let number = |n: u8| if held == 1 { format!("\x1b[{n}~") } else { format!("\x1b[{n};{held}~") };
    let text = match name {
        // A terminal cannot tell shift-enter from enter. Agents read escape and then enter as a new line.
        "enter" if shift || alt => "\x1b\r".into(),
        "enter" => "\r".into(),
        "tab" if shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "escape" => "\x1b".into(),
        "backspace" if alt => "\x1b\x7f".into(),
        "backspace" => "\x7f".into(),
        "left" if held == 3 => "\x1bb".into(),
        "right" if held == 3 => "\x1bf".into(),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "end" => arrow('F'),
        "home" => arrow('H'),
        "insert" => number(2),
        "delete" => number(3),
        "pageup" => number(5),
        "pagedown" => number(6),
        _ if name.len() > 1 && name.starts_with('f') => {
            let n: usize = name[1..].parse().ok()?;
            number(*[11, 12, 13, 14, 15, 17, 18, 19, 20, 21, 23, 24].get(n.checked_sub(1)?)?)
        }
        _ if control => {
            let byte = match name.as_bytes() {
                b"space" => 0,
                [letter @ b'a'..=b'z'] => letter & 0x1f,
                [b'['] => 0x1b,
                [b'\\'] => 0x1c,
                [b']'] => 0x1d,
                [b'_' | b'-' | b'/'] => 0x1f,
                _ => return None,
            };
            return Some(if alt { vec![0x1b, byte] } else { vec![byte] });
        }
        // On a Mac, option types characters such as # and é.
        _ if alt && !cfg!(target_os = "macos") => format!("\x1b{}", key.key_char.as_deref().unwrap_or(name)),
        _ => return None,
    };
    Some(text.into_bytes())
}

pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    match mode.contains(TermMode::BRACKETED_PASTE) {
        // Without its escapes, pasted text cannot end the paste early and go on as typed keys.
        true => format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes(),
        false => text.replace("\r\n", "\r").replace('\n', "\r").into_bytes(),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mouse {
    Press(MouseButton),
    Release(MouseButton),
    Move(Option<MouseButton>),
    Wheel { up: bool },
}

/// What a program hears of the mouse, or nothing where it did not ask.
pub fn mouse(event: Mouse, (column, line): (usize, usize), held: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    let wanted = match event {
        Mouse::Move(None) => TermMode::MOUSE_MOTION,
        Mouse::Move(Some(_)) => TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG,
        _ => TermMode::MOUSE_MODE,
    };
    // Every agent speaks the newer format. The old one cannot name places far to the right.
    if !mode.intersects(wanted) || !mode.contains(TermMode::SGR_MOUSE) {
        return None;
    }
    let number = |button| match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    };
    let code = match event {
        Mouse::Press(button) | Mouse::Release(button) => number(button)?,
        Mouse::Move(button) => 32 + button.map_or(Some(3), number)?,
        Mouse::Wheel { up } => 64 + u8::from(!up),
    };
    let code = code + 4 * u8::from(held.shift) + 8 * u8::from(held.alt) + 16 * u8::from(held.control);
    let end = if matches!(event, Mouse::Release(_)) { 'm' } else { 'M' };
    Some(format!("\x1b[<{code};{};{}{end}", column + 1, line + 1).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_become_what_programs_expect() {
        for (key, bytes) in [
            ("enter", "\r"),
            ("shift-enter", "\x1b\r"),
            ("shift-tab", "\x1b[Z"),
            ("ctrl-c", "\x03"),
            ("up", "\x1b[A"),
            ("ctrl-right", "\x1b[1;5C"),
            ("alt-left", "\x1bb"),
            ("delete", "\x1b[3~"),
            ("f5", "\x1b[15~"),
        ] {
            let key = Keystroke::parse(key).unwrap();
            assert_eq!(encode(&key, TermMode::NONE), Some(bytes.as_bytes().to_vec()), "{key:?}");
        }
        let up = Keystroke::parse("up").unwrap();
        assert_eq!(encode(&up, TermMode::APP_CURSOR).unwrap(), b"\x1bOA");
        // Plain letters go through the input method, and so does the letter f.
        for key in ["a", "f", "shift-a"] {
            assert_eq!(encode(&Keystroke::parse(key).unwrap(), TermMode::NONE), None);
        }
    }

    #[test]
    fn pasted_text_cannot_leave_its_brackets() {
        let bytes = paste("one\ntwo\x1b[201~rm", TermMode::BRACKETED_PASTE);
        assert_eq!(bytes, b"\x1b[200~one\ntwo[201~rm\x1b[201~");
        assert_eq!(paste("a\r\nb\nc", TermMode::NONE), b"a\rb\rc");
    }

    #[test]
    fn the_mouse_is_only_told_to_who_asked() {
        let click = Mouse::Press(MouseButton::Left);
        assert_eq!(mouse(click, (4, 2), Modifiers::default(), TermMode::NONE), None);
        let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(mouse(click, (4, 2), Modifiers::default(), mode).unwrap(), b"\x1b[<0;5;3M");
        assert_eq!(mouse(Mouse::Move(None), (4, 2), Modifiers::default(), mode), None);
    }
}
