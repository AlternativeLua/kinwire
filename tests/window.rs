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

/// So that the environments are in sight right below the computers.
fn hide_total(window: &mut Preview) {
    go(window, &["press:cmd-,", "type:total usage", "click:set-total", "press:cmd-,"]);
}

const PAGES: [&str; 2] = ["Overview", "Usage"];

fn everything_is_grey() {
    for light in [false, true] {
        let mut window = Preview::new(1180.0, 760.0, light, false, false).unwrap();
        for page in PAGES {
            go(&mut window, &[&format!("click:page-{page}")]);
            assert_eq!(window.colour().unwrap(), 0, "{page}, light {light}");
        }
        go(&mut window, &["click:page-Overview", "click:graphs"]);
        assert_eq!(window.colour().unwrap(), 0, "graphs, light {light}");
        go(&mut window, &["click:page-Overview", "click:agent-api@studio"]);
        assert_eq!(window.colour().unwrap(), 0, "a dialog, light {light}");
        for kind in ["Window", "Appearance", "Computers", "Clusters", "Agents"] {
            go(&mut window, &["press:escape", "press:cmd-,", &format!("click:kind-{kind}")]);
            assert_eq!(window.colour().unwrap(), 0, "settings, {kind}, light {light}");
        }
        go(&mut window, &["press:escape", "click:new-session", "type:Hide the lag", "press:enter", "wait:Needs you"]);
        assert_eq!(window.colour().unwrap(), 0, "a question, light {light}");
        go(&mut window, &["picture:", "click:allow", "wait:14 passed", "click:changes"]);
        assert_eq!(window.colour().unwrap(), 0, "a session, light {light}");
        go(&mut window, &["click:all-changes", "wait:not committed: [\"", "click:commit-panel", "wait:commit: ["]);
        assert_eq!(window.colour().unwrap(), 0, "a commit, light {light}");
        go(&mut window, &["press:escape", "press:cmd-k", "type:lag"]);
        assert_eq!(window.colour().unwrap(), 0, "a search, light {light}");
        go(&mut window, &["press:escape", "type:@", "wait:README.md"]);
        assert_eq!(window.colour().unwrap(), 0, "files to choose, light {light}");
        go(&mut window, &["press:escape", "press:cmd-shift-s"]);
        assert_eq!(window.colour().unwrap(), 0, "two sessions, light {light}");
        go(&mut window, &["press:cmd-w", "click:talk-more", "click:Go on in a terminal", "wait:inverse"]);
        assert_eq!(window.colour().unwrap(), 0, "a terminal, light {light}");
    }
}

#[track_caller]
fn has(window: &mut Preview, words: &str) {
    let state = window.state();
    assert!(state.contains(words), "{words:?} is not in:\n{state}");
}

#[track_caller]
fn has_not(window: &mut Preview, words: &str) {
    let state = window.state();
    assert!(!state.contains(words), "{words:?} is in:\n{state}");
}

fn a_terminal_keeps_its_colours_only_when_asked() {
    let mut window = Preview::new(1180.0, 760.0, false, true, false).unwrap();
    go(&mut window, &["click:new-session", "type:Hide the lag", "press:enter", "wait:Needs you", "click:allow"]);
    go(&mut window, &["wait:14 passed"]);
    go(&mut window, &["click:talk-more", "click:Go on in a terminal", "wait:inverse"]);
    assert!(window.colour().unwrap() > 60);
    // Code and signs have some as well, until the person wants none.
    go(&mut window, &["click:t-done"]);
    assert!(window.colour().unwrap() > 30);
    go(&mut window, &["press:cmd-,", "click:kind-Appearance", "click:set-color", "press:escape"]);
    assert_eq!(window.colour().unwrap(), 0);
}

fn a_session_works_asks_and_shows_what_it_changed() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Change this file?"]);
    has(&mut window, "place: talk \"Hide the lag\", followed: true, runs: true");
    go(&mut window, &["click:allow", "wait:14 passed"]);
    has(&mut window, "runs: false");
    has(&mut window, "+    self.past.push(place);");
    // Looked at while it ended, so there is nothing new in it.
    has(&mut window, "\"Hide the lag\"  ");
    // The next message goes on with it.
    go(&mut window, &["type:Once more", "press:enter", "wait:Needs you", "click:decline", "wait:leave the file as it is"]);
    has(&mut window, "runs: false");
}

fn a_long_answer_arrives_whole_and_its_end_is_in_sight() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:count far", "press:enter", "wait:Line 300", "wait:runs: false"]);
    has(&mut window, "followed: true");
}

fn writing_answers_what_it_asks() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:which drink", "press:enter", "wait:Needs you", "click:answer-0-1"]);
    go(&mut window, &["wait:Good choice"]);
    has(&mut window, "Tea or coffee? Coffee");
    go(&mut window, &["type:which drink", "press:enter", "wait:Needs you", "type:Water", "press:enter"]);
    go(&mut window, &["wait:Tea or coffee? Water"]);
    go(&mut window, &["type:make a plan", "press:enter", "wait:Go on with this plan?", "type:Smaller", "press:enter"]);
    go(&mut window, &["wait:leave the file as it is"]);
    has(&mut window, "You { text: \"Smaller\"");
}

fn a_question_stays_in_sight_in_a_small_window() {
    let mut window = Preview::new(820.0, 520.0, false, false, false).unwrap();
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "click:changes", "click:allow"]);
    go(&mut window, &["wait:14 passed", "type:Once more"]);
    // The terminal comes in front of what was there, as one writes into it at once.
    go(&mut window, &["press:cmd-j", "wait:drawers: 1", "click:close-drawer"]);
}

fn what_comes_from_the_settings_goes_back_to_them() {
    let mut window = window();
    go(&mut window, &["press:cmd-,", "click:kind-Clusters", "click:remove-servers-lab", "click:no"]);
    go(&mut window, &["click:remove-servers-lab", "click:drop-it"]);
    assert!(window.step("click:remove-servers-lab").is_err());
    go(&mut window, &["click:kind-Plugins", "click:new-server", "press:escape", "click:new-server"]);
}

fn a_session_begins_only_with_a_project() {
    let mut window = Preview::new(1180.0, 760.0, false, false, true).unwrap();
    go(&mut window, &["press:cmd-n", "type:Hello", "press:enter"]);
    has(&mut window, "Choose a project first");
}

fn messages_wait_while_it_works_and_come_back_when_it_is_stopped() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:something slow", "press:enter", "wait:takes a while"]);
    go(&mut window, &["type:And then this", "press:enter"]);
    has(&mut window, "queue: [\"And then this\"]");
    go(&mut window, &["click:stop", "wait:You stopped it"]);
    has(&mut window, "queue: []");
    // It is where it was written, and goes when the person sends it.
    go(&mut window, &["press:enter", "wait:Change this file?"]);
    has(&mut window, "You { text: \"And then this\"");
}

fn what_goes_wrong_is_said_where_it_happened() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:please fail", "press:enter", "wait:Please run /login"]);
    has(&mut window, "runs: false");
}

fn sessions_are_settled_renamed_and_deleted() {
    let mut window = window();
    has(&mut window, "\"Rewrite the quickstart guide\" Done");
    go(&mut window, &["click:t-done"]);
    has_not(&mut window, "\"Rewrite the quickstart guide\" Done");
    go(&mut window, &["click:talk-more", "click:Settle"]);
    has(&mut window, "\"Rewrite the quickstart guide\"  settled");
    go(&mut window, &["click:talk-more", "click:Rename…", "press:cmd-a", "type:Quickstart", "press:enter"]);
    has(&mut window, "place: talk \"Quickstart\"");
    go(&mut window, &["click:talk-more", "click:Delete…"]);
    has(&mut window, "front: delete t-done?");
    go(&mut window, &["click:delete-it"]);
    has_not(&mut window, "Quickstart");
    has(&mut window, "place: new");
}

