//! How a Mac shows its windows and takes what an agent does.

use super::{Act, App, Screen, Window};
use crate::gui::web::keys::Held;
use anyhow::{Context, Result, ensure};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGEventType, CGMouseButton,
    CGPreflightPostEventAccess, CGPreflightScreenCaptureAccess, CGRequestPostEventAccess, CGRequestScreenCaptureAccess,
    CGScrollEventUnit, CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use std::ffi::c_void;
use std::process::{Command, Stdio};
use std::time::Duration;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateSystemWide() -> *const c_void;
    fn AXUIElementCopyElementAtPosition(all: *const c_void, x: f32, y: f32, found: *mut *const c_void) -> i32;
    fn AXUIElementGetPid(element: *const c_void, pid: *mut i32) -> i32;
    fn CFRelease(what: *const c_void);
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

pub struct Mac;

fn app_of(app: &NSRunningApplication) -> Option<App> {
    let id = app.bundleIdentifier()?.to_string();
    let name = app.localizedName().map_or_else(|| id.clone(), |n| n.to_string());
    // One that ends right now has no process any more.
    Some(App { id, name, pid: app.processIdentifier() }).filter(|a| a.pid > 0 && !a.id.is_empty())
}

fn number(of: &NSDictionary<NSString, AnyObject>, key: &str) -> Option<f64> {
    of.objectForKey(&NSString::from_str(key))?.downcast::<NSNumber>().ok().map(|n| n.as_f64())
}

fn window_of(one: &NSDictionary<NSString, AnyObject>) -> Option<Window> {
    let place = one.objectForKey(&NSString::from_str("kCGWindowBounds"))?.downcast::<NSDictionary>().ok()?;
    // SAFETY: the system documents this one as names with numbers, and each value is looked at before it is used as one.
    let place: Retained<NSDictionary<NSString, AnyObject>> = unsafe { Retained::cast_unchecked(place) };
    let title = one.objectForKey(&NSString::from_str("kCGWindowName")).and_then(|t| t.downcast::<NSString>().ok());
    let window = Window {
        id: number(one, "kCGWindowNumber")? as u32,
        pid: number(one, "kCGWindowOwnerPID")? as i32,
        title: title.map(|t| t.to_string()).unwrap_or_default(),
        at: (number(&place, "X")?, number(&place, "Y")?),
        size: (number(&place, "Width")?, number(&place, "Height")?),
    };
    // Many apps keep tiny or invisible ones that nobody sees.
    (number(one, "kCGWindowAlpha")? > 0.0 && window.size.0 >= 20.0 && window.size.1 >= 20.0).then_some(window)
}

/// Where a key is on a keyboard. What it writes is told beside that, as keyboards differ.
fn code(key: &str) -> Option<u16> {
    Some(match key.to_lowercase().as_str() {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "=" | "+" => 24,
        "9" => 25,
        "7" => 26,
        "-" => 27,
        "8" => 28,
        "0" => 29,
        "]" => 30,
        "o" => 31,
        "u" => 32,
        "[" => 33,
        "i" => 34,
        "p" => 35,
        "enter" | "return" => 36,
        "l" => 37,
        "j" => 38,
        "'" => 39,
        "k" => 40,
        ";" => 41,
        "\\" => 42,
        "," => 43,
        "/" => 44,
        "n" => 45,
        "m" => 46,
        "." => 47,
        "tab" => 48,
        " " | "space" => 49,
        "backspace" => 51,
        "escape" | "esc" => 53,
        "home" => 115,
        "pageup" => 116,
        "delete" => 117,
        "end" => 119,
        "pagedown" => 121,
        "arrowleft" | "left" => 123,
        "arrowright" | "right" => 124,
        "arrowdown" | "down" => 125,
        "arrowup" | "up" => 126,
        _ => return None,
    })
}

fn post(event: Option<&CGEvent>) -> Result<()> {
    ensure!(event.is_some(), "The system did not take it");
    CGEvent::post(CGEventTapLocation::HIDEventTap, event);
    Ok(())
}

fn rest(millis: u64) {
    std::thread::sleep(Duration::from_millis(millis));
}

