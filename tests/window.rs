//! The real window, drawn without showing it. The content is made up, and so is the agent that runs in it.
//!
//! The system wants windows on the main thread, where the usual tests never are. So they run here, one after the other:
//! `cargo test --features gui-preview --test window -- grey` runs those with that word in their name.

use kinwire::gui::preview::Preview;

fn window() -> Preview {
    Preview::new(1180.0, 760.0, false, false, false).unwrap()
}

fn go(window: &mut Preview, steps: &[&str]) {
    for step in steps {
        window.step(step).unwrap_or_else(|error| panic!("{step}: {error:#}"));
    }
}

const PAGES: [&str; 6] = ["Overview", "Issues", "Tests", "Messages", "Usage", "Settings"];

fn everything_is_grey() {
    for light in [false, true] {
        let mut window = Preview::new(1180.0, 760.0, light, false, false).unwrap();
        for page in PAGES {
            go(&mut window, &[&format!("click:page-{page}")]);
            assert_eq!(window.colour().unwrap(), 0, "{page}, light {light}");
        }
        go(&mut window, &["click:page-Overview", "click:agent-api@studio"]);
        assert_eq!(window.colour().unwrap(), 0, "a dialog, light {light}");
        go(&mut window, &["press:escape", "click:new-session", "click:start", "wait:inverse"]);
        assert_eq!(window.colour().unwrap(), 0, "a session, light {light}");
    }
}

fn a_session_keeps_its_colours_only_when_asked() {
    let mut window = Preview::new(1180.0, 760.0, false, true, false).unwrap();
    assert_eq!(window.colour().unwrap(), 0);
    go(&mut window, &["click:new-session", "click:start", "wait:inverse"]);
    assert!(window.colour().unwrap() > 60);
}

#[track_caller]
fn has(window: &mut Preview, words: &str) {
    let state = window.state();
    assert!(state.contains(words), "{words:?} is not in:\n{state}");
}

fn a_session_starts_with_its_first_message_and_can_be_started_again() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:open Hide the lag"]);
    // Its name is what the agent calls its work.
    has(&mut window, "place: session 1");
    has(&mut window, "sessions: 1 \"Hiding lag behind prediction\" None");
    // Escape and letters are for the agent, and not for the window.
    go(&mut window, &["type:jkq?", "press:enter", "wait:you said: jkq?"]);
    go(&mut window, &["press:cmd-w"]);
    has(&mut window, "front: close 1?");
    go(&mut window, &["press:escape"]);
    has(&mut window, "front: None");
    go(&mut window, &["type:stop", "press:enter", "wait:you said: stop"]);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !window.state().contains("It stopped with an error") {
        assert!(std::time::Instant::now() < until, "{}", window.state());
        window.settle().unwrap();
    }
    // Again, but nobody wants the first message done twice.
    go(&mut window, &["press:enter", "wait:> open"]);
    assert!(!window.session_text().contains("Hide the lag"), "{}", window.session_text());
    has(&mut window, "place: session 2");
    go(&mut window, &["press:cmd-w", "click:end"]);
    has(&mut window, "place: Overview");
    assert!(window.state().ends_with("sessions: "), "{}", window.state());
}

fn a_message_that_was_begun_is_not_lost() {
    let mut window = window();
    go(&mut window, &["click:new-session", "type:Half a thought", "press:escape", "click:new-session"]);
    has(&mut window, "start a session: \"Half a thought\"");

    let mut window = self::window();
    go(&mut window, &["click:page-Messages", "click:letter-58", "click:reply", "type:Merge it", "press:escape"]);
    // Quitting says so first.
    go(&mut window, &["press:cmd-q"]);
    has(&mut window, "is not sent. Quit again to leave without it");
}

fn quitting_asks_while_a_session_runs() {
    let mut window = window();
    go(&mut window, &["click:new-session", "click:start", "wait:inverse", "press:cmd-q"]);
    has(&mut window, "front: quit?");
    go(&mut window, &["click:no"]);
    has(&mut window, "front: None");
    has(&mut window, "place: session 1");
}