fn a_choice_counts_for_the_next_message() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "click:allow", "wait:14 passed"]);
    go(&mut window, &["click:model", "click:Haiku 5.5"]);
    has(&mut window, "model: \"haiku\"");
    // With the keys: the effort is beside it, and the older models are as well.
    go(&mut window, &["click:model", "press:down", "press:enter", "press:down", "press:down", "press:enter"]);
    has(&mut window, "effort: \"high\"");
    go(&mut window, &["click:model", "hover:more-models", "click:model-claude-opus-5"]);
    has(&mut window, "model: \"claude-opus-5\", effort: \"\"");
    go(&mut window, &["click:model", "press:2"]);
    has(&mut window, "model: \"fable\"");
    // Away with it, and one writes on.
    go(&mut window, &["click:model", "press:escape"]);
    go(&mut window, &["type:Again", "press:enter", "wait:Needs you"]);
}

fn the_context_is_shown_and_its_size_chosen() {
    let mut window = window();
    // For a session that is yet to begin, and what is not chosen stays as it is.
    go(&mut window, &["press:cmd-n", "click:model", "hover:window", "click:window-500"]);
    go(&mut window, &["type:Hide the lag", "press:enter", "wait:Needs you"]);
    has(&mut window, "window: Some(500000)");
    go(&mut window, &["click:allow", "wait:14 passed", "wait:runs: false", "click:context"]);
    let shown = |window: &mut Preview, id: &str| window.step(&format!("hover:{id}")).is_ok();
    assert!(shown(&mut window, "mind-pane") && shown(&mut window, "mind-5"));
    go(&mut window, &["press:escape"]);
    assert!(!shown(&mut window, "mind-pane"));
    // The press that opened it closes it as well, and another menu takes its place.
    go(&mut window, &["click:context", "click:context"]);
    assert!(!shown(&mut window, "mind-pane"));
    go(&mut window, &["click:context", "click:summarise", "wait:/compact"]);
    assert!(!shown(&mut window, "mind-pane"));
}

fn graphs_of_computers_are_there_only_when_asked() {
    let mut window = window();
    let shown = |window: &mut Preview, id: &str| window.step(&format!("hover:{id}")).is_ok();
    assert!(!shown(&mut window, "graph-card-studio-0") && shown(&mut window, "busy-studio"));
    go(&mut window, &["click:graphs"]);
    for id in ["graph-card-studio-0", "graph-card-studio-1", "graph-card-studio-2", "graph-card-desk-0", "disk-studio"] {
        assert!(shown(&mut window, id), "{id}");
    }
    assert!(!shown(&mut window, "busy-studio"));
    // The view of one computer has them as well, and turns them off for both.
    go(&mut window, &["click:this-computer", "click:dialog-graphs"]);
    assert!(!shown(&mut window, "graph-dialog-studio-0"));
    go(&mut window, &["click:dialog-graphs", "hover:graph-dialog-studio-0", "click:dialog-graphs", "press:escape"]);
    assert!(!shown(&mut window, "graph-card-studio-0") && shown(&mut window, "busy-studio"));
}

fn roles_and_computers_are_kept_as_a_preset() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "click:presets", "click:Make or change presets…"]);
    go(&mut window, &["click:role-desk", "click:Test", "press:escape"]);
    go(&mut window, &["click:keep-preset", "press:enter"]);
    has(&mut window, "Give it a name first");
    go(&mut window, &["type:Release", "press:enter"]);
    has(&mut window, "The preset “Release” is kept");
    // Left without using it, nothing is chosen for the session.
    go(&mut window, &["press:escape"]);
    has_not(&mut window, "Test what is done");
    go(&mut window, &["click:presets", "click:Release"]);
    has(&mut window, "\"desk\": \"Test what is done\"");
    // For a session that runs as well, and it can go again.
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "click:allow", "wait:14 passed"]);
    go(&mut window, &["click:presets", "click:Release"]);
    has(&mut window, "hears of it with your next message");
    go(&mut window, &["click:presets", "click:Make or change presets…", "click:drop-preset-Release"]);
    has(&mut window, "is gone");
    assert!(window.step("hover:preset-Release").is_err());
}

fn clusters_are_made_and_servers_added_to_a_session() {
    let mut window = window();
    go(&mut window, &["press:cmd-,", "click:kind-Clusters", "click:new-cluster", "type:Not a name!", "click:save-cluster"]);
    has(&mut window, "The name can use");
    go(&mut window, &["press:cmd-a", "type:rack", "click:in-cluster-desk", "click:save-cluster"]);
    has(&mut window, "settings: Clusters");
    go(&mut window, &["wait:rack is kept", "click:invite-to-home", "click:make-code"]);
    go(&mut window, &["wait:kinwire join k7f2-9qxm-4wtr --take-work", "press:escape"]);
    has(&mut window, "settings: Clusters");
    // What would reach a shell is refused.
    go(&mut window, &["click:new-servers", "click:slurm", "click:servers-name", "type:big"]);
    go(&mut window, &["click:servers-place", "type:-oProxyCommand=x", "click:add-servers"]);
    has(&mut window, "Write the computer as in ssh");
    go(&mut window, &["click:servers-place", "press:cmd-a", "type:ann@big", "click:add-servers"]);
    has(&mut window, "settings: Clusters");
    go(&mut window, &["press:escape", "press:cmd-n", "click:add-agent", "click:Servers big"]);
    has(&mut window, "servers: [\"big\"]");
    go(&mut window, &["type:Hide the lag", "press:enter", "wait:Jobs can run on big"]);
}

fn the_window_looks_as_the_person_wants_it() {
    let mut window = Preview::new(1180.0, 760.0, false, true, false).unwrap();
    go(&mut window, &["press:cmd-,", "click:kind-Appearance"]);
    let before = window.colour().unwrap();
    go(&mut window, &["click:set-accent", "click:Teal", "click:set-black"]);
    assert!(window.colour().unwrap() > before);
    // The later ones are further down, and the search finds them.
    for (words, menu, one) in [
        ("size of text", "letters", "Largest"),
        ("size of code", "code-letters", "Small"),
        ("corners", "corners", "Sharp"),
        ("lines of lists", "lines", "Far apart"),
        ("width of", "column", "As wide as the window"),
        ("movement", "motion", "None"),
        ("font", "face", "That of the system"),
    ] {
        go(&mut window, &["click:search-settings", "press:cmd-a", &format!("type:{words}")]);
        go(&mut window, &[&format!("click:set-{menu}"), &format!("click:{one}")]);
    }
    for (words, switch) in [("enter sends", "enter"), ("tokens in", "tokens"), ("automations in", "side-plans")] {
        go(&mut window, &["click:search-settings", "press:cmd-a", &format!("type:{words}"), &format!("click:set-{switch}")]);
    }
    go(&mut window, &["press:cmd-,"]);
    assert!(window.step("hover:automations").is_err());
    // Enter is a new line now, and with Cmd it sends.
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "type:please"]);
    has(&mut window, "new, \"Hide the lag\\nplease\"");
    go(&mut window, &["press:cmd-enter", "wait:Needs you", "click:allow", "wait:14 passed", "wait:runs: false"]);
    assert!(window.step("hover:used-up").is_err());
    // Every page can be drawn like this, and everything goes back.
    go(&mut window, &["click:page-Overview", "click:graphs", "click:page-Usage", "press:cmd-,", "type:usual look"]);
    go(&mut window, &["click:plain-look", "click:kind-Window", "click:set-enter", "click:set-side-plans", "press:escape"]);
    go(&mut window, &["hover:automations", "press:cmd-n", "type:Again", "press:enter", "wait:talk \"Again\""]);
}