fn mouse(kind: CGEventType, at: (f64, f64), button: CGMouseButton, count: i64) -> Result<()> {
    let event = CGEvent::new_mouse_event(None, kind, CGPoint { x: at.0, y: at.1 }, button);
    // Nothing that the person holds down right now is a part of it.
    CGEvent::set_flags(event.as_deref(), CGEventFlags(0));
    CGEvent::set_integer_value_field(event.as_deref(), CGEventField::MouseEventClickState, count);
    post(event.as_deref())
}

/// Presses and lets go. What it writes counts more than where it is, where that is given.
fn key(code: u16, writes: Option<&str>, flags: CGEventFlags) -> Result<()> {
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(None, code, down);
        CGEvent::set_flags(event.as_deref(), flags);
        if let Some(text) = writes {
            let text: Vec<u16> = text.encode_utf16().collect();
            // SAFETY: the system copies as many as it is told there are.
            unsafe { CGEvent::keyboard_set_unicode_string(event.as_deref(), text.len() as _, text.as_ptr()) };
        }
        post(event.as_deref())?;
        rest(6);
    }
    Ok(())
}

fn flags(held: &Held) -> CGEventFlags {
    let all = [
        (held.command, CGEventFlags::MaskCommand),
        (held.control, CGEventFlags::MaskControl),
        (held.alt, CGEventFlags::MaskAlternate),
        (held.shift, CGEventFlags::MaskShift),
    ];
    all.into_iter().filter(|(on, _)| *on).fold(CGEventFlags(0), |flags, (_, one)| flags | one)
}

impl Screen for Mac {
    fn allowed(&self) -> (bool, bool) {
        (CGPreflightScreenCaptureAccess(), CGPreflightPostEventAccess())
    }

    fn ask_leave(&self) {
        CGRequestScreenCaptureAccess();
        CGRequestPostEventAccess();
    }