fn messages_are_read_and_answered() {
    let mut window = window();
    go(&mut window, &["click:page-Messages", "click:letter-58"]);
    has(&mut window, "Shall I merge it");
    go(&mut window, &["click:reply", "press:enter"]);
    has(&mut window, "Write something first");
    go(&mut window, &["type:Merge it", "press:enter"]);
    has(&mut window, "front: None");
    has(&mut window, "The answer: delivered");
}

fn computers_are_paired_and_forms_say_what_is_wrong() {
    let mut window = window();
    go(&mut window, &["click:add-computer", "click:option-0"]);
    has(&mut window, "k7f2-9qxm-4wtr");
    go(&mut window, &["press:escape", "click:add-computer", "click:option-2", "press:enter"]);
    has(&mut window, "This cannot be empty");
    go(&mut window, &["type:k7f2-9qxm-4wtr", "press:enter"]);
    has(&mut window, "no computer answers to that code");
}

fn settings_change_where_they_stand() {
    // High enough for all of them, as only what is in sight can be clicked.
    let mut window = Preview::new(1180.0, 2200.0, false, false, false).unwrap();
    go(&mut window, &["press:cmd-,", "click:set-Level", "click:Lead"]);
    has(&mut window, "New sessions here start as lead");
    go(&mut window, &["click:set-Person", "type:!", "press:enter"]);
    has(&mut window, "Use letters, digits");
    go(&mut window, &["press:escape", "click:set-KeepDays", "click:1 day"]);
    // What deletes something asks first.
    has(&mut window, "Older ones are deleted from this computer now");
}

fn everything_can_be_done_with_the_keyboard() {
    let mut window = window();
    // Down to the first agent, open it, and choose the second thing there.
    go(&mut window, &["press:down", "press:enter"]);
    has(&mut window, "Agent { address: \"api@studio\"");
    go(&mut window, &["press:down", "press:enter"]);
    has(&mut window, "Write { to: \"api@studio\"");
    // What is typed there is text, also where a page has keys of its own.
    go(&mut window, &["type:jmq", "press:escape", "press:cmd-5"]);
    has(&mut window, "place: Usage\nfront: None");
    // Typing into nothing does nothing.
    for page in ["press:cmd-1", "press:cmd-4"] {
        go(&mut window, &[page, "type:amndrvfq", "press:a", "press:m", "press:d", "press:n", "press:q"]);
        has(&mut window, "front: None");
    }
}

fn nothing_there_and_little_room_are_fine() {
    let mut window = Preview::new(820.0, 520.0, false, false, true).unwrap();
    for page in PAGES {
        go(&mut window, &[&format!("click:page-{page}")]);
    }
    // Without a project there is nothing to start in yet, so enter does nothing.
    go(&mut window, &["click:page-Overview", "click:first-session", "type:Hello", "press:enter"]);
    has(&mut window, "start a session: \"Hello\"");
}

fn main() {
    let tests: &[(&str, fn())] = &[
        ("everything_is_grey", everything_is_grey),
        ("a_session_keeps_its_colours_only_when_asked", a_session_keeps_its_colours_only_when_asked),
        (
            "a_session_starts_with_its_first_message_and_can_be_started_again",
            a_session_starts_with_its_first_message_and_can_be_started_again,
        ),
        ("a_message_that_was_begun_is_not_lost", a_message_that_was_begun_is_not_lost),
        ("quitting_asks_while_a_session_runs", quitting_asks_while_a_session_runs),
        ("messages_are_read_and_answered", messages_are_read_and_answered),
        ("computers_are_paired_and_forms_say_what_is_wrong", computers_are_paired_and_forms_say_what_is_wrong),
        ("settings_change_where_they_stand", settings_change_where_they_stand),
        ("everything_can_be_done_with_the_keyboard", everything_can_be_done_with_the_keyboard),
        ("nothing_there_and_little_room_are_fine", nothing_there_and_little_room_are_fine),
    ];
    let wanted: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
    let mut failed = 0;
    for (name, test) in tests.iter().filter(|(name, _)| wanted.is_empty() || wanted.iter().any(|w| name.contains(w.as_str()))) {
        let passed = std::panic::catch_unwind(test).is_ok();
        println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
        failed += usize::from(!passed);
    }
    assert!(failed == 0, "{failed} failed");
}