fn an_app_is_used_only_with_leave_and_until_it_is_taken_back() {
    let mut window = window();
    let ask = r#"computer:use_app {"app":"Notes","why":"To write the plan"}"#;
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "click:allow", "wait:14 passed"]);
    // Off until the person turns it on.
    go(&mut window, &[ask, "press:cmd-n"]);
    has_not(&mut window, "Let it use Notes?");
    go(&mut window, &["press:cmd-,", "click:search-settings", "type:computer use"]);
    if window.step("hover:set-computer").is_err() {
        // There is no way to do it on this system yet, and nothing offers it.
        return;
    }
    go(&mut window, &["click:set-computer", "press:cmd-,", "type:Write it down", "press:enter", "wait:Needs you"]);
    go(&mut window, &["click:allow", "wait:14 passed", "wait:runs: false", ask, "wait:Let it use Notes?"]);
    assert!(window.step("hover:uses-computer").is_err());
    go(&mut window, &["click:allow", "wait:asks: []", "hover:uses-computer", "click:stop-computer"]);
    assert!(window.step("hover:uses-computer").is_err());
    go(&mut window, &[ask, "wait:Let it use Notes?", "click:decline", "wait:asks: []"]);
    assert!(window.step("hover:uses-computer").is_err());
}

fn everything_used_is_on_the_overview_until_it_is_turned_off() {
    let mut window = window();
    let shown = |window: &mut Preview, id: &str| window.step(&format!("hover:{id}")).is_ok();
    for what in ["tokens", "cost", "time", "model", "lines", "commits", "pulls"] {
        assert!(shown(&mut window, &format!("total-{what}")), "{what}");
    }
    // The newest and the oldest day, and one that is pressed twice.
    go(&mut window, &["hover:day-0", "hover:day-360", "click:day-9", "click:day-9"]);
    go(&mut window, &["click:total-span", "click:All time", "click:total-money", "click:total-money"]);
    hide_total(&mut window);
    assert!(!shown(&mut window, "total-tokens"));
}

fn a_terminal_runs_ends_and_starts_again() {
    let mut window = window();
    go(&mut window, &["click:t-tree", "click:talk-more", "click:Go on in a terminal"]);
    // Its worktree is gone, which is said instead of a terminal in some other place.
    go(&mut window, &["wait:is not there any more"]);
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "click:allow", "wait:14 passed"]);
    go(&mut window, &["click:talk-more", "click:Go on in a terminal", "wait:--resume s-1"]);
    // Escape and letters are for the agent, and not for the window.
    go(&mut window, &["type:jkq?", "press:enter", "wait:you said: jkq?", "press:cmd-w"]);
    has(&mut window, "front: close 2?");
    go(&mut window, &["press:escape", "type:stop", "press:enter", "wait:It stopped with an error"]);
    go(&mut window, &["press:enter", "wait:place: terminal 3", "wait:--resume s-1", "press:cmd-w", "click:end"]);
    has_not(&mut window, "place: terminal 3");
}

fn what_was_begun_is_not_lost() {
    let mut window = window();
    go(&mut window, &["click:new-session", "type:Half a thought", "click:page-Overview", "click:new-session"]);
    has(&mut window, "place: new, \"Half a thought\"");
    go(&mut window, &["click:t-done", "type:And the other half", "click:new-session", "click:t-done", "press:enter"]);
    has(&mut window, "You { text: \"And the other half\"");

    let mut window = self::window();
    go(&mut window, &["click:side-net@arch", "type:Merge it", "click:page-Overview"]);
    // Quitting says so first.
    go(&mut window, &["press:cmd-q"]);
    has(&mut window, "is not sent. Quit again to leave without it");
}

fn quitting_asks_while_an_agent_works() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:something slow", "press:enter", "wait:takes a while", "press:cmd-q"]);
    has(&mut window, "front: quit?");
    go(&mut window, &["click:no"]);
    has(&mut window, "front: None");
    has(&mut window, "runs: true");
}

fn messages_are_read_and_answered() {
    let mut window = window();
    hide_total(&mut window);
    has(&mut window, "unread: [\"net@arch\"]");
    // They are in a place like any session, and looking at them is reading them.
    go(&mut window, &["click:side-net@arch"]);
    has(&mut window, "place: agent net@arch, None");
    has(&mut window, "unread: []");
    go(&mut window, &["press:enter"]);
    has(&mut window, "said: None");
    go(&mut window, &["type:Merge it", "press:enter"]);
    has(&mut window, "net@arch: delivered");
    has(&mut window, "place: agent net@arch, None");
    // From the dialog about an agent one gets to the same place.
    go(&mut window, &["click:page-Overview", "click:agent-api@studio", "click:option-1"]);
    has(&mut window, "place: agent api@studio");
    has(&mut window, "front: None");
}

fn computers_are_paired_and_forms_say_what_is_wrong() {
    let mut window = window();
    go(&mut window, &["press:cmd-,", "click:kind-Computers", "click:set-add-computer", "click:option-0"]);
    has(&mut window, "k7f2-9qxm-4wtr");
    // Only the dialog goes, and the settings below it stay.
    go(&mut window, &["press:escape"]);
    has(&mut window, "front: settings: Computers, None");
    go(&mut window, &["click:set-add-computer", "click:option-2", "press:enter"]);
    has(&mut window, "This cannot be empty");
    go(&mut window, &["type:k7f2-9qxm-4wtr", "press:enter"]);
    has(&mut window, "no computer answers to that code");
}

fn computers_are_renamed_from_wherever_they_are_shown() {
    let mut window = window();
    for steps in [
        &["click:rename-#game-arch"][..],
        &["press:cmd-,", "click:kind-Computers", "click:set-rename-arch"],
        &["press:cmd-,", "click:kind-This computer", "click:set-Device"],
    ] {
        go(&mut window, steps);
        has(&mut window, "Ask { form: ");
        go(&mut window, &["type:2", "press:escape", "press:escape"]);
        has(&mut window, "front: None");
    }
}

fn settings_change_where_they_stand() {
    let mut window = window();
    go(&mut window, &["press:cmd-,", "click:kind-Agents", "click:set-Level", "click:Lead"]);
    has(&mut window, "New sessions here start as lead");
    go(&mut window, &["click:kind-This computer", "click:set-Person", "type:!", "press:enter"]);
    has(&mut window, "Use letters, digits");
    // The search goes through all kinds of them.
    go(&mut window, &["press:escape", "type:keep them", "click:set-KeepDays", "click:1 day"]);
    // What deletes something asks first.
    has(&mut window, "Older ones are deleted from this computer now");
    // Solid instead of glass, and back.
    go(&mut window, &["press:escape", "click:kind-Appearance"]);
    if cfg!(target_os = "macos") {
        for _ in 0..2 {
            go(&mut window, &["click:set-glass"]);
            assert_eq!(window.colour().unwrap(), 0);
        }
    }
    go(&mut window, &["press:cmd-,"]);
    has(&mut window, "front: None");
    // Switching can also move to another model, in the order the settings keep.
    go(&mut window, &["press:cmd-,", "type:models to switch", "click:set-AccountModels"]);
    has(&mut window, "Models to switch to");
    // Each account that may take over has a switch of its own.
    go(&mut window, &["press:escape", "click:kind-Accounts", "click:spare-claude", "click:spare-codex"]);
}

fn everything_can_be_done_with_the_keyboard() {
    let mut window = window();
    // Down to the first agent, open it, and choose the second thing there.
    go(&mut window, &["press:down", "press:enter"]);
    has(&mut window, "front: computer studio");
    go(&mut window, &["press:escape", "press:down", "press:enter"]);
    has(&mut window, "front: computer arch");
    go(&mut window, &["press:escape", "press:down", "press:down", "press:enter"]);
    has(&mut window, "Agent { address: \"api@studio\"");
    go(&mut window, &["press:down", "press:enter"]);
    has(&mut window, "place: agent api@studio");
    // What is typed there is text, also where a page has keys of its own.
    go(&mut window, &["type:jmq"]);
    has(&mut window, "Some(\"jmq\")");
    go(&mut window, &["press:cmd-2"]);
    has(&mut window, "place: Usage\nfront: None");
    // Typing into nothing does nothing.
    for page in ["press:cmd-1", "press:cmd-2"] {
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
    has(&mut window, "place: new, \"Hello\"");
}

fn search_finds_sessions_pages_and_what_was_said() {
    let mut window = window();
    go(&mut window, &["press:cmd-k", "type:cache", "press:enter"]);
    has(&mut window, "place: talk \"Cache search results\"");
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "click:allow", "wait:14 passed"]);
    // Only the answer has these words, not the title.
    go(&mut window, &["press:cmd-1", "press:cmd-k", "type:guess first"]);
    has(&mut window, "search: [\"Hide the lag\"] at 0");
    go(&mut window, &["press:enter"]);
    has(&mut window, "place: talk \"Hide the lag\"");
    go(&mut window, &["press:cmd-k", "press:up", "press:enter"]);
    has(&mut window, "place: agent net@arch");
    go(&mut window, &["press:cmd-k", "type:usage", "press:enter"]);
    has(&mut window, "place: Usage");
    go(&mut window, &["press:cmd-k", "type:nothing like this", "press:enter", "press:escape"]);
    has(&mut window, "place: Usage\nfront: None");
}