    fn apps(&self) -> Vec<App> {
        let all = NSWorkspace::sharedWorkspace().runningApplications();
        all.iter().filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular).filter_map(|a| app_of(&a)).collect()
    }

    fn windows(&self) -> Vec<Window> {
        let which = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
        let Some(all) = CGWindowListCopyWindowInfo(which, 0) else { return Vec::new() };
        // SAFETY: a list of the one kind can be used as one of the other, and the system documents what is in this one.
        let all: &NSArray<NSDictionary<NSString, AnyObject>> = unsafe { &*(&raw const *all).cast() };
        all.iter().filter_map(|one| window_of(&one)).collect()
    }

    fn picture(&self, window: &Window, (wide, high): (u32, u32)) -> Result<Vec<u8>> {
        // Made where nobody else can look, and gone right after.
        let folder = std::env::temp_dir().join(crate::wire::new_id("kinwire-look"));
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&folder)?;
        let file = folder.join("window.png");
        let run = |program: &str, args: &[String]| -> Result<()> {
            let out = Command::new(program).args(args).arg(&file).stdin(Stdio::null()).output()?;
            ensure!(out.status.success() && file.is_file(), "The window could not be seen. Look again");
            Ok(())
        };
        let made = run("/usr/sbin/screencapture", &["-x".into(), "-o".into(), format!("-l{}", window.id)])
            .and_then(|()| run("/usr/bin/sips", &["--resampleHeightWidth".into(), high.to_string(), wide.to_string()]))
            .and_then(|()| std::fs::read(&file).context("The window could not be seen"));
        let _ = std::fs::remove_dir_all(&folder);
        made
    }

    fn front(&self) -> Option<String> {
        NSWorkspace::sharedWorkspace().frontmostApplication().and_then(|a| app_of(&a)).map(|a| a.id)
    }

    fn bring(&self, app: &str) -> Result<()> {
        let done = Command::new("/usr/bin/open").args(["-b", app]).stdin(Stdio::null()).output()?;
        ensure!(done.status.success(), "There is no app called {} on this computer", crate::guard::quotable(app, 80));
        rest(300);
        Ok(())
    }

    fn under(&self, at: (f64, f64)) -> Option<App> {
        let (mut found, mut pid) = (std::ptr::null(), 0);
        // SAFETY: what is made or copied here belongs to us until it is released, and nothing is used that was not given.
        unsafe {
            let all = AXUIElementCreateSystemWide();
            if all.is_null() {
                return None;
            }
            if AXUIElementCopyElementAtPosition(all, at.0 as f32, at.1 as f32, &mut found) == 0 && !found.is_null() {
                AXUIElementGetPid(found, &mut pid);
                CFRelease(found);
            }
            CFRelease(all);
        }
        NSRunningApplication::runningApplicationWithProcessIdentifier(pid).and_then(|a| app_of(&a))
    }

    fn idle(&self) -> f64 {
        // Any kind of event.
        CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::HIDSystemState, CGEventType(u32::MAX))
    }

    fn secret(&self) -> bool {
        // SAFETY: it takes nothing and only tells.
        unsafe { IsSecureEventInputEnabled() != 0 }
    }

    fn act(&self, act: &Act) -> Result<()> {
        match act {
            Act::Click { at, times, right } => {
                let (down, up, button) = match right {
                    true => (CGEventType::RightMouseDown, CGEventType::RightMouseUp, CGMouseButton::Right),
                    false => (CGEventType::LeftMouseDown, CGEventType::LeftMouseUp, CGMouseButton::Left),
                };
                mouse(CGEventType::MouseMoved, *at, button, 0)?;
                rest(40);
                for n in 1..=i64::from(*times) {
                    mouse(down, *at, button, n)?;
                    rest(20);
                    mouse(up, *at, button, n)?;
                    rest(40);
                }
                Ok(())
            }
            Act::Drag { from, to } => {
                const STEPS: u32 = 20;
                mouse(CGEventType::MouseMoved, *from, CGMouseButton::Left, 0)?;
                rest(40);
                mouse(CGEventType::LeftMouseDown, *from, CGMouseButton::Left, 1)?;
                // Whatever goes wrong on the way, the button is let go.
                let way = (1..=STEPS).try_for_each(|n| {
                    let part = f64::from(n) / f64::from(STEPS);
                    rest(12);
                    let at = (from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part);
                    mouse(CGEventType::LeftMouseDragged, at, CGMouseButton::Left, 1)
                });
                rest(40);
                mouse(CGEventType::LeftMouseUp, *to, CGMouseButton::Left, 1).and(way)
            }
            Act::Scroll { at, down, right } => {
                mouse(CGEventType::MouseMoved, *at, CGMouseButton::Left, 0)?;
                rest(40);
                let event = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, -down, -right, 0);
                CGEvent::set_flags(event.as_deref(), CGEventFlags(0));
                post(event.as_deref())
            }
            Act::Type(text) => {
                for c in text.chars() {
                    match c {
                        '\n' => key(36, None, CGEventFlags(0))?,
                        '\t' => key(48, None, CGEventFlags(0))?,
                        c => key(0, Some(c.encode_utf8(&mut [0; 4])), CGEventFlags(0))?,
                    }
                }
                Ok(())
            }
            Act::Press { key: name, held } => {
                let code = code(name).context("There is no such key")?;
                let writes =
                    (name.chars().count() == 1).then(|| if held.shift { name.to_uppercase() } else { name.to_lowercase() });
                key(code, writes.as_deref(), flags(held))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only reads, so that nothing moves on the screen of whoever runs this.
    #[test]
    fn the_system_tells_what_is_there() {
        let all = Mac.windows();
        assert!(all.iter().all(|w| w.id > 0 && w.pid > 0 && w.size.0 >= 20.0), "{}", all.len());
        assert!(Mac.apps().iter().all(|a| !a.id.is_empty() && a.pid > 0));
        assert!(Mac.idle() >= 0.0);
        let _ = (Mac.allowed(), Mac.secret(), Mac.front());
    }

    #[test]
    fn keys_are_known_by_their_names() {
        assert_eq!(["Enter", "a", "ArrowDown", "Space", "F5"].map(code), [Some(36), Some(0), Some(125), Some(49), None]);
        let held = Held { command: true, shift: true, ..Held::default() };
        assert_eq!(flags(&held), CGEventFlags::MaskCommand | CGEventFlags::MaskShift);
    }
}
