//! Keys as the browser takes them.

use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Held {
    pub alt: bool,
    pub control: bool,
    pub command: bool,
    pub shift: bool,
}

impl Held {
    pub fn bits(self) -> u8 {
        u8::from(self.alt) | u8::from(self.control) << 1 | u8::from(self.command) << 2 | u8::from(self.shift) << 3
    }
}

/// Its name there, and the number it has since there are keyboards. Known by the names of the toolkit and those of the web.
fn named(key: &str) -> Option<(&'static str, u32)> {
    Some(match key.to_lowercase().as_str() {
        "enter" | "return" => ("Enter", 13),
        "tab" => ("Tab", 9),
        "escape" | "esc" => ("Escape", 27),
        "backspace" => ("Backspace", 8),
        "delete" => ("Delete", 46),
        "up" | "arrowup" => ("ArrowUp", 38),
        "down" | "arrowdown" => ("ArrowDown", 40),
        "left" | "arrowleft" => ("ArrowLeft", 37),
        "right" | "arrowright" => ("ArrowRight", 39),
        "home" => ("Home", 36),
        "end" => ("End", 35),
        "pageup" => ("PageUp", 33),
        "pagedown" => ("PageDown", 34),
        _ => return None,
    })
}

/// What a Mac does with some of them in a text, which the browser leaves to whoever sends the keys.
fn edits(key: &str, held: Held) -> Option<&'static str> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let way = (held.command, held.alt, held.shift);
    Some(match (key.to_lowercase().as_str(), way) {
        ("a", (true, false, false)) => "selectAll",
        ("z", (true, false, false)) => "undo",
        ("z", (true, false, true)) => "redo",
        ("left" | "arrowleft", (true, false, false)) => "moveToBeginningOfLine",
        ("left" | "arrowleft", (true, false, true)) => "moveToBeginningOfLineAndModifySelection",
        ("left" | "arrowleft", (false, true, false)) => "moveWordLeft",
        ("left" | "arrowleft", (false, true, true)) => "moveWordLeftAndModifySelection",
        ("right" | "arrowright", (true, false, false)) => "moveToEndOfLine",
        ("right" | "arrowright", (true, false, true)) => "moveToEndOfLineAndModifySelection",
        ("right" | "arrowright", (false, true, false)) => "moveWordRight",
        ("right" | "arrowright", (false, true, true)) => "moveWordRightAndModifySelection",
        ("backspace", (true, false, false)) => "deleteToBeginningOfLine",
        ("backspace", (false, true, false)) => "deleteWordBackward",
        _ => return None,
    })
}

/// The key going down and coming up again. `typed` is the letter that comes of it, if one does.
pub fn strokes(key: &str, typed: Option<&str>, held: Held) -> Option<[Value; 2]> {
    let letter = key.chars().next().filter(|_| key.chars().count() == 1);
    let (name, code, number, text) = match (named(key), letter) {
        (Some((name, number)), _) => (name.to_string(), name.to_string(), number, (name == "Enter").then(|| "\r".to_string())),
        (_, letter) => {
            let space = key.eq_ignore_ascii_case("space") || letter == Some(' ');
            let letter = if space { ' ' } else { letter? };
            let free = !held.control && !held.command;
            let text = typed
                .map(String::from)
                .or_else(|| Some(if held.shift { letter.to_uppercase().to_string() } else { letter.into() }));
            let code = match letter {
                ' ' => "Space".into(),
                'a'..='z' | 'A'..='Z' => format!("Key{}", letter.to_ascii_uppercase()),
                '0'..='9' => format!("Digit{letter}"),
                _ => String::new(),
            };
            let number = if letter.is_ascii_alphanumeric() || letter == ' ' { letter.to_ascii_uppercase() as u32 } else { 0 };
            (text.clone().unwrap_or_default(), code, number, text.filter(|_| free))
        }
    };
    let one = |kind: &str| {
        json!({ "type": kind, "key": name, "code": code, "windowsVirtualKeyCode": number, "nativeVirtualKeyCode": number,
            "modifiers": held.bits() })
    };
    let mut down = one(if text.is_some() { "keyDown" } else { "rawKeyDown" });
    if let Some(text) = text {
        down["text"] = text.into();
    }
    if let Some(edit) = edits(key, held) {
        down["commands"] = json!([edit]);
    }
    Some([down, one("keyUp")])
}

/// `Control+Shift+a` as its parts. `Mod` is the key that commands are held with on this system.
pub fn parse(text: &str) -> Option<(String, Held)> {
    let (held_words, key) = match text.strip_suffix('+') {
        // The plus itself.
        Some(rest) => (rest.strip_suffix('+').unwrap_or(rest), "+"),
        None => text.rsplit_once('+').unwrap_or(("", text)),
    };
    let mut held = Held::default();
    for word in held_words.split('+').filter(|w| !w.is_empty()) {
        match word.to_lowercase().as_str() {
            "alt" | "option" => held.alt = true,
            "control" | "ctrl" => held.control = true,
            "meta" | "cmd" | "command" => held.command = true,
            "shift" => held.shift = true,
            "mod" if cfg!(target_os = "macos") => held.command = true,
            "mod" => held.control = true,
            _ => return None,
        }
    }
    (!key.is_empty()).then(|| (key.to_string(), held))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_named_as_the_web_does() {
        let [down, up] = strokes("enter", None, Held::default()).unwrap();
        assert_eq!((&down["key"], &down["text"], &up["type"]), (&json!("Enter"), &json!("\r"), &json!("keyUp")));
        let [down, _] = strokes("a", Some("ä"), Held::default()).unwrap();
        assert_eq!((&down["key"], &down["code"], &down["text"]), (&json!("ä"), &json!("KeyA"), &json!("ä")));
        // With a key held, no letter is written.
        let [down, _] = strokes("k", None, Held { control: true, ..Held::default() }).unwrap();
        assert!(down["text"].is_null() && down["modifiers"] == 2);
        assert!(strokes("nonsense", None, Held::default()).is_none());
        assert_eq!(parse("Control+Shift+a"), Some(("a".into(), Held { control: true, shift: true, ..Held::default() })));
        assert_eq!(parse("+").unwrap().0, "+");
        assert_eq!(parse("Control++"), Some(("+".into(), Held { control: true, ..Held::default() })));
        assert!(parse("Hyper+a").is_none());
    }
}