fn commands_files_and_pictures_go_into_a_message() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:/c", "wait:/compact"]);
    has(&mut window, "offers: [\"/clear\", \"/compact\", \"/computers\", \"/code-review\"");
    go(&mut window, &["press:down", "press:enter"]);
    has(&mut window, "place: new, \"/compact \"");
    go(&mut window, &["type:@pred", "wait:offers: [\"predict.rs\"]", "press:tab"]);
    has(&mut window, "\"/compact @src/net/predict.rs \"");
    // Away with what is offered, and only then does escape do anything else.
    go(&mut window, &["type:@read", "wait:README.md", "press:escape"]);
    has(&mut window, "offers: []");
    has(&mut window, "place: new");
    go(&mut window, &["picture:", "press:enter", "wait:Needs you"]);
    has(&mut window, "pictures: 0");
    go(&mut window, &["picture:"]);
    has(&mut window, "pictures: 1");
    go(&mut window, &["click:remove-picture-0"]);
    has(&mut window, "pictures: 0");
}

fn commands_of_the_window_are_done_and_not_sent() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:/", "wait:/model", "wait:/code-review", "press:enter", "wait:Haiku 5.5"]);
    go(&mut window, &["type:hai", "press:enter"]);
    has(&mut window, "place: new, \"\" in Options { model: \"haiku\"");
    go(&mut window, &["type:/mode plan", "press:enter"]);
    has(&mut window, "mode: Plan");
    // Chosen for what comes next, and nothing was begun by it.
    has(&mut window, "place: new");
    go(&mut window, &["type:/mode auto", "press:enter", "type:show code", "press:enter", "wait:One import", "wait:runs: false"]);
    has(&mut window, "model: \"haiku\"");
    assert_eq!(window.colour().unwrap(), 0);
    go(&mut window, &["type:/rename", "press:enter"]);
    has(&mut window, "front: name?");
    go(&mut window, &["press:escape", "type:/copy", "press:enter", "wait:The last answer is copied", "type:/new", "press:enter"]);
    has(&mut window, "place: new");
    // One that the window does not have goes to the agent, and so does a text that only begins like one.
    go(&mut window, &["type:/new york in rain", "press:enter", "wait:Needs you"]);
    has(&mut window, "You { text: \"/new york in rain\"");
}

fn sessions_of_other_programs_are_opened_here() {
    let mut window = window();
    // One that is over goes on here, with what was said in it.
    go(&mut window, &["click:earlier-game"]);
    has(&mut window, "search: [\"Why does the lobby flicker?\"]");
    go(&mut window, &["press:enter", "wait:Two lights are in the same place"]);
    has(&mut window, "place: talk \"Why does the lobby flicker?\"");
    go(&mut window, &["type:/resume", "press:enter"]);
    has(&mut window, "search: []");
    // One that is open elsewhere is shown as it goes on, and can be written to.
    go(&mut window, &["press:escape", "click:side-api@studio", "wait:the parts that nothing else depends on"]);
    go(&mut window, &["type:Tests too, please", "press:enter", "wait:api@studio: delivered"]);
    go(&mut window, &["click:letters-side"]);
    has(&mut window, "live: None");
}

fn another_computer_leads_and_does_its_part() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "click:on-studio", "press:escape"]);
    has(&mut window, "led by Team { lead: \"\"");
    go(&mut window, &["type:/computers", "press:enter", "click:role-desk", "click:Something else…", "type:Test on Linux"]);
    go(&mut window, &["click:team-done", "type:Hide the lag", "press:enter", "wait:Needs you"]);
    // The person sees what they wrote and who does what, and only the agent is told the rest.
    has(&mut window, "You { text: \"Hide the lag\"");
    has(&mut window, "Claude Code leads. desk: Test on Linux. The lead decides what Codex and Grok Build do");
    has_not(&mut window, "hand_out");
    // Chosen once for this project, it is there again for the next session in it.
    go(&mut window, &["press:cmd-n"]);
    has(&mut window, "parts: {\"desk\": \"Test on Linux\"}");
    // There is always one that leads.
    go(&mut window, &["type:/computers", "press:enter", "click:role-desk", "click:Lead: splits the work and puts it together"]);
    go(&mut window, &["click:role-studio", "click:Review", "click:team-done"]);
    has(&mut window, "led by Team { lead: \"desk\", parts: {\"desk\": \"Test on Linux\", \"studio\": \"Review the changes\"}");
    go(&mut window, &["type:/computers", "press:enter", "click:role-desk", "click:Auto: the lead decides", "click:team-done"]);
    // The other one keeps the role it was given.
    has(&mut window, "led by Team { lead: \"\", parts: {\"studio\": \"Review the changes\"}");
    // With another one in the lead, the session begins there.
    go(&mut window, &["type:/lead desk", "press:enter", "type:Fix the lobby", "press:enter"]);
    has(&mut window, "waits to desk: Fix the lobby");
    has_not(&mut window, "Test on Linux.\\nGive");
    has(&mut window, "place: new, \"\"");
    go(&mut window, &["ends:done"]);
    has(&mut window, "desk is done: Fix the lobby: All 14 pass");
    assert!(window.step("click:bell").is_ok());
    go(&mut window, &["press:escape"]);
}

fn agents_are_added_right_where_a_session_begins() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "click:on-codex@here", "click:Test", "click:Review", "press:escape"]);
    has(&mut window, "parts: {\"codex@here\": \"Test what is done, Review the changes\"}");
    go(&mut window, &["click:on-grok@here", "click:Not part of it"]);
    assert!(!window.ids().unwrap().iter().any(|id| id.starts_with("on-grok@here")));
    go(&mut window, &["click:add-agent", "click:Another Claude Code", "click:on-claude@here", "click:Not part of it"]);
    go(&mut window, &["click:add-agent", "click:Grok Build"]);
    assert!(window.ids().unwrap().iter().any(|id| id.starts_with("on-grok@here")));
    // Words of one's own need a field, which the dialog has.
    go(&mut window, &["click:on-grok@here", "click:Something else…", "type:Draw the icons", "click:team-done"]);
    has(&mut window, "\"grok@here\": \"Draw the icons\"");
    // Another one in the lead is the agent of the session.
    go(&mut window, &["click:on-codex@here", "click:Lead: splits the work and puts it together"]);
    has(&mut window, "\"studio\": \"Test what is done, Review the changes\"");
    go(&mut window, &["click:on-claude@here", "press:escape", "click:add-agent", "click:Set up another agent…"]);
    has(&mut window, "front: settings: Agents");
}

fn an_older_kinwire_in_the_background_is_replaced_where_agents_are_added() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "behind:0", "click:add-agent"]);
    assert!(window.ids().unwrap().iter().any(|id| id.contains("An older Kinwire still runs")), "{:?}", window.ids());
    go(&mut window, &["click:Restart it to add agents"]);
    // As soon as the new one answers, they are there. The same agent can take part twice.
    let now = format!("behind:{}", kinwire::wire::SPEAKS);
    go(&mut window, &[&now, "click:add-agent", "click:Set up another agent…"]);
    has(&mut window, "front: settings: Agents");
}

