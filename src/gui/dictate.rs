//! Writing by speaking, with what the system has for that. It writes where the cursor is, and the sound goes nowhere but where the
//! person allowed the system to send it.

/// Whether the system has something to begin it with.
pub const THERE: bool = cfg!(target_os = "macos");

/// Begins it, as “Start Dictation” in an Edit menu does. Returns whether the system took it.
#[cfg(target_os = "macos")]
pub fn begin() -> bool {
    use objc2::{MainThreadMarker, sel};
    let Some(main) = MainThreadMarker::new() else { return false };
    let app = objc2_app_kit::NSApplication::sharedApplication(main);
    // SAFETY: the system has this action since 10.8, and it takes no target and no sender.
    unsafe { app.sendAction_to_from(sel!(startDictation:), None, None) }
}

#[cfg(not(target_os = "macos"))]
pub fn begin() -> bool {
    false
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use objc2::{ClassType as _, sel};

    #[test]
    fn the_system_knows_the_action() {
        assert!(objc2_app_kit::NSApplication::class().instance_method(sel!(startDictation:)).is_some());
    }
}