fn an_app_without_its_command_says_so() {
    let mut window = window();
    go(&mut window, &["command:0.1.0"]);
    let shown = |window: &mut Preview| window.ids().unwrap().iter().any(|id| id.starts_with("add-command"));
    assert!(shown(&mut window));
    go(&mut window, &["click:no-command"]);
    assert!(!shown(&mut window));
    // Where the system draws no frame, the window brings the buttons for that.
    go(&mut window, &["frame:own", "press:cmd-n"]);
    assert!(window.ids().unwrap().iter().any(|id| id.starts_with("close-window")));
    go(&mut window, &["frame:system", "press:cmd-1"]);
    assert!(!window.ids().unwrap().iter().any(|id| id.starts_with("close-window")));
}

fn agents_are_added_to_a_session_that_runs_already() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "click:on-grok@here", "click:Not part of it", "type:show code", "press:enter"]);
    go(&mut window, &["wait:One import", "wait:runs: false"]);
    has(&mut window, "The lead decides what Codex and desk do");
    go(&mut window, &["click:add-agent", "click:Grok Build", "click:on-grok@here", "click:Review", "press:escape"]);
    has(&mut window, "Its agent hears of it with your next message");
    go(&mut window, &["type:show code again", "press:enter", "wait:Grok Build: Review the changes", "wait:runs: false"]);
    // Once is enough.
    go(&mut window, &["type:show code once more", "press:enter", "wait:once more", "wait:runs: false"]);
    let state = window.state();
    assert_eq!(state.matches("Grok Build: Review the changes").count(), 1, "{state}");
}

fn a_computer_has_an_agent_for_messages() {
    let mut window = window();
    go(&mut window, &["press:cmd-,", "click:kind-Computers", "click:contact", "click:Grok Build"]);
    has(&mut window, "Grok Build answers for this computer");
    go(&mut window, &["press:escape", "click:computer-#game-desk", "click:write-to-computer"]);
    has(&mut window, "place: agent contact@desk");
    go(&mut window, &["type:Is the server up?", "press:enter", "wait:contact@desk: delivered"]);
}

fn thoughts_and_commands_stay_in_sight() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you"]);
    has(&mut window, "Thought { text: \"The jump comes from placing players");
    let thought = window.ids().unwrap().into_iter().find(|id| id.starts_with("thought")).expect("no thought");
    let thought = thought.split_whitespace().next().unwrap().to_string();
    go(&mut window, &[&format!("click:{thought}"), "click:allow", "wait:14 passed", "wait:runs: false"]);
    let shown = |window: &mut Preview, what: &str| window.ids().unwrap().iter().any(|id| id.starts_with(what));
    assert!(shown(&mut window, "thought") && shown(&mut window, "step") && shown(&mut window, "fold"));
    go(&mut window, &["press:cmd-,", "click:kind-Window", "click:set-details", "press:escape"]);
    assert!(!shown(&mut window, "thought") && shown(&mut window, "fold"));
}

fn agents_here_have_roles_as_well_and_more_than_one() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:/computers", "press:enter", "click:role-codex@here", "click:Test", "click:Review"]);
    // The menu is still there, so that one click more is enough to take one away.
    go(&mut window, &["click:Research", "click:Research", "press:escape", "click:role-grok@here", "click:Not part of it"]);
    go(&mut window, &["click:role-studio", "click:Build", "press:escape", "click:with-desk", "click:Codex", "click:team-done"]);
    has(&mut window, "\"codex@here\": \"Test what is done, Review the changes\", \"grok@here\": \"-\", \"studio\": \"Build it\"");
    has(&mut window, "with: {\"desk\": \"codex\"}");
    go(&mut window, &["type:Hide the lag", "press:enter", "wait:Needs you"]);
    has(
        &mut window,
        "Claude Code leads. Claude Code: Build it. Codex: Test what is done, Review the changes. The lead decides what desk does",
    );

    // Another agent here in the lead is the agent of the new session, and the two change places.
    go(&mut window, &["press:cmd-n", "type:/computers", "press:enter", "click:role-codex@here"]);
    go(&mut window, &["click:Lead: splits the work and puts it together", "press:escape", "click:team-done"]);
    has(&mut window, "\"claude@here\": \"Build it\"");
    has(&mut window, "\"studio\": \"Test what is done, Review the changes\"");
    go(&mut window, &["type:/computers", "press:enter", "click:role-claude@here", "press:escape"]);
}

fn work_for_another_computer_begins_here() {
    let mut window = window();
    go(&mut window, &["job:Run the tests on main", "wait:\"Run the tests on main\" Needs you"]);
    // It asks on this computer, as what it may do is only chosen here.
    has(&mut window, "Run the tests on main: Change this file?");
    go(&mut window, &["click:bell", "click:Run the tests on main"]);
    has(&mut window, "place: talk \"Run the tests on main\"");
    has(&mut window, "mode: Auto");
    has(&mut window, "Asked for by ui@desk");
    // It does not lead what it was asked for.
    has_not(&mut window, "The lead decides");
    has(&mut window, "notices: 0 new");
}

fn computers_show_what_they_are_and_how_busy() {
    let mut window = window();
    go(&mut window, &["click:computer-#game-desk"]);
    has(&mut window, "front: computer desk");
    go(&mut window, &["click:computer-more"]);
    has(&mut window, "front: Some(Menu { title: \"desk\"");
    go(&mut window, &["press:escape", "press:cmd-1", "click:this-computer"]);
    has(&mut window, "front: computer studio");
    // From there to what runs on it.
    go(&mut window, &["click:on-it-api@studio"]);
    has(&mut window, "place: agent api@studio");
    has(&mut window, "front: None");
}

fn other_agents_are_connected_and_work_here() {
    let mut window = window();
    go(&mut window, &["press:cmd-,", "click:kind-Agents", "click:set-up-grok"]);
    // It changes the settings of another program, so it is said first.
    has(&mut window, "front: set up grok?");
    go(&mut window, &["click:no", "press:cmd-,", "click:kind-Agents", "click:begin-grok"]);
    has(&mut window, "place: new");
    go(&mut window, &["click:model"]);
    // What it cannot do is not offered, and one is found by its name.
    go(&mut window, &["press:escape", "click:mode"]);
    assert!(window.step("click:Plan first: makes a plan and changes nothing").is_err());
    go(&mut window, &["press:escape", "press:cmd-,", "type:antigravity", "wait:front: settings"]);
    // One that fails stays, with what it said last.
    go(&mut window, &["press:escape", "press:cmd-,", "click:kind-Agents", "click:set-up-grok", "click:set-it-up"]);
    go(&mut window, &["wait:It stopped with an error"]);
    has(&mut window, "place: terminal");
    // One that goes well leads to the first session with it.
    go(&mut window, &["press:cmd-,", "click:kind-Agents", "click:set-up-antigravity", "click:set-it-up"]);
    go(&mut window, &["wait:None", "press:enter", "wait:Antigravity is ready"]);
    has(&mut window, "place: new");
    // The others are found from the menu of a session as well.
    go(&mut window, &["click:model", "click:provider", "click:more-agents"]);
    has(&mut window, "front: settings: Agents");
}

fn an_environment_has_a_page_of_settings() {
    let mut window = window();
    go(&mut window, &["press:cmd-,", "click:kind-Projects", "click:room-game"]);
    has(&mut window, "front: settings: Projects #game");
    go(&mut window, &["click:room-set-1", "click:Off"]);
    has(&mut window, "File locks in #game: off");
    go(&mut window, &["click:reach-arch"]);
    has(&mut window, "arch no longer reaches #game");
    // Hushed, its sessions say nothing any more.
    go(&mut window, &["click:room-tells", "press:escape"]);
    has(&mut window, "front: settings: Projects, None");
    go(
        &mut window,
        &["press:escape", "press:cmd-n", "type:Hide the lag", "press:enter", "press:cmd-1", "wait:\"Hide the lag\" Needs you"],
    );
    has(&mut window, "notices: 0 new of []");
}

fn changes_are_committed_from_the_window() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "click:allow", "wait:14 passed"]);
    window.write("notes.txt", "Somebody else’s\n");
    go(&mut window, &["press:cmd-d", "click:all-changes", "wait:notes.txt", "click:commit-panel", "wait:commit: ["]);
    // Only what the session changed is ticked.
    has(&mut window, "(\"notes.txt\", false");
    has(&mut window, "(\"src/net/predict.rs\", true");
    go(&mut window, &["click:commit-now", "wait:front: None"]);
    assert_eq!(window.git(&["log", "-1", "--format=%s", "--name-only"]).trim(), "Hide the lag\n\nsrc/net/predict.rs");
    assert_eq!(window.git(&["status", "--porcelain"]).trim(), "?? notes.txt");
    // There is nowhere to push to, which is said while the commit stays.
    go(&mut window, &["click:commit-panel", "wait:commit: [", "click:commit-file-0", "click:push", "click:commit-now"]);
    go(&mut window, &["wait:but not pushed"]);
    assert_eq!(window.git(&["status", "--porcelain"]).trim(), "");
    // Once there is somewhere, the same button does what is left.
    window.git(&["init", "-q", "--bare", "../far"]);
    window.git(&["remote", "add", "origin", "../far"]);
    go(&mut window, &["click:commit-now", "wait:and pushed"]);
    assert_eq!(window.git(&["rev-list", "--count", "origin/main"]).trim(), "3");
}

fn a_session_has_a_terminal_and_the_sidebar_hides() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "press:cmd-j"]);
    has(&mut window, "drawers: 1");
    go(&mut window, &["type:echo $((40+2)) $(ls)", "press:enter", "wait:42 README.md src"]);
    assert_eq!(window.colour().unwrap(), 0);
    go(&mut window, &["press:cmd-j"]);
    has(&mut window, "drawers: 0");
    // It goes on out of sight, and is gone when its shell ends.
    go(&mut window, &["press:cmd-j", "type:exit", "press:enter", "wait:drawers: 0"]);
    go(&mut window, &["press:cmd-\\"]);
    assert!(window.step("click:new-session").is_err());
    go(&mut window, &["press:cmd-\\", "click:new-session"]);
}

fn lines_come_one_after_the_other_and_stay() {
    let mut window = window();
    // Once everything has come, the same page looks the same, however often it is drawn.
    go(&mut window, &["click:page-Usage", "click:page-Overview"]);
    let ids = window.ids().unwrap();
    window.settle().unwrap();
    assert_eq!(window.ids().unwrap(), ids);
    // The button for the sidebar stays where it is, and the sidebar comes back whole.
    let button = |window: &mut Preview| window.ids().unwrap().into_iter().find(|id| id.starts_with("sidebar "));
    let before = button(&mut window).map(|id| id.split_once("Bounds").unwrap().1.to_string());
    go(&mut window, &["click:sidebar"]);
    assert_eq!(button(&mut window).map(|id| id.split_once("Bounds").unwrap().1.to_string()), before);
    assert!(window.step("click:search").is_err());
    go(&mut window, &["click:sidebar"]);
    assert_eq!(window.ids().unwrap(), ids);
}

fn an_issue_begins_a_session() {
    let mut window = window();
    hide_total(&mut window);
    go(&mut window, &["click:page-Overview"]);
    let ids = window.ids().unwrap();
    let start = ids.iter().find(|id| id.starts_with("start-")).and_then(|id| id.split(' ').next()).expect("no free issue");
    go(&mut window, &[&format!("click:{start}")]);
    has(&mut window, "place: new, \"Take issue ");
    has(&mut window, "`claim`");
}

fn nothing_is_lost_while_the_system_holds_the_window() {
    let mut window = window();
    // It answers while the window is dragged, for example, and nothing can be changed then.
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "held:press:enter", "wait:Needs you"]);
    go(&mut window, &["held:click:allow", "wait:14 passed"]);
    has(&mut window, "runs: false");
}

fn two_sessions_are_open_side_by_side() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "click:split"]);
    has(&mut window, "place: talk \"Rewrite the quickstart guide\"");
    has(&mut window, "beside: Some(Talk(");
    // What is written goes to the side it is written in, and the other one goes on by itself.
    go(&mut window, &["type:On the right", "at:480,590"]);
    has(&mut window, "place: talk \"Hide the lag\"");
    go(&mut window, &["click:allow", "wait:14 passed", "type:On the left", "at:940,590"]);
    has(&mut window, "place: talk \"Rewrite the quickstart guide\"");
    go(&mut window, &["press:cmd-w"]);
    has(&mut window, "beside: None");
    has(&mut window, "place: talk \"Hide the lag\"");
    // Nothing is open twice: going to what is on the other side goes to that side.
    go(&mut window, &["press:cmd-shift-s", "click:side-api@studio", "press:cmd-1"]);
    has(&mut window, "beside: Some(Talk(");
    go(&mut window, &["press:cmd-n", "press:cmd-1", "press:cmd-w"]);
    has(&mut window, "beside: None");
    // What is deleted leaves its side.
    go(&mut window, &["click:t-done", "press:cmd-shift-s", "click:t-done", "press:cmd-w", "click:t-done"]);
    go(&mut window, &["press:cmd-shift-s", "click:t-done"]);
    let more = window.ids().unwrap().iter().filter(|id| id.starts_with("talk-more")).count();
    assert_eq!(more, 2);
}

fn environments_fold_and_stay_folded() {
    let mut window = window();
    go(&mut window, &["click:env-#game"]);
    assert!(window.step("click:side-api@studio").is_err());
    go(&mut window, &["click:env-#game", "click:side-api@studio"]);
    go(&mut window, &["click:new-in-site"]);
    has(&mut window, "place: new");
}

fn text_is_marked_and_copied() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Hide the lag", "press:enter", "wait:Needs you", "click:allow", "wait:14 passed"]);
    let mut copies = |steps: &[&str], words: &[&str]| {
        go(&mut window, steps);
        go(&mut window, &["press:cmd-c"]);
        let copied = window.copied();
        words.iter().for_each(|w| assert!(copied.contains(w), "{steps:?}: {w:?} is not in {copied:?}"));
    };
    copies(&["mark:row-you-0"], &["Hide the lag"]);
    copies(&["mark:row-said-7"], &["guess"]);
    // Marking an open thought does not fold it, and lines stay lines.
    copies(&["click:thought-2", "mark:thought-2"], &["The jump comes from", "I should look"]);
    copies(&["click:step-6", "mark:row-step-6"], &["cargo test net", "running 14 tests\ntest result: ok. 14 passed"]);
    // What changed, in the panel beside it.
    copies(&["click:changes", "mark:change-src/net/predict.rs"], &["fn step(&mut self) {\n", "self.place = self.guess();"]);
}

fn a_command_of_an_answer_runs_in_the_terminal() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Please sign me in", "press:enter", "wait:runs: false"]);
    // Only what is a command can be run.
    let runs = window.runs().unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    go(&mut window, &[&format!("click:{}", runs[0]), "wait:signed in as 42"]);
    has(&mut window, "drawers: 1");
    // What came of it goes into the message, for the person to send.
    go(&mut window, &["click:add-output"]);
    go(&mut window, &["press:enter", "wait:From the terminal:"]);
    has(&mut window, "signed in as 42\\n");
}

fn files_are_dropped_anywhere_on_the_page() {
    let mut window = window();
    window.write("two words.txt", "x");
    go(&mut window, &["press:cmd-n", "holds:README.md,two words.txt", "lets-go"]);
    has(&mut window, "place: new, \"@README.md @\\\"two words.txt\\\" \"");
    go(&mut window, &["click:t-done", "holds:README.md", "lets-go"]);
    go(&mut window, &["press:enter", "wait:/game/README.md\""]);
    // A folder is where the next one works.
    let other = tempfile::tempdir().unwrap();
    let (place, name) = (other.path().display(), other.path().file_name().unwrap().to_string_lossy());
    go(&mut window, &["press:cmd-n", &format!("holds:{place}"), "lets-go"]);
    has(&mut window, "place: new");
    let named = format!("project {name:?}");
    assert!(window.ids().unwrap().iter().any(|id| id.starts_with(&named)), "{:?}", window.ids());
}

fn favourites_stand_above_everything() {
    let mut window = window();
    go(&mut window, &["click:star-t-tree"]);
    has(&mut window, "\"Cache search results\"  favourite");
    go(&mut window, &["click:favourites"]);
    assert!(!window.ids().unwrap().iter().any(|id| id.starts_with("t-tree ")), "folded away");
    go(&mut window, &["click:favourites", "click:t-tree", "click:talk-more", "click:Remove from favourites"]);
    has_not(&mut window, "favourite");
}

fn history_is_deleted() {
    let mut window = window();
    // What Claude Code keeps itself.
    go(&mut window, &["click:earlier-game", "click:forget-s-past"]);
    has(&mut window, "front: forget [\"Why does the lobby flicker?\"]?");
    go(&mut window, &["click:forget-it"]);
    has(&mut window, "front: search: [] at 0");
    // A session goes with it, unless the person wants that part to stay.
    go(&mut window, &["press:escape", "click:t-tree", "click:talk-more", "click:Delete…"]);
    has(&mut window, "front: delete t-tree? everywhere");
    go(&mut window, &["click:also-kept"]);
    has_not(&mut window, "everywhere");
    go(&mut window, &["click:delete-it"]);
    has_not(&mut window, "Cache search results");
    // Everything that was settled at once.
    go(&mut window, &["right:env-#game", "click:Delete settled sessions…"]);
    has(&mut window, "front: clear 1 of game?");
    go(&mut window, &["click:clear-them"]);
    has_not(&mut window, "Upgrade to Rust");
}

fn a_key_is_asked_for_and_never_shown() {
    let mut window = window();
    go(&mut window, &["press:cmd-,", "click:kind-Accounts", "click:new-key"]);
    has(&mut window, "front: key for claude");
    go(&mut window, &["click:key-for-grok"]);
    has(&mut window, "front: key for grok");
    go(&mut window, &["click:key-itself", "type:xai-very-secret-0123456789", "press:enter", "wait:Nothing is kept in a preview"]);
    has_not(&mut window, "very-secret");
    go(&mut window, &["press:escape"]);
    has(&mut window, "front: settings: Accounts");
}

fn a_pull_request_is_shown_and_handed_to_the_agent() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Please sign me in", "press:enter", "wait:runs: false", "click:pull"]);
    go(&mut window, &["click:fix-checks", "press:enter", "wait:These checks of pull request #12 failed"]);
    // What others wrote stands in the message first, and is only sent by the person.
    go(&mut window, &["wait:runs: false", "click:fix-remarks"]);
    has_not(&mut window, "A name would say it");
    go(&mut window, &["press:enter", "wait:> Why is this `3`? A name would say it."]);
    go(&mut window, &["click:own-changes", "click:pull-side", "click:close-changes"]);
}

fn a_project_comes_from_github() {
    let mut window = window();
    go(&mut window, &["press:cmd-n", "click:project", "click:From GitHub…"]);
    has(&mut window, "front: clone into");
    go(&mut window, &["type:site", "click:repo-ann/site", "wait:Nothing is fetched in a preview"]);
    go(&mut window, &["press:escape", "press:cmd-,", "click:kind-GitHub", "click:clone"]);
    has(&mut window, "front: clone into");
}

fn servers_and_plugins_are_looked_after_in_the_settings() {
    let mut window = window();
    go(
        &mut window,
        &["press:cmd-,", "click:kind-Plugins", "click:new-server", "type:docs", "click:server-token", "type:very-secret"],
    );
    go(&mut window, &["press:enter", "wait:Nothing is changed in a preview"]);
    has_not(&mut window, "very-secret");
    go(&mut window, &["press:escape", "click:remove-server-docs"]);
    has(&mut window, "front: remove docs?");
    // What belongs to the account on claude.ai cannot be removed here.
    go(&mut window, &["press:escape"]);
    let ids = window.ids().unwrap();
    assert!(!ids.iter().any(|id| id.starts_with("remove-server-claude.ai")), "{ids:#?}");
    // What a plugin may do is said before it is there.
    go(&mut window, &["type:find install", "click:new-plugin", "type:style", "click:offer-formatter@official"]);
    has(&mut window, "front: new plugin Some(\"formatter@official\")");
    go(&mut window, &["click:install", "wait:Nothing is changed in a preview"]);
}

/// A page with a field and a button, as a small server gives it.
fn a_site() -> u16 {
    use std::io::{Read as _, Write as _};
    const PAGE: &str = r#"<title>Fruit</title><style>body{margin:0;font:20px sans-serif}input,button{display:block;width:100%;height:100px}</style>
        <input autofocus oninput="document.title = 'Typed ' + value"><button onclick="document.title = 'Pressed'">Order</button>"#;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 4096]);
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n";
            let _ = write!(stream, "{head}Content-Length: {}\r\n\r\n{PAGE}", PAGE.len());
        }
    });
    port
}

fn a_browser_is_used_by_the_agent_and_the_person() {
    if !kinwire::gui::has_browser() {
        return println!("no browser here, so this is not tried");
    }
    let site = format!("http://localhost:{}/", a_site());
    let mut window = window();
    go(&mut window, &["press:cmd-n", "type:Please sign me in", "press:enter", "wait:runs: false"]);
    // It opens by itself once the agent uses it.
    go(&mut window, &[&format!("agent:open {{\"url\":\"{site}\"}}"), "wait:browser: \"Fruit\" at", "wait:drawn: true"]);
    // The person clicks and types in the same page.
    go(&mut window, &["in:web-page,40,40", "press:x", "wait:\"Typed x\"", "in:web-page,40,150", "wait:\"Pressed\""]);
    go(&mut window, &["press:cmd-b"]);
    has(&mut window, "browser: \n");
    // Hidden by the person, it stays so while the agent goes on.
    go(&mut window, &["agent:read {}"]);
    has(&mut window, "browser: \n");
    go(&mut window, &["click:browser", "wait:\"Pressed\" at", "click:changes"]);
    has(&mut window, "browser: \n");
    // By its address, which has to be one of the web.
    go(&mut window, &["click:browser", "click:web-address", "press:cmd-a", "type:file:///etc/hosts", "press:enter"]);
    go(&mut window, &["wait:Only addresses with http"]);
    go(&mut window, &["click:web-address", "press:cmd-a", &format!("type:{site}"), "press:enter", "wait:\"Fruit\" at"]);
    // Its page goes with the session.
    go(&mut window, &["click:talk-more", "click:Delete…", "click:delete-it"]);
    has(&mut window, "browser: \n");
}

fn the_browser_is_turned_off_and_forgets() {
    let mut window = window();
    go(&mut window, &["press:cmd-,", "click:set-browser", "click:clear-web"]);
    has(&mut window, "front: forget the browser?");
    go(&mut window, &["click:forget-web", "wait:The browser has forgotten everything"]);
}

fn automations_begin_sessions_by_themselves() {
    let mut window = window();
    go(&mut window, &["click:automations", "click:first-plan", "click:plan-save"]);
    has(&mut window, "Say what the agent should do");
    go(&mut window, &["click:plan-name", "type:Look around", "click:plan-text", "type:Please sign me in"]);
    go(
        &mut window,
        &["click:plan-kind", "click:Again and again", "click:plan-every", "click:Every 30 minutes", "click:plan-save"],
    );
    has(&mut window, "place: automations\nfront: None");
    has(&mut window, "\"Look around\" on: true, Every { minutes: 30 }, runs: 0");
    // Not before its time, and then once.
    go(&mut window, &["later:29"]);
    has(&mut window, "runs: 0");
    go(&mut window, &["later:1", "wait:\"Look around\" Done"]);
    has(&mut window, "runs: 1");
    go(&mut window, &["later:300", "wait:runs: 2"]);
    // The run before it is out of the way then.
    has(&mut window, "\"Look around\" Done settled");
    let plan = window.ids().unwrap().into_iter().find_map(|id| Some(id.split(' ').next()?.strip_prefix("plan-on-")?.to_string()));
    let plan = plan.expect("its switch is there");
    go(&mut window, &[&format!("click:plan-on-{plan}"), "later:600"]);
    has(&mut window, "on: false, Every { minutes: 30 }, runs: 2");
    // Its last run is one press away, and it can be changed and deleted.
    // The notice of the last run can still lie over the page.
    go(&mut window, &["click:automations", &format!("click:plan-last-{plan}"), "wait:place: talk \"Look around\""]);
    has(&mut window, "This run of “Look around” began by itself");
    go(&mut window, &["press:cmd-k", "type:automations", "press:enter", &format!("click:plan-{plan}")]);
    go(
        &mut window,
        &["click:plan-kind", "click:On days at a time", "click:plan-time", "press:cmd-a", "type:25:00", "press:enter"],
    );
    has(&mut window, "Write the time as 09:00");
    go(&mut window, &["click:plan-time", "press:cmd-a", "type:7:15", "press:enter"]);
    has(&mut window, "At { hour: 7, minute: 15, days: 31 }");
    go(&mut window, &[&format!("click:plan-{plan}"), "click:plan-delete"]);
    has(&mut window, "automations: ");
    go(&mut window, &["click:drop-it"]);
    has(&mut window, "automations: \n");
}

fn main() {
    let tests: &[(&str, fn())] = &[
        ("a_question_stays_in_sight_in_a_small_window", a_question_stays_in_sight_in_a_small_window),
        ("what_comes_from_the_settings_goes_back_to_them", what_comes_from_the_settings_goes_back_to_them),
        ("a_session_begins_only_with_a_project", a_session_begins_only_with_a_project),
        ("everything_is_grey", everything_is_grey),
        ("a_terminal_keeps_its_colours_only_when_asked", a_terminal_keeps_its_colours_only_when_asked),
        ("a_session_works_asks_and_shows_what_it_changed", a_session_works_asks_and_shows_what_it_changed),
        ("a_long_answer_arrives_whole_and_its_end_is_in_sight", a_long_answer_arrives_whole_and_its_end_is_in_sight),
        ("writing_answers_what_it_asks", writing_answers_what_it_asks),
        (
            "messages_wait_while_it_works_and_come_back_when_it_is_stopped",
            messages_wait_while_it_works_and_come_back_when_it_is_stopped,
        ),
        ("what_goes_wrong_is_said_where_it_happened", what_goes_wrong_is_said_where_it_happened),
        ("sessions_are_settled_renamed_and_deleted", sessions_are_settled_renamed_and_deleted),
        ("a_choice_counts_for_the_next_message", a_choice_counts_for_the_next_message),
        ("the_context_is_shown_and_its_size_chosen", the_context_is_shown_and_its_size_chosen),
        ("graphs_of_computers_are_there_only_when_asked", graphs_of_computers_are_there_only_when_asked),
        ("roles_and_computers_are_kept_as_a_preset", roles_and_computers_are_kept_as_a_preset),
        ("clusters_are_made_and_servers_added_to_a_session", clusters_are_made_and_servers_added_to_a_session),
        ("everything_used_is_on_the_overview_until_it_is_turned_off", everything_used_is_on_the_overview_until_it_is_turned_off),
        ("the_window_looks_as_the_person_wants_it", the_window_looks_as_the_person_wants_it),
        ("an_app_is_used_only_with_leave_and_until_it_is_taken_back", an_app_is_used_only_with_leave_and_until_it_is_taken_back),
        ("a_terminal_runs_ends_and_starts_again", a_terminal_runs_ends_and_starts_again),
        ("what_was_begun_is_not_lost", what_was_begun_is_not_lost),
        ("quitting_asks_while_an_agent_works", quitting_asks_while_an_agent_works),
        ("messages_are_read_and_answered", messages_are_read_and_answered),
        ("computers_are_paired_and_forms_say_what_is_wrong", computers_are_paired_and_forms_say_what_is_wrong),
        ("settings_change_where_they_stand", settings_change_where_they_stand),
        ("everything_can_be_done_with_the_keyboard", everything_can_be_done_with_the_keyboard),
        ("nothing_there_and_little_room_are_fine", nothing_there_and_little_room_are_fine),
        ("search_finds_sessions_pages_and_what_was_said", search_finds_sessions_pages_and_what_was_said),
        ("commands_files_and_pictures_go_into_a_message", commands_files_and_pictures_go_into_a_message),
        ("commands_of_the_window_are_done_and_not_sent", commands_of_the_window_are_done_and_not_sent),
        ("sessions_of_other_programs_are_opened_here", sessions_of_other_programs_are_opened_here),
        ("another_computer_leads_and_does_its_part", another_computer_leads_and_does_its_part),
        ("agents_are_added_right_where_a_session_begins", agents_are_added_right_where_a_session_begins),
        (
            "an_older_kinwire_in_the_background_is_replaced_where_agents_are_added",
            an_older_kinwire_in_the_background_is_replaced_where_agents_are_added,
        ),
        ("an_app_without_its_command_says_so", an_app_without_its_command_says_so),
        ("agents_are_added_to_a_session_that_runs_already", agents_are_added_to_a_session_that_runs_already),
        ("a_computer_has_an_agent_for_messages", a_computer_has_an_agent_for_messages),
        ("thoughts_and_commands_stay_in_sight", thoughts_and_commands_stay_in_sight),
        ("agents_here_have_roles_as_well_and_more_than_one", agents_here_have_roles_as_well_and_more_than_one),
        ("work_for_another_computer_begins_here", work_for_another_computer_begins_here),
        ("computers_show_what_they_are_and_how_busy", computers_show_what_they_are_and_how_busy),
        ("other_agents_are_connected_and_work_here", other_agents_are_connected_and_work_here),
        ("an_environment_has_a_page_of_settings", an_environment_has_a_page_of_settings),
        ("changes_are_committed_from_the_window", changes_are_committed_from_the_window),
        ("a_session_has_a_terminal_and_the_sidebar_hides", a_session_has_a_terminal_and_the_sidebar_hides),
        ("computers_are_renamed_from_wherever_they_are_shown", computers_are_renamed_from_wherever_they_are_shown),
        ("nothing_is_lost_while_the_system_holds_the_window", nothing_is_lost_while_the_system_holds_the_window),
        ("two_sessions_are_open_side_by_side", two_sessions_are_open_side_by_side),
        ("environments_fold_and_stay_folded", environments_fold_and_stay_folded),
        ("lines_come_one_after_the_other_and_stay", lines_come_one_after_the_other_and_stay),
        ("an_issue_begins_a_session", an_issue_begins_a_session),
        ("text_is_marked_and_copied", text_is_marked_and_copied),
        ("a_command_of_an_answer_runs_in_the_terminal", a_command_of_an_answer_runs_in_the_terminal),
        ("files_are_dropped_anywhere_on_the_page", files_are_dropped_anywhere_on_the_page),
        ("favourites_stand_above_everything", favourites_stand_above_everything),
        ("history_is_deleted", history_is_deleted),
        ("a_key_is_asked_for_and_never_shown", a_key_is_asked_for_and_never_shown),
        ("a_pull_request_is_shown_and_handed_to_the_agent", a_pull_request_is_shown_and_handed_to_the_agent),
        ("a_project_comes_from_github", a_project_comes_from_github),
        ("a_browser_is_used_by_the_agent_and_the_person", a_browser_is_used_by_the_agent_and_the_person),
        ("the_browser_is_turned_off_and_forgets", the_browser_is_turned_off_and_forgets),
        ("automations_begin_sessions_by_themselves", automations_begin_sessions_by_themselves),
        ("servers_and_plugins_are_looked_after_in_the_settings", servers_and_plugins_are_looked_after_in_the_settings),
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
