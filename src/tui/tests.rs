use super::*;
use crate::credit::CreditView;
use crate::locks::LockView;
use crate::net::PeerStatus;
use crate::node::{Seen, Settings};
use crate::wire::Agent;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn peer(name: &str, person: &str, mine: bool, online: bool) -> PeerStatus {
    PeerStatus {
        name: name.into(),
        person: person.into(),
        mine,
        readable: mine && online,
        rooms: if mine { vec![] } else { vec!["game".into()] },
        trust: mine.then_some(Level::Lead),
        paused: false,
        online,
        agents: 1,
        fingerprint: format!("{name}-key"),
        path: online.then(|| "direct, 24.1 ms".into()),
        problem: None,
    }
}

fn agent(address: &str, room: &str, level: Level, says: &str) -> Seen {
    let agent = Agent {
        name: address.split('@').next().unwrap().into(),
        room: Some(room.into()),
        working_on: (!says.is_empty()).then(|| says.into()),
        files: vec![],
        level,
        quiet: false,
        status: Default::default(),
        program: "claude".into(),
    };
    Seen { steps: vec![], address: address.into(), person: None, agent, session: None }
}

fn letter(seq: i64, from: &str, to: &str, text: &str, state: &str) -> Letter {
    Letter {
        seq,
        id: format!("m-{seq}"),
        from: from.into(),
        person: None,
        to: to.into(),
        room: Some("game".into()),
        reply_to: None,
        text: text.into(),
        sent_at: now() - (60 - seq) * 60_000,
        state: state.into(),
        note: String::new(),
        incoming: true,
        human: None,
        to_human: false,
        answer_to: if from.contains('@') { from.into() } else { to.into() },
        urgent: false,
        read_at: 0,
        readers: String::new(),
    }
}

fn full() -> Overview {
    let lock = |id: &str, path: &str, holder: &str, here| LockView {
        id: id.into(),
        room: "game".into(),
        path: path.into(),
        holder: holder.into(),
        person: None,
        here,
        why: Some("reworking the netcode".into()),
        since: now(),
        until: now() + 12 * 60_000 - 1000,
        auto: false,
        ignored: false,
        branch: None,
    };
    Overview {
        device: "mac".into(),
        person: "Ann".into(),
        fingerprint: "abc".into(),
        agents: vec![
            agent("api@mac", "game", Level::Lead, "Splitting the server into modules"),
            agent("web@mac", "site", Level::Member, ""),
            agent("net@arch", "game", Level::Member, "Reworking the netcode so that lag is hidden behind prediction"),
        ],
        peers: vec![peer("arch", "Ben", false, true), peer("desk", "Ann", true, false)],
        rooms: vec![("game".into(), "/work/game".into()), ("site".into(), "/work/site".into())],
        locks: vec![
            lock("l-1", "src/net/mod.rs", "net@arch", false),
            lock("l-2", "server/src/very/deep/folder/with/a/long/name/session.rs", "api@mac", true),
        ],
        claims: vec![],
        runs: vec![],
        jobs: vec![],
        helpers: vec![],
        clusters: vec![],
        has: vec![],
        waiting: vec![],
        speaks: 8,
        contact_waits: false,
        credits: vec![CreditView {
            computer: "arch".into(),
            person: "Ben".into(),
            credit: Credit { name: "Ben".into(), email: "7+ben@users.noreply.github.com".into() },
            allowed: false,
        }],
        settings: Settings {
            locks: "auto".into(),
            lock_minutes: 10,
            level: Level::Member,
            coauthor: "off".into(),
            coauthor_hours: 4,
            network: "public".into(),
            credit: None,
            lock_scope: "project".into(),
            receipts: true,
            keep_days: 30,
            quiet_until: 0,
            show_rooms: vec![],
            account_switch: "off".into(),
            account_spares: String::new(),
            account_models: String::new(),
            help: "off".into(),
            help_after: 10,
            contact: String::new(),
        },
        room_settings: vec![],
        last_paired: None,
        letters: vec![
            letter(50, "net@arch", "api", "Which port does the server use?", "handed"),
            letter(55, "api", "net@arch", "7777, set in config.toml", "sent"),
            letter(58, "api", "tools@desk", "Run the benchmark when you are back", "queued"),
        ],
    }
}

fn app(data: Overview) -> App {
    let mut app = App::new();
    app.color = true;
    app.on(Event::Data(Ok(Box::new(data))));
    app
}

fn screen(app: &App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| view::draw(app, frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let text = (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>().trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    if std::env::var_os("KINWIRE_SHOW").is_some() {
        println!("{text}\n{}", "=".repeat(width as usize));
    }
    text
}

fn press(app: &mut App, keys: &[KeyCode]) -> Vec<Act> {
    keys.iter().flat_map(|k| app.on(Event::Input(Input::Key(KeyEvent::new(*k, KeyModifiers::NONE))))).collect()
}

/// The answer to what the person is waiting for.
fn answer(app: &App, event: Event) -> Event {
    Event::Answer(app.waiting.last().expect("nothing is waited for").0, Box::new(event))
}

fn write(app: &mut App, text: &str) {
    app.on(Event::Input(Input::Paste(text.into())));
}

use KeyCode::{BackTab, Char, Down, Enter, Esc, Home, Right, Tab as TabKey};

#[test]
fn the_overview_shows_everything_at_once() {
    let app = app(full());
    for (width, height) in [(130, 30), (80, 34)] {
        let text = screen(&app, width, height);
        for part in [
            "› mac",
            "this computer",
            "api",
            "lead",
            "arch",
            "Ben",
            "● online",
            "24 ms",
            "desk",
            "○ offline",
            "Locked files",
            "free in",
            "src/net/mod.rs",
            "12 min",
            "session.rs",
            "7777",
            "● waits for that computer",
        ] {
            assert!(text.contains(part), "{width} wide, no {part}:\n{text}");
        }
    }
}

#[test]
fn every_size_draws_without_trouble() {
    let mut long = full();
    long.person = "Zoë 日本語 with a very long name".into();
    long.agents[0].agent.working_on = Some("日本語".repeat(60));
    long.letters[0].text = "x".repeat(300);
    for data in [full(), long, busy_room()] {
        for tab in Tab::ALL {
            let mut app = app(data.clone());
            app.go(tab);
            for layer in [None, Some(Layer::Help), Some(app.add_computer()), Some(welcome()), Some(room_form(Some(vec![])))] {
                app.layers = layer.into_iter().collect();
                for (width, height) in [(1, 1), (5, 3), (20, 8), (40, 12), (79, 24), (200, 60)] {
                    screen(&app, width, height);
                }
            }
        }
    }
    assert!(screen(&App::new(), 80, 24).contains("Connecting"));
}

#[test]
fn the_cursor_stays_on_its_row_while_the_list_changes() {
    let mut app = app(full());
    press(&mut app, &[Down, Down, Down]);
    assert_eq!(app.selected(), Some(&Row::Computer("arch".into())));
    let mut more = full();
    more.agents.insert(0, agent("new@mac", "game", Level::Member, ""));
    app.on(Event::Data(Ok(Box::new(more))));
    assert_eq!(app.selected(), Some(&Row::Computer("arch".into())));
    let mut fewer = full();
    fewer.peers.clear();
    fewer.agents.truncate(1);
    fewer.locks.clear();
    app.on(Event::Data(Ok(Box::new(fewer))));
    assert_eq!(app.selected(), Some(&Row::Agent("api@mac".into())));
    press(&mut app, &[KeyCode::End, KeyCode::Home, KeyCode::PageDown, KeyCode::PageUp]);
    assert_eq!(app.selected(), Some(&Row::Here));
}

#[test]
fn a_new_user_is_led_from_the_name_to_a_code() {
    let mut fresh = full();
    (fresh.device, fresh.peers, fresh.rooms, fresh.agents) = ("this-computer".into(), vec![], vec![], vec![]);
    let mut app = app(fresh.clone());
    assert!(screen(&app, 90, 30).contains("Welcome to Kinwire"));
    app.layers =
        vec![ask(Form::Welcome, "Welcome to Kinwire", "", vec![Field::new("This computer", ""), Field::new("Your name", "")])];
    write(&mut app, "My Mac");
    press(&mut app, &[TabKey]);
    write(&mut app, "Ann");
    assert!(press(&mut app, &[Enter]).is_empty());
    assert!(screen(&app, 90, 30).contains("such as my-mac"));
    press(&mut app, &[BackTab, KeyCode::Home, KeyCode::Delete]);
    let Some(Layer::Ask { fields, .. }) = app.layers.last_mut() else { panic!() };
    fields[0] = Field::new("This computer", "mac");
    assert!(
        matches!(&press(&mut app, &[Enter, Enter])[..], [Act::Name { device, person }] if device == "mac" && person == "Ann")
    );
    fresh.device = "mac".into();
    app.on(Event::Done(Ok("named".into())));
    app.on(Event::Data(Ok(Box::new(fresh.clone()))));
    assert!(screen(&app, 90, 30).contains("No other computers yet"));

    // Without a room, sharing first asks for the project folder.
    press(&mut app, &[Char('a'), Down, Enter]);
    assert!(screen(&app, 90, 30).contains("Link a project folder"));
    assert!(matches!(&press(&mut app, &[Enter, Enter])[..], [Act::LinkRoom { invite: Some(_), .. }]));
    let next = app.on(answer(&app, Event::Linked { room: "game".into(), invite: Some(vec![]) }));
    assert!(matches!(&next[..], [Act::Invite { mine: false, rooms }] if rooms == &["game"]));
    let code = ipc::Code { short: Some("k7f2-9qxm-4wtr".into()), long: format!("kinwire-{}", "A".repeat(300)) };
    assert!(app.on(Event::Invited { code, mine: false, rooms: vec!["game".into()] }).is_empty());
    let text = screen(&app, 90, 30);
    assert!(
        text.contains(" k7f2-9qxm-4wtr ") && !text.contains("kinwire-AAA") && text.contains("Works once, for 15 more min"),
        "{text}"
    );
    assert!(matches!(&press(&mut app, &[Char('c')])[..], [Act::Copy(line)] if line == "kinwire join k7f2-9qxm-4wtr"));
    assert!(matches!(&press(&mut app, &[Char('l')])[..], [Act::Copy(line)] if line.starts_with("kinwire join kinwire-AAA")));
    assert!(screen(&app, 90, 30).contains("kinwire-AAA"));
    assert!(press(&mut app, &[Char('l')]).is_empty());
    // One that was paired before is noticed as well, but not something from before the code was made.
    fresh.peers.push(peer("arch", "Ben", false, true));
    fresh.last_paired = Some(("arch".into(), now() - 60_000));
    app.on(Event::Data(Ok(Box::new(fresh.clone()))));
    assert!(screen(&app, 90, 30).contains("Works once"));
    fresh.last_paired = Some(("arch".into(), now()));
    app.on(Event::Data(Ok(Box::new(fresh))));
    assert!(screen(&app, 90, 30).contains("arch belongs to Ben"));
    press(&mut app, &[Enter]);
    assert!(app.layers.is_empty());
}

#[test]
fn joining_shows_who_asks_and_defaults_to_no() {
    let invite = |mine: bool| Invite {
        addr: iroh::EndpointAddr::new(iroh::SecretKey::generate().public()),
        secret: [7; 16],
        device: "arch\x1b[2J".into(),
        person: "Ben\nEvil".into(),
        mine,
        rooms: if mine { vec![] } else { vec!["game".into()] },
        expires: now() + 60_000,
    };
    let mut app = app(full());
    press(&mut app, &[Char('a'), Down, Down, Enter]);
    write(&mut app, "nonsense");
    press(&mut app, &[Enter]);
    assert!(screen(&app, 90, 30).contains("not a kinwire code"));
    press(&mut app, &[Esc, Enter]);
    write(&mut app, &format!("kinwire join {}\n", invite(false).encode().unwrap()));
    press(&mut app, &[Enter]);
    let text = screen(&app, 90, 30);
    assert!(text.contains("Work with Ben Evil?") && text.contains("Computer arch-2j") && text.contains("› No"), "{text}");
    assert!(press(&mut app, &[Enter]).is_empty());
    assert!(matches!(&press(&mut app, &[Enter, Down, Enter])[..], [Act::Join(_)]));
    let paired = Paired { name: "arch".into(), person: "Ben".into(), mine: false, unlinked_rooms: vec!["game".into()] };
    app.on(Event::Joined(paired));
    assert!(screen(&app, 90, 30).contains("Where is your copy of #game?"));
    press(&mut app, &[Enter]);
    app.on(answer(&app, Event::Linked { room: "game".into(), invite: None }));
    assert!(screen(&app, 90, 30).contains("arch belongs to Ben"));
}

#[test]
fn risky_choices_start_on_the_safe_answer() {
    let mut app = app(full());
    press(&mut app, &[Down, Down, Down, Enter]);
    assert!(screen(&app, 90, 30).contains("Ben, shares #game"));
    press(&mut app, &[Down, Down, Down, Down, Down, Enter]);
    assert!(screen(&app, 90, 30).contains("› Keep it"));
    assert!(press(&mut app, &[Enter]).is_empty());
    press(&mut app, &[KeyCode::Up, KeyCode::Up, Enter]);
    let text = screen(&app, 90, 30);
    assert!(text.contains("Never more say than mine (usual)") && text.contains("✓"), "{text}");
    for (down, level) in [(1, Level::Lead), (2, Level::Member)] {
        press(&mut app, &vec![Down; down]);
        press(&mut app, &[Enter]);
        let text = screen(&app, 90, 30);
        assert!(text.contains("Give agents of Ben more say?") && text.contains("› No, keep it"), "{text}");
        if level == Level::Member {
            assert!(matches!(&press(&mut app, &[Down, Enter])[..], [Act::SetTrust(who, Some(Level::Member))] if who == "arch"));
        } else {
            press(&mut app, &[Enter, KeyCode::Up]);
        }
    }
}

#[test]
fn settings_change_in_place() {
    let mut app = app(full());
    press(&mut app, &[Char('6')]);
    let text = screen(&app, 100, 46);
    for part in [
        "Your name",
        "#game",
        "File locks",
        "Automatic",
        "Others name me as",
        "Not shared",
        "Ben on arch",
        "not named, as 7+ben@",
    ] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
    let mut change = |row: Set, keys: &[KeyCode]| {
        app.row[Tab::Settings as usize] = Some(Row::Set(row));
        app.settle();
        format!("{:?}", press(&mut app, keys))
    };
    assert!(change(Set::Locks, &[Right]).contains(r#"Configure { key: "locks", value: "manual" }"#));
    assert!(change(Set::Locks, &[KeyCode::Left]).contains(r#"value: "off""#));
    assert!(change(Set::LockMinutes, &[Right]).contains(r#"value: "20""#));
    assert!(change(Set::Coauthor, &[Enter]).contains(r#"Coauthor("helped")"#));
    assert!(change(Set::Credit("arch".into()), &[Enter]).contains("allowed: true"));
    assert!(change(Set::Level, &[Right]).contains(r#"value: "lead""#));
    change(Set::Me, &[Enter, Enter]);
    write(&mut app, "ben");
    assert!(matches!(&press(&mut app, &[Enter])[..], [Act::FindGithub(name)] if name == "ben"));
    app.on(answer(&app, Event::Done(Err(anyhow::anyhow!("GitHub has no account called ben")))));
    assert!(screen(&app, 100, 46).contains("no account called ben"));
    press(&mut app, &[Enter]);
    app.on(answer(&app, Event::Github(Credit { name: "Ann".into(), email: "1+ann@users.noreply.github.com".into() })));
    assert!(screen(&app, 100, 46).contains("Share this name?"));
}

#[test]
fn trouble_is_said_and_can_be_fixed() {
    let mut app = app(full());
    app.on(Event::Data(Err(anyhow::anyhow!("kinwire is not running"))));
    assert!(screen(&app, 100, 30).contains("! kinwire is not running. Press s"));
    assert!(matches!(press(&mut app, &[Char('s')])[..], [Act::Start]));
    app.on(answer(&app, Event::Done(Err(anyhow::anyhow!("no room")))));
    app.on(Event::Data(Ok(Box::new(full()))));
    assert!(screen(&app, 100, 30).contains("Not done: no room"));
    press(&mut app, &[Char('4'), Enter]);
    assert!(screen(&app, 130, 30).contains("● waits for that computer  Run the benchmark"));
    app.on(Event::Letter(Box::new(letter(1, "net@arch", "api", &"word ".repeat(2000), "handed"))));
    press(&mut app, &[KeyCode::PageDown; 60]);
    assert!(screen(&app, 100, 30).contains("word"));
    press(&mut app, &[Esc, Char('q')]);
    assert!(app.quit);
}

/// The columns at which texts start, over all lines from `top` to `end`.
fn starts(text: &str, wanted: &[&str]) -> Vec<Option<usize>> {
    wanted.iter().map(|w| text.lines().find_map(|l| l.find(w).map(|at| l[..at].chars().count()))).collect()
}

#[test]
fn everything_stands_on_the_same_lines() {
    let mut app = app(full());
    app.on(Event::Done(Ok("Changed something".into())));
    for (width, height) in [(130, 32), (80, 34)] {
        let text = screen(&app, width, height);
        let at = |wanted: &[&str]| {
            let found = starts(&text, wanted);
            assert!(found.windows(2).all(|w| w[0] == w[1] && w[0].is_some()), "{wanted:?} at {found:?}:\n{text}");
            found[0].unwrap()
        };
        assert_eq!(at(&["Kinwire", "mac   ", "arch   ", "desk   ", "Locked files", "Changed something", "enter Settings"]), 2);
        assert_eq!(at(&["api ", "web ", "net ", "src/net/mod.rs"]), 4);
        assert_eq!(at(&["this computer", "Ben", "yours", "#game", "#site"]), 20);
        assert_eq!(at(&["● online", "○ offline", "lead"]), 34);
        assert_eq!(at(&["›", "✓"]), 0);
        let end = |wanted: &str| {
            text.lines().find_map(|l| l.find(wanted).map(|at| l[..at].chars().count() + wanted.chars().count())).unwrap()
        };
        assert!(["24 ms", "free in", "12 min"].windows(2).all(|w| end(w[0]) == end(w[1])), "{text}");
    }
    let before = |app: &App| starts(&screen(app, 100, 42), &["mac", "Automatic", "Off", "Not shared"]);
    app.go(Tab::Settings);
    let still = before(&app);
    assert_eq!(still[1..], [Some(28); 3]);
    app.row[Tab::Settings as usize] = Some(Row::Set(Set::Locks));
    app.settle();
    let text = screen(&app, 100, 42);
    assert!(text.contains("‹ Automatic ›") && before(&app) == still, "a value moved:\n{text}");
}

#[test]
fn dialogs_stand_in_the_middle_with_one_left_edge() {
    let mut app = app(full());
    press(&mut app, &[Char('a')]);
    for (width, height) in [(90, 30), (91, 31), (120, 40)] {
        let text = screen(&app, width, height);
        let line = |mark: char| text.lines().find(|l| l.contains(mark)).unwrap().chars().collect::<Vec<_>>();
        let top = line('╭');
        let (left, right) = (top.iter().position(|c| *c == '╭').unwrap(), top.iter().position(|c| *c == '╮').unwrap());
        assert_eq!(left, width as usize - 1 - right, "{text}");
        let first = text.lines().position(|l| l.contains('╭')).unwrap();
        let last = text.lines().position(|l| l.contains('╰')).unwrap();
        assert!(first.abs_diff(height as usize - 1 - last) <= 1, "{text}");
        let rows: Vec<&str> = text.lines().skip(first + 1).take(last - first - 1).collect();
        let inside = |l: &&str| l.split('│').nth(1).unwrap_or_default().trim().is_empty();
        assert!(rows.iter().take_while(|l| inside(l)).count() == rows.iter().rev().take_while(|l| inside(l)).count(), "{text}");
        let found = starts(&text, &["Add a computer ─", "One of mine", "I was sent"]);
        assert!(found[0].is_some() && found.windows(2).all(|w| w[0] == w[1]), "{found:?}\n{text}");
    }
}

#[test]
fn a_late_answer_changes_nothing_on_screen() {
    let mut app = app(full());
    app.go(Tab::Settings);
    app.row[Tab::Settings as usize] = Some(Row::Set(Set::Me));
    app.settle();
    press(&mut app, &[Enter, Enter]);
    write(&mut app, "ann");
    assert_eq!(press(&mut app, &[Enter]).len(), 1);
    assert!(press(&mut app, &[Enter]).is_empty(), "a second press while waiting");
    let late = answer(&app, Event::Github(Credit { name: "Ann".into(), email: "1+ann@users.noreply.github.com".into() }));
    press(&mut app, &[Esc, Esc]);
    app.row[Tab::Settings as usize] = Some(Row::Set(Set::Person));
    app.settle();
    press(&mut app, &[Enter]);
    app.on(late);
    assert!(matches!(app.layers.last(), Some(Layer::Ask { form: Form::Person, .. })));
    assert!(press(&mut app, &[Char(' '), Char('S')]).is_empty());

    // What was typed is still there after leaving the form.
    write(&mut app, "am");
    press(&mut app, &[Esc, Enter]);
    assert!(screen(&app, 90, 30).contains("Ann Sam"));
}

#[test]
fn rows_that_look_the_same_do_not_hold_the_cursor() {
    let mut twice = full();
    for _ in 0..5 {
        twice.agents.insert(0, agent("api@mac", "game", Level::Member, ""));
    }
    let mut app = app(twice.clone());
    press(&mut app, &[Down; 5]);
    app.on(Event::Data(Ok(Box::new(twice))));
    press(&mut app, &[Down; 2]);
    assert_eq!(app.selected(), Some(&Row::Agent("web@mac".into())));
}

#[test]
fn messages_open_and_codes_show_whatever_else_was_done() {
    let mut app = app(full());
    press(&mut app, &[Down, Down, Down, Enter, Down, Enter]);
    press(&mut app, &[Char('4')]);
    assert!(matches!(press(&mut app, &[Enter])[..], [Act::Read(58)]));
    let number = app.ticket(&Act::Read(58));
    assert!(number > 0);
    app.on(Event::Answer(number, Box::new(Event::Letter(Box::new(letter(58, "api", "tools@desk", "the whole text", "queued"))))));
    assert!(screen(&app, 90, 30).contains("the whole text"));

    // A code arrives although help was opened and closed, and a message was read meanwhile.
    press(&mut app, &[Esc, Char('a')]);
    assert!(matches!(press(&mut app, &[Enter])[..], [Act::Invite { mine: true, .. }]));
    let invite = app.waiting.last().unwrap().0;
    press(&mut app, &[Char('?'), Esc]);
    assert_eq!(press(&mut app, &[Enter]).len(), 1);
    let read = app.waiting.last().unwrap().0;
    app.on(Event::Answer(read, Box::new(Event::Letter(Box::new(letter(58, "api", "x", "read", "sent"))))));
    press(&mut app, &[Esc]);
    assert_eq!(app.busy(), Some("Making a code"));
    app.on(Event::Answer(
        invite,
        Box::new(Event::Invited {
            code: ipc::Code { short: Some("abcd-efgh-jkmn".into()), long: "kinwire-abc".into() },
            mine: true,
            rooms: vec![],
        }),
    ));
    assert!(screen(&app, 90, 30).contains("abcd-efgh-jkmn") && app.busy().is_none());
}

#[test]
fn ticked_rooms_go_into_the_invite_with_a_new_one() {
    let mut app = app(full());
    press(&mut app, &[Char('a'), Down, Enter, Char(' '), Down, Down, Enter]);
    assert!(matches!(&press(&mut app, &[Enter, Enter])[..], [Act::LinkRoom { invite: Some(rooms), .. }] if rooms == &["game"]));
    let next = app.on(answer(&app, Event::Linked { room: "third".into(), invite: Some(vec!["game".into()]) }));
    assert!(matches!(&next[..], [Act::Invite { rooms, .. }] if rooms == &["game", "third"]));
}

#[test]
fn an_old_draft_does_not_hide_a_new_value() {
    let mut app = app(full());
    app.go(Tab::Settings);
    app.row[Tab::Settings as usize] = Some(Row::Set(Set::Person));
    app.settle();
    press(&mut app, &[Enter]);
    write(&mut app, " Old");
    press(&mut app, &[Esc]);
    let mut renamed = full();
    renamed.person = "Anna".into();
    app.on(Event::Data(Ok(Box::new(renamed))));
    press(&mut app, &[Enter]);
    let Some(Layer::Ask { fields, .. }) = app.layers.last() else { panic!() };
    assert_eq!(fields[0].value(), "Anna");
}

#[test]
fn a_hostile_message_does_not_stall_the_screen() {
    let mut app = app(full());
    for text in ["e\u{301}".repeat(100) + &"\u{301}".repeat(32_000), "\n".repeat(65_500), "a ".repeat(32_000)] {
        app.layers = vec![Layer::Reading { letter: Box::new(letter(1, "net@arch", "api", &text, "handed")), scroll: 0 }];
        let start = Instant::now();
        screen(&app, 120, 40);
        assert!(start.elapsed() < Duration::from_millis(900), "{:?}", start.elapsed());
    }
}

fn select(app: &mut App, row: Row) {
    app.row[app.tab as usize] = Some(row);
    app.settle();
}

fn with_news() -> Overview {
    let mut d = full();
    let mut news = letter(59, "net@arch", "human", "Shall I merge it?", "handed");
    (news.to_human, news.person) = (true, Some("Ben".into()));
    let mut mine = letter(57, "human", "net@arch", "please add tests", "sent");
    (mine.incoming, mine.human, mine.read_at, mine.readers) = (false, Some("Ann".into()), now() - 120_000, "net".into());
    d.letters.extend([mine, news]);
    d
}

#[test]
fn a_person_writes_answers_and_deletes() {
    let mut app = app(with_news());
    let text = screen(&app, 130, 32);
    assert!(
        text.contains("Messages ●") && text.contains("net@arch → you  ● new") && text.contains("you → net@arch  ✓ read"),
        "{text}"
    );
    app.go(Tab::Messages);
    select(&mut app, Row::Letter(59));
    press(&mut app, &[Char('r')]);
    assert!(screen(&app, 90, 30).contains("To net@arch"));
    write(&mut app, "Yes,\nplease");
    app.on(Event::Input(Input::Key(KeyEvent::new(Enter, KeyModifiers::ALT))));
    press(&mut app, &[Char('!'), TabKey, Char(' ')]);
    assert!(screen(&app, 90, 30).contains("[x] Urgent"));
    let acts = press(&mut app, &[Enter]);
    assert!(
        matches!(&acts[..], [Act::Say { to: None, reply: Some(id), text, urgent: true }] if id == "m-59" && text == "Yes,\nplease\n!"),
        "{acts:?}"
    );
    assert!(press(&mut app, &[Enter]).is_empty(), "sent twice");
    app.on(answer(&app, Event::Done(Err(anyhow::anyhow!("too many messages")))));
    assert!(screen(&app, 90, 30).contains("too many messages") && app.layers.len() == 1);
    press(&mut app, &[Enter]);
    app.on(answer(&app, Event::Done(Ok("net@arch: delivered".into()))));
    assert!(app.layers.is_empty() && screen(&app, 90, 30).contains("✓ net@arch: delivered"));

    // What was typed for someone waits for them, and only for them.
    app.go(Tab::Overview);
    select(&mut app, Row::Agent("net@arch".into()));
    press(&mut app, &[Char('m'), Char('h'), Char('i'), Esc]);
    select(&mut app, Row::Agent("api@mac".into()));
    press(&mut app, &[Char('m')]);
    assert!(!screen(&app, 90, 30).contains("hi  "));
    press(&mut app, &[Esc]);
    select(&mut app, Row::Agent("net@arch".into()));
    press(&mut app, &[Char('m'), Char('!')]);
    assert!(
        matches!(&press(&mut app, &[Enter])[..], [Act::Say { to: Some(to), text, urgent: false, .. }] if to == "net@arch" && text == "hi!")
    );
    app.on(answer(&app, Event::Done(Ok("ok".into()))));

    select(&mut app, Row::Here);
    press(&mut app, &[Char('m')]);
    let text = screen(&app, 90, 30);
    assert!(text.contains("Everyone in #game") && text.contains("Ben on arch") && text.contains("api@mac"), "{text}");
    press(&mut app, &[Down, Down, Enter]);
    assert!(screen(&app, 90, 30).contains("To Ben on arch"));
    press(&mut app, &[Esc]);

    app.go(Tab::Messages);
    select(&mut app, Row::Letter(59));
    press(&mut app, &[Char('d')]);
    assert!(screen(&app, 90, 30).contains("› No"));
    assert!(matches!(press(&mut app, &[Down, Enter])[..], [Act::Forget(Forget::One { seq: 59 })]));
}

#[test]
fn quiet_history_and_rooms_are_set_in_place() {
    let mut d = full();
    d.settings.quiet_until = now() + 45 * 60_000 - 500;
    d.agents[1].agent.quiet = true;
    d.room_settings = vec![("game".into(), "locks".into(), "off".into())];
    let mut app = app(d);
    let text = screen(&app, 130, 32);
    assert!(text.contains("quiet, 45 min") && text.lines().any(|l| l.contains("web ") && l.contains("quiet")), "{text}");
    app.go(Tab::Settings);
    let text = screen(&app, 110, 44);
    for part in [
        "Quiet mode                45 min left",
        "Say when I read them      Yes",
        "Keep them for             30 days",
        "Delete messages",
        "Locks count               On every branch",
        "own lock settings",
    ] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
    let mut change = |row: Set, keys: &[KeyCode]| {
        select(&mut app, Row::Set(row));
        format!("{:?}", press(&mut app, keys))
    };
    assert!(change(Set::Quiet, &[Right]).contains("minutes: Some(120)"));
    assert!(change(Set::Quiet, &[KeyCode::Left]).contains("minutes: Some(30)"));
    assert!(change(Set::Receipts, &[Enter]).contains(r#"key: "receipts", value: "off""#));
    assert!(change(Set::LockScope, &[Enter]).contains(r#"key: "lock-scope", value: "branch""#));
    assert!(change(Set::KeepDays, &[Right]).contains(r#"value: "90""#));
    assert_eq!(change(Set::KeepDays, &[KeyCode::Left]), "[]", "older messages are deleted without a question");
    assert!(screen(&app, 90, 30).contains("Keep messages for 14 days only?") && screen(&app, 90, 30).contains("› No"));
    assert!(format!("{:?}", press(&mut app, &[Down, Enter])).contains(r#"value: "14""#));
    select(&mut app, Row::Set(Set::Forget));
    press(&mut app, &[Enter, Down, Down, Enter]);
    assert!(screen(&app, 90, 30).contains("Delete messages with arch?"));
    assert!(matches!(&press(&mut app, &[Down, Enter])[..], [Act::Forget(Forget::With { computer })] if computer == "arch"));
    select(&mut app, Row::Set(Set::Room("game".into())));
    press(&mut app, &[Enter]);
    assert!(screen(&app, 90, 30).contains("File locks: off"));
    press(&mut app, &[Down, Enter]);
    let text = screen(&app, 90, 30);
    assert!(text.lines().any(|l| l.contains("› Off") && l.contains("✓")), "{text}");
    assert!(
        format!("{:?}", press(&mut app, &[Char('k'), Char('k'), Char('k'), Enter]))
            .contains(r#"ConfigureRoom { room: "game", key: "locks", value: None }"#)
    );
}

#[test]
fn long_messages_wrap_while_typing_and_draw_at_any_size() {
    let mut app = app(with_news());
    select(&mut app, Row::Agent("net@arch".into()));
    press(&mut app, &[Char('m')]);
    write(&mut app, &format!("{}\n\n日本語 {}", "word ".repeat(60), "x".repeat(300)));
    for (width, height) in [(1, 1), (12, 6), (40, 12), (80, 24), (130, 40)] {
        screen(&app, width, height);
    }
    let text = screen(&app, 80, 40);
    assert!(text.lines().filter(|l| l.contains('│')).all(|l| !l.contains("wor │") && !l.contains("wo │")), "{text}");
    press(&mut app, &[KeyCode::Home, KeyCode::Left, KeyCode::End, KeyCode::Backspace]);
}

#[test]
fn drafts_go_to_the_right_person_and_are_never_lost() {
    let mut d = full();
    d.peers.push(peer("evil", "Ben", false, true));
    let mut app = app(d);
    for computer in ["arch", "evil"] {
        select(&mut app, Row::Computer(computer.into()));
        press(&mut app, &[Enter, Enter]);
        assert!(screen(&app, 90, 30).contains(&format!("To Ben on {computer}")));
        let Some(Layer::Write { text, .. }) = app.layers.last() else { panic!() };
        assert!(text.text.is_empty(), "a draft for the other Ben");
        press(&mut app, &[Char('h'), Char('i'), Esc]);
    }

    // Escape while it is being sent: kept until it has arrived.
    select(&mut app, Row::Agent("net@arch".into()));
    let text = |app: &mut App| {
        press(app, &[Char('m')]);
        let Some(Layer::Write { text, .. }) = app.layers.last() else { panic!() };
        let text = text.value();
        press(app, &[Esc]);
        text
    };
    press(&mut app, &[Char('m'), Char('y'), Char('o'), Enter]);
    let failed = answer(&app, Event::Done(Err(anyhow::anyhow!("too many messages"))));
    press(&mut app, &[Esc]);
    app.on(failed);
    assert_eq!(text(&mut app), "yo");
    press(&mut app, &[Char('m'), Enter]);
    let sent = answer(&app, Event::Done(Ok("delivered".into())));
    press(&mut app, &[Esc]);
    app.on(sent);
    assert_eq!(text(&mut app), "");
}

#[test]
fn a_message_on_its_way_is_not_sent_again() {
    let mut app = app(full());
    select(&mut app, Row::Agent("net@arch".into()));
    assert_eq!(press(&mut app, &[Char('m'), Char('y'), Char('o'), Enter]).len(), 1);
    let done = answer(&app, Event::Done(Ok("net@arch: delivered".into())));
    press(&mut app, &[Esc, Char('m')]);
    assert!(screen(&app, 90, 30).contains("Sending…"));
    assert!(press(&mut app, &[Enter, Char('!'), Enter]).is_empty(), "sent twice");
    app.on(done);
    assert!(app.layers.is_empty() && screen(&app, 90, 30).contains("✓ net@arch: delivered"));
    press(&mut app, &[Char('m')]);
    let Some(Layer::Write { text, .. }) = app.layers.last() else { panic!() };
    assert!(text.text.is_empty());
}

#[test]
fn a_short_code_is_typed_and_a_long_one_survives_messy_copying() {
    let invite = Invite {
        addr: iroh::EndpointAddr::new(iroh::SecretKey::generate().public()),
        secret: [7; 16],
        device: "arch".into(),
        person: "Ben".into(),
        mine: true,
        rooms: vec![],
        expires: now() + 60_000,
    };
    let long = invite.encode().unwrap();
    let mut app = app(full());
    press(&mut app, &[Char('a'), Down, Down, Enter]);
    write(&mut app, "K7F2 9qxm 4WTR");
    assert!(matches!(&press(&mut app, &[Enter])[..], [Act::OpenCode(code)] if code == "k7f29qxm4wtr"));
    assert!(screen(&app, 90, 30).contains("Looking for the other computer…"));
    app.on(answer(&app, Event::Done(Err(anyhow::anyhow!("no computer was found under that code")))));
    assert!(screen(&app, 90, 30).contains("no computer was found"));
    press(&mut app, &[Enter]);
    app.on(answer(&app, Event::Opened(long.clone())));
    assert!(screen(&app, 90, 30).contains("Is this your own computer?"));
    assert!(matches!(&press(&mut app, &[Down, Enter])[..], [Act::Join(code)] if *code == long));

    // As it comes out of a selection in a terminal: the command, borders, spaces and line breaks.
    let messy: String =
        long.as_bytes().chunks(40).map(|part| format!("  │   {}   │\r\n", String::from_utf8_lossy(part))).collect();
    for pasted in [messy.clone(), format!("│  kinwire join  │\n{messy}"), format!("kinwire join {long}\n")] {
        press(&mut app, &[Char('a'), Down, Down, Enter]);
        write(&mut app, &pasted);
        press(&mut app, &[Enter]);
        assert!(screen(&app, 90, 30).contains("Is this your own computer?"), "{pasted}");
        app.layers.clear();
    }

    // Where only the long one works, it is copied at once.
    let acts = app.on(Event::Invited { code: ipc::Code { short: None, long: long.clone() }, mine: true, rooms: vec![] });
    assert!(matches!(&acts[..], [Act::Copy(line)] if *line == format!("kinwire join {long}")));
    assert!(screen(&app, 90, 30).contains("✓ Copied"));
}

#[test]
fn escape_goes_back_and_then_quits() {
    let mut app = app(full());
    press(&mut app, &[Char('?')]);
    press(&mut app, &[Esc]);
    assert!(!app.quit && app.layers.is_empty());
    assert!(
        screen(&app, 130, 32).contains("esc Quit")
            && screen(&app, 60, 24).contains("esc Quit")
            && screen(&app, 24, 24).contains("esc Quit")
    );
    app.go(Tab::Settings);
    assert!(screen(&app, 80, 24).contains("esc Quit"));
    press(&mut app, &[Esc]);
    assert!(app.quit);
}

#[test]
fn quitting_does_not_throw_away_a_message() {
    let mut app = app(full());
    select(&mut app, Row::Agent("net@arch".into()));
    press(&mut app, &[Char('m'), Char('h'), Char('i'), Esc, Esc]);
    assert!(!app.quit && screen(&app, 110, 32).contains("! Your message to net@arch is not sent. Press esc again"));
    press(&mut app, &[Down, Esc]);
    assert!(!app.quit, "asked once, then something else was done");
    press(&mut app, &[Esc]);
    assert!(app.quit);
}

fn busy_room() -> Overview {
    use crate::runs::RunView;
    use crate::wire::{Check, Computer, Mark, Run};
    let claim = |key: &str, holder: &str, title: &str, here| LockView {
        id: format!("c-{key}"),
        path: key.into(),
        holder: holder.into(),
        why: Some(title.into()),
        here,
        since: now() - 7_200_000,
        ..full().locks[0].clone()
    };
    let mark = |computer, agent: &str, state: &str, note: &str| Mark {
        computer,
        agent: agent.into(),
        state: state.into(),
        note: (!note.is_empty()).then(|| note.into()),
        ..Mark::default()
    };
    let check = |text: &str, place: &str, after, running, results| Check {
        text: text.into(),
        place: place.into(),
        after,
        running,
        results,
    };
    let computer = |name: &str, system: &str| Computer { name: name.into(), system: Some(system.into()), gone: false };
    let run = Run {
        id: "t-abc234".into(),
        room: "game".into(),
        title: "Release 0.4".into(),
        by: "api".into(),
        commit: Some("3608fde1c2b4a5968778695a4b3c2d1e0f9a8b7c".into()),
        branch: Some("main".into()),
        age_seconds: 720,
        computers: vec![computer("mac", "mac"), computer("arch", "linux")],
        you: 0,
        checks: vec![
            check(
                "The app starts and shows the menu",
                "every",
                None,
                vec![],
                vec![mark(0, "api", "passed", ""), mark(1, "net", "passed", "")],
            ),
            check("The installer works on a clean system", "linux", None, vec![], vec![mark(1, "net", "failed", "exit code 1")]),
            check("Host a match", "mac", None, vec![mark(0, "api", "running", "")], vec![]),
            check("Join the match with the code", "@1", Some(3), vec![], vec![]),
            check("The sound is in time", "any", None, vec![], vec![]),
        ],
    };
    let theirs = Run {
        id: "t-xyz234".into(),
        title: "Netcode".into(),
        commit: None,
        computers: vec![computer("arch", "linux"), computer("mac", "mac")],
        you: 1,
        checks: vec![run.checks[4].clone()],
        ..run.clone()
    };
    Overview {
        claims: vec![
            claim("42", "api@mac", "Menu flickers on resize", true),
            claim("7", "net@arch", "Timeouts in the netcode", false),
        ],
        runs: vec![
            RunView {
                run,
                name: "t-abc234".into(),
                keeper: String::new(),
                foreign: vec![],
                person: None,
                here: true,
                connected: true,
            },
            RunView {
                run: theirs,
                name: "t-xyz234".into(),
                keeper: "arch".into(),
                foreign: vec!["arch".into()],
                person: Some("Ben".into()),
                here: false,
                connected: false,
            },
        ],
        ..full()
    }
}

fn github() -> Event {
    let issue = |number, title: &str| issues::Issue {
        number,
        title: title.into(),
        url: format!("https://github.com/x/game/issues/{number}"),
        ..Default::default()
    };
    let list = vec![
        issue(42, "Menu flickers on resize"),
        issue(51, "Sound is a frame late after the settings were changed while a match was running"),
        issues::Issue { pulls: vec![60], ..issue(48, "Crash when the host leaves") },
    ];
    Event::Issues(vec![
        ("game".into(), Ok(Issues { list, login: None })),
        ("site".into(), Err("this folder is not a GitHub repository".into())),
    ])
}

#[test]
fn issues_show_who_is_on_what() {
    let mut app = app(busy_room());
    let asked = press(&mut app, &[Char('2')]);
    assert!(matches!(&asked[..], [Act::Issues(rooms)] if rooms.len() == 2), "{asked:?}");
    assert!(screen(&app, 100, 30).contains("Asking GitHub"));
    assert!(press(&mut app, &[Down]).is_empty(), "GitHub is not asked again at once");
    app.on(github());
    for (width, height) in [(130, 32), (100, 30), (80, 24), (60, 24), (40, 20)] {
        let text = screen(&app, width, height);
        assert!(text.contains("#42") && text.contains("#51"), "{width}");
    }
    let text = screen(&app, 130, 32);
    let column =
        |needle: &str| text.lines().find(|l| l.contains(needle)).map(|l| l.chars().position(|c| matches!(c, '●' | '○'))).unwrap();
    assert!(
        text.contains("● api@mac")
            && text.contains("○ free")
            && text.contains("pull request #60 may close it")
            && text.contains("Not listed: this folder")
    );
    assert_eq!(column("#42"), column("#51"));
    let order: Vec<_> = app.issue_lines().iter().map(|l| l.key.clone()).collect();
    assert_eq!(order, ["7", "42", "51", "48"]);

    select(&mut app, Row::Issue("game".into(), "51".into(), 0));
    press(&mut app, &[Enter]);
    assert!(screen(&app, 100, 30).contains("Ask api@mac to take it"));
    let sent = press(&mut app, &[Enter]);
    assert!(
        matches!(&sent[..], [Act::Say { to: Some(to), text, .. }] if to == "api@mac" && text.contains("#51") && !text.contains("Sound")),
        "{sent:?}"
    );
    select(&mut app, Row::Issue("game".into(), "42".into(), 0));
    let freed = press(&mut app, &[Enter, Down, Enter]);
    assert!(matches!(&freed[..], [Act::Call(Request::BreakLock { id }, _)] if id == "c-42"), "{freed:?}");
    let web = Overview {
        agents: vec![agent("web@mac", "site", Level::Member, "")],
        claims: vec![LockView {
            path: "9".into(),
            holder: "web@mac".into(),
            why: Some("Blurry logo".into()),
            ..full().locks[0].clone()
        }],
        ..full()
    };
    let shown = self::app(web);
    assert!(screen(&shown, 130, 32).contains("Issue #9: Blurry logo"));
}

#[test]
fn tests_show_every_check_and_people_can_take_part() {
    let mut app = app(busy_room());
    press(&mut app, &[Char('3')]);
    for (width, height) in [(130, 32), (100, 30), (80, 24), (60, 24), (40, 20)] {
        assert!(screen(&app, width, height).contains("Release 0.4"), "{width}");
    }
    let text = screen(&app, 130, 32);
    for part in [
        "2 of 5 done",
        "every computer",
        "✓ mac passed, arch passed",
        "● failed on arch: “exit code 1”",
        "● api@mac is on it",
        "○ waits for 3",
        "○ to do",
        "arch is offline",
    ] {
        assert!(text.contains(part), "{part}");
    }
    let marks: Vec<_> = text
        .lines()
        .filter(|l| l.contains(" on it") || l.contains("waits for") || l.contains("exit code"))
        .map(|l| l.chars().position(|c| matches!(c, '●' | '○')))
        .collect();
    assert!(marks.windows(2).all(|w| w[0] == w[1]), "{marks:?}");

    // What only the other computer can do is only shown.
    select(&mut app, Row::Check("t-abc234".into(), 2));
    press(&mut app, &[Enter]);
    let text = screen(&app, 100, 30);
    assert!(text.contains("Skip it") && !text.contains("It passed"), "{text}");
    press(&mut app, &[Esc]);
    select(&mut app, Row::Check("t-abc234".into(), 3));
    let freed = press(&mut app, &[Enter, KeyCode::End, Down, Down, Enter]);
    assert!(matches!(&freed[..], [Act::Report { check: 3, state: "free", .. }]), "{freed:?}");
    select(&mut app, Row::Check("t-abc234".into(), 5));
    press(&mut app, &[Enter, Down, Enter]);
    assert!(screen(&app, 100, 30).contains("What went wrong?"));
    assert!(press(&mut app, &[Enter]).is_empty(), "a reason is needed");
    let said = press(&mut app, &[Char('n'), Char('o'), Enter]);
    assert!(matches!(&said[..], [Act::Report { check: 5, state: "fail", note: Some(note), .. }] if note == "no"), "{said:?}");
    app.on(Event::Answer(app.ticket(&said[0]), Box::new(Event::Done(Ok("Noted.".into())))));
    assert!(app.layers.is_empty());

    select(&mut app, Row::Run("t-abc234".into()));
    press(&mut app, &[Enter]);
    assert!(screen(&app, 100, 30).contains("2 of 5 done: 1 passed, 1 failed"));
    let gone = press(&mut app, &[Down, Enter, Down, Enter]);
    assert!(matches!(&gone[..], [Act::Call(Request::RemoveRun { .. }, _)]), "{gone:?}");
    select(&mut app, Row::Run("t-xyz234".into()));
    press(&mut app, &[Enter]);
    assert!(screen(&app, 100, 30).contains("arch keeps this test run") && matches!(app.layers.last(), Some(Layer::Note { .. })));
    press(&mut app, &[Esc, Char('n')]);
    assert!(screen(&app, 100, 30).contains("/work/game/TESTS.md"));
    let empty = {
        let mut app = self::app(full());
        press(&mut app, &[Char('3')]);
        app
    };
    assert!(screen(&empty, 100, 30).contains("No test runs yet") && screen(&empty, 100, 30).contains("n New test run"));
}

#[test]
fn the_overview_says_what_everyone_does_and_waits_for() {
    use crate::wire::Status;
    let status = |state: &str, doing: Option<&str>, waits: Option<&str>, minutes: u64| Status {
        state: state.into(),
        doing: doing.map(String::from),
        waits_for: waits.map(String::from),
        file: None,
        age_seconds: minutes * 60 + 5,
    };
    let mut data = full();
    data.agents[0].agent.status = status("works", Some("Splitting the server"), None, 3);
    data.agents[1].agent.status = status("idle", None, None, 125);
    data.agents[2].agent.status = status("waits", Some("Reworking the netcode"), Some("src/net/mod.rs (api@mac)"), 0);
    let mut app = app(data);
    let text = screen(&app, 130, 32);
    let line = |name: &str| text.lines().find(|l| l.trim_start_matches(['›', ' ', '✻']).starts_with(name)).unwrap().to_string();
    assert!(line("api").contains("● Splitting the server") && line("api").ends_with("3 min"), "{text}");
    assert!(line("web").contains("○") && line("web").contains("idle") && line("web").ends_with("2 h"));
    assert!(
        line("net").contains("● Reworking the netcode")
            && line("net").contains("waits for src/net/mod.rs (api@mac)")
            && line("net").ends_with("now")
    );
    let at = |name: &str| line(name).chars().position(|c| matches!(c, '●' | '○'));
    assert!(at("api") == at("web") && at("web") == at("net"));
    for (width, height) in [(80, 34), (60, 30)] {
        assert!(screen(&app, width, height).lines().any(|l| l.contains("net") && l.contains("● waits for src")), "{width}");
    }
    select(&mut app, Row::Agent("net@arch".into()));
    press(&mut app, &[Enter]);
    assert!(screen(&app, 100, 30).contains("Waiting since just now"));
}

#[test]
fn choices_are_in_sight_and_mean_what_they_say() {
    // Long notes above the choices do not push them out of the window.
    let mut data = busy_room();
    let long = "It took a while and then something odd was on the screen. ".repeat(3);
    for m in &mut data.runs[0].run.checks[0].results {
        m.note = Some(long.clone());
    }
    data.runs[0].run.checks[0].text = long.clone();
    let mut app = app(data);
    app.go(Tab::Tests);
    select(&mut app, Row::Check("t-abc234".into(), 1));
    press(&mut app, &[Enter]);
    assert!(screen(&app, 60, 16).contains("› It passed on mac"));

    // Two agents have claimed the same issue while their computers were apart.
    let mut data = busy_room();
    let mut second = data.claims[0].clone();
    (second.id, second.holder, second.here) = ("c-43".into(), "ui@arch".into(), false);
    data.claims.push(second);
    let mut app = self::app(data);
    press(&mut app, &[Char('2')]);
    select(&mut app, Row::Issue("game".into(), "42".into(), 1));
    assert_eq!(screen(&app, 100, 30).matches('›').count(), 1);
    let act = press(&mut app, &[Enter, Down, Enter]);
    assert!(matches!(&act[..], [Act::Call(Request::BreakLock { id }, _)] if id == "c-43"), "{act:?}");
}

#[test]
fn the_chosen_agent_is_shown_live() {
    use crate::node::Step;
    use crate::wire::Status;
    let step = |minutes: i64, state: &str, doing: &str, waits: &str| Step {
        at: now() - minutes * 60_000,
        state: state.into(),
        doing: (!doing.is_empty()).then(|| doing.into()),
        waits_for: (!waits.is_empty()).then(|| waits.into()),
    };
    let mut data = busy_room();
    let api = &mut data.agents[0];
    api.agent.status =
        Status { state: "works".into(), file: Some("src/server.rs".into()), age_seconds: 185, ..Status::default() };
    api.steps = vec![
        step(20, "idle", "", ""),
        step(9, "waits", "", "src/net.rs (net@arch)"),
        step(6, "works", "Editing src/net.rs", ""),
        step(3, "works", "Editing src/server.rs", ""),
    ];
    let mut app = app(data.clone());
    let before = screen(&app, 100, 34);
    assert!(before.contains("Messages\n") || before.contains("7777"));
    select(&mut app, Row::Agent("api@mac".into()));
    let text = screen(&app, 100, 34);
    for part in [
        "api@mac",
        "● At work for 3 min",
        "Splitting the server into modules",
        "#42 Menu flickers on resize",
        "src/server.rs",
        "Editing src/net.rs",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    let line = |text: &str| text.lines().position(|l| l.contains("Locked files"));
    assert_eq!(line(&before), line(&text), "nothing moves when an agent is chosen");
    press(&mut app, &[Enter]);
    for (width, height) in [(130, 40), (80, 34)] {
        let text = screen(&app, width, height);
        for part in ["Waited for src/net.rs (net@arch)", "9 min", "Host a match (Release 0.4)", "› Read the whole session"] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        let at: Vec<_> = ["● At work", "#42 Menu", "Waited for"]
            .iter()
            .filter_map(|w| text.lines().filter(|l| l.contains('│')).find_map(|l| l.find(w).map(|at| l[..at].chars().count())))
            .collect();
        assert!(at.windows(2).all(|w| w[0] == w[1]), "{at:?}");
    }
    // It goes on while the page is open, and the choices stay where they are.
    press(&mut app, &[Down]);
    data.agents[0].agent.status =
        Status { state: "waits".into(), waits_for: Some("its user to allow something".into()), ..Status::default() };
    app.on(Event::Data(Ok(Box::new(data.clone()))));
    let text = screen(&app, 100, 34);
    assert!(
        text.contains("● Waiting since just now")
            && text.contains("its user to allow something")
            && text.contains("› Write to it")
    );
    data.agents.remove(0);
    app.on(Event::Data(Ok(Box::new(data))));
    assert!(screen(&app, 100, 34).contains("not open any more"));
}

#[test]
fn remote_control_asks_before_it_goes_on() {
    let mut app = app(full());
    app.go(Tab::Settings);
    select(&mut app, Row::Set(Set::Remote));
    assert!(screen(&app, 100, 46).contains("As Claude Code decides"));
    press(&mut app, &[Enter]);
    assert!(screen(&app, 100, 46).contains("claude.ai/code"));
    assert!(press(&mut app, &[Enter]).is_empty(), "the safe answer comes first");
    assert!(matches!(press(&mut app, &[Enter, Down, Enter])[..], [Act::Remote(true)]));
    app.on(Event::Remote(Ok(Some(true))));
    assert!(screen(&app, 100, 46).contains("On for new sessions"));
    assert!(matches!(press(&mut app, &[Enter])[..], [Act::Remote(false)]));
}

fn click(app: &mut App, size: (u16, u16), what: &str) -> Vec<Act> {
    let text = screen(app, size.0, size.1);
    let (y, line) = text.lines().enumerate().find(|(_, l)| l.contains(what)).unwrap_or_else(|| panic!("no {what}:\n{text}"));
    let x = line[..line.find(what).unwrap()].chars().count();
    mouse(app, MouseEventKind::Down(MouseButton::Left), x as u16, y as u16)
}

fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) -> Vec<Act> {
    app.on(Event::Input(Input::Mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE })))
}

#[test]
fn everything_can_be_done_with_the_mouse() {
    let size = (130, 40);
    let mut app = app(busy_room());
    click(&mut app, size, "Settings");
    assert_eq!(app.tab, Tab::Settings);
    click(&mut app, size, "Overview");
    click(&mut app, size, "net  ");
    assert_eq!(app.selected(), Some(&Row::Agent("net@arch".into())));
    assert!(app.layers.is_empty(), "the first click only chooses");
    click(&mut app, size, "net  ");
    assert!(matches!(app.layers.last(), Some(Layer::Agent { .. })));
    click(&mut app, size, "─ net@arch ─");
    let depth = app.layers.len();
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 1, 1);
    assert_eq!((depth, app.layers.len()), (1, 0), "a click beside it closes it, one inside does not");

    // Buttons at the bottom, choices, ticks and fields.
    click(&mut app, size, "a Add computer");
    click(&mut app, size, "Someone else");
    click(&mut app, size, "[ ] #site");
    assert!(screen(&app, size.0, size.1).contains("[x] #site"));
    assert!(matches!(&click(&mut app, size, "enter Continue")[..], [Act::Invite { mine: false, rooms }] if rooms == &["site"]));
    app.layers = vec![welcome()];
    let text = screen(&app, size.0, size.1);
    let y = text.lines().position(|l| l.contains("Your name")).unwrap() as u16 + 1;
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 60, y);
    write(&mut app, "Ann");
    assert!(matches!(app.layers.last(), Some(Layer::Ask { at: 1, .. })));
    mouse(&mut app, MouseEventKind::ScrollUp, 60, y);
    assert!(matches!(app.layers.last(), Some(Layer::Ask { at: 1, .. })), "the wheel does not leave a field");

    app.layers.clear();
    app.go(Tab::Messages);
    let first = app.selected().cloned();
    mouse(&mut app, MouseEventKind::ScrollDown, 10, 10);
    assert_ne!(app.selected().cloned(), first);
    // A click where nothing is does nothing, and a window without a drawing has nothing to click.
    assert!(mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 129, 39).is_empty() && app.layers.is_empty());
}

#[test]
fn only_the_chosen_rooms_are_shown() {
    let size = (130, 40);
    let mut app = app(busy_room());
    app.on(github());
    assert!(screen(&app, 130, 40).contains("All projects"));
    click(&mut app, size, "All projects");
    let kept = press(&mut app, &[Down, Down, Enter]);
    assert!(matches!(&kept[..], [Act::Call(Request::Configure { key, value }, _)] if key == "show-rooms" && value == "site"));
    assert!(screen(&app, 130, 40).contains("[x] #site"), "it stays open for more");
    press(&mut app, &[Esc]);
    let text = screen(&app, 130, 40);
    assert!(text.contains("web") && !text.contains("net@arch") && !text.contains("src/net/mod.rs"), "{text}");
    assert!(!text.contains("arch  "), "a person who does not share the room");
    app.go(Tab::Tests);
    assert!(screen(&app, 130, 40).contains("No test runs yet"));
    app.go(Tab::Issues);
    assert!(app.issue_lines().is_empty() && !screen(&app, 130, 40).contains("#game"));
    app.go(Tab::Settings);
    assert!(screen(&app, 130, 46).contains("#game"), "settings are about everything");
    press(&mut app, &[Char('f'), Down, Enter, Esc]);
    app.go(Tab::Overview);
    assert!(app.rows().contains(&Row::Agent("web@mac".into())) && app.rows().contains(&Row::Agent("api@mac".into())));
    press(&mut app, &[Char('f'), Down, Down, Enter, Esc]);
    assert_eq!(app.only(), ["game"]);
    // It stays while new data comes. When none of the rooms is there any more, everything is shown, until one is back.
    app.on(Event::Data(Ok(Box::new(busy_room()))));
    assert!(!app.rows().contains(&Row::Agent("web@mac".into())) && app.rows().contains(&Row::Agent("api@mac".into())));
    let mut other = busy_room();
    (other.rooms, other.runs) = (vec![("site".into(), "/work/site".into())], vec![]);
    other.agents.retain(|a| a.agent.room.as_deref() == Some("site"));
    app.on(Event::Data(Ok(Box::new(other))));
    assert!(app.only().is_empty() && app.rows().contains(&Row::Agent("web@mac".into())));
    app.on(Event::Data(Ok(Box::new(busy_room()))));
    assert_eq!(app.only(), ["game"]);
    press(&mut app, &[Char('f'), Enter, Esc]);
    assert!(screen(&app, 130, 40).contains("All projects"));

    // Opened again, it is as it was left, and a room that came since is counted.
    let mut kept = busy_room();
    kept.rooms.push(("tools".into(), "/work/tools".into()));
    kept.settings.show_rooms = vec!["game".into(), "site".into()];
    assert!(screen(&self::app(kept), 130, 40).contains("2 of 3 projects"));
}

#[test]
fn a_whole_session_can_be_read() {
    let piece = |who: &str, text: &str| Piece { who: who.into(), text: text.into() };
    let page =
        |start, end, pieces| Event::Page { address: "api@mac".into(), back: start < 500, page: Ok(Page { start, end, pieces }) };
    let mut app = app(busy_room());
    select(&mut app, Row::Agent("net@arch".into()));
    assert!(press(&mut app, &[Char('v')]).is_empty() && app.layers.is_empty(), "not another person's");
    select(&mut app, Row::Agent("api@mac".into()));
    let asked = press(&mut app, &[Enter, Enter]);
    assert!(
        matches!(&asked[..], [Act::Usage, Act::Session { address, at: None, back: true }] if address == "api@mac"),
        "{asked:?}"
    );
    assert!(screen(&app, 100, 30).contains("Opening"));
    let long: String = (0..40).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
    let more = app.on(Event::Page {
        address: "api@mac".into(),
        back: true,
        page: Ok(Page {
            start: 300,
            end: 900,
            pieces: vec![
                piece("you", "Fix the menu"),
                piece("tool", "Bash  cargo test"),
                piece("result", &long),
                piece("claude", "Done, it works."),
            ],
        }),
    });
    let text = screen(&app, 100, 30);
    for part in ["api@mac", "› Fix the menu", "● Bash  cargo test", "line 3", "… 36 more lines", "Done, it works."] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    assert!(!text.contains("line 5"));
    // Everything is in sight, so what came before is asked for, but only once.
    assert!(matches!(&more[..], [Act::Session { at: Some(300), back: true, .. }]), "{more:?}");
    assert!(press(&mut app, &[Char('e')]).is_empty());
    app.on(page(0, 300, vec![piece("you", "The very beginning")]));
    assert!(screen(&app, 100, 30).contains("Done, it works.") && !screen(&app, 100, 30).contains("very beginning"));
    press(&mut app, &[Home]);
    let text = screen(&app, 100, 30);
    assert!(text.contains("The very beginning") && text.contains("Beginning"), "{text}");
    // New text does not move what is being read.
    app.on(page(900, 950, vec![piece("claude", "And one more thing.")]));
    assert!(screen(&app, 100, 30).contains("The very beginning"));
    press(&mut app, &[KeyCode::End]);
    assert!(screen(&app, 100, 30).contains("And one more thing.") && screen(&app, 100, 30).contains("Live"));
    mouse(&mut app, MouseEventKind::ScrollUp, 10, 10);
    assert!(screen(&app, 100, 30).contains("3 lines further down"));
    press(&mut app, &[Char('m')]);
    assert!(screen(&app, 100, 30).contains("To api@mac"));
    press(&mut app, &[Esc]);
    assert!(matches!(app.layers.last(), Some(Layer::Session)));
    for (width, height) in [(1, 1), (20, 6), (60, 12)] {
        screen(&app, width, height);
    }
    click(&mut app, (100, 30), "esc Back");
    assert!(app.layers.is_empty());
}

fn used() -> Vec<(String, Usage)> {
    use crate::wire::{Plan, Window};
    let spent = |agent: &str, room: &str, context, window, output| Spent {
        agent: agent.into(),
        room: Some(room.into()),
        model: "m".into(),
        context,
        window,
        input: 1_240_000,
        cached: 33_000_000,
        output,
    };
    let window = |used_percentage, minutes: i64| Some(Window { used_percentage, resets_at: now() / 1000 + minutes * 60 });
    let plan = |login: &str, five_hour, seven_day, age: i64| Plan {
        login: login.into(),
        five_hour,
        seven_day,
        seen_at: now() - age * 60_000,
        ..Plan::default()
    };
    vec![
        (
            "mac".into(),
            Usage {
                sessions: vec![spent("api", "game", 84_200, Some(200_000), 34_000), spent("web", "site", 950, None, 12)],
                plans: vec![plan("", window(42.0, 80), window(96.0, 4400), 0)],
            },
        ),
        ("desk".into(), Usage { sessions: vec![], plans: vec![plan("work", window(80.0, -5), None, 300)] }),
    ]
}

#[test]
fn usage_shows_tokens_and_what_is_left_of_the_plan() {
    let size = (130, 40);
    let mut app = app(busy_room());
    assert!(screen(&app, 80, 24).contains("Usage"));
    click(&mut app, size, "Usage");
    assert!(app.on(Event::Limits(Ok(false))).is_empty(), "asked once already");
    assert!(screen(&app, 130, 40).contains("Counting"));
    let first = vec![("mac".to_string(), Usage { plans: vec![], ..used().remove(0).1 })];
    app.on(Event::Usage(first));
    click(&mut app, size, "l Show plan limits");
    assert!(screen(&app, 130, 40).contains("status line of Claude Code"));
    assert!(matches!(&press(&mut app, &[Down, Enter])[..], [Act::Limits(true)]));

    app.on(Event::Limits(Ok(true)));
    app.on(Event::Usage(used()));
    let text = screen(&app, 130, 40);
    let parts = ["42%", "resets in 1 h 20 min", "96%", "resets in 3 days", "84k of 200k", "1.2M", "33.0M", "34k", "950"];
    for part in parts.into_iter().chain(["✻ Claude Code, work", "started anew", "No tokens used"]) {
        assert!(text.contains(part), "{part}\n{text}");
    }
    assert!(!text.contains("Show plan limits") && !text.contains("80%"), "{text}");
    for (width, height) in [(1, 1), (20, 8), (60, 20), (80, 24), (100, 30)] {
        screen(&app, width, height);
    }
    assert!(screen(&app, 80, 24).contains("84k of 200k"));

    press(&mut app, &[Enter]);
    assert!(screen(&app, 130, 40).contains("84k of 200k in context, 34k written in all"));
    press(&mut app, &[Esc, Char('f'), Down, Down, Enter, Esc]);
    let text = screen(&app, 130, 40);
    assert!(!text.contains("84k of 200k") && text.contains("950") && text.contains("42%"), "{text}");

    press(&mut app, &[Char('6')]);
    select(&mut app, Row::Set(Set::Limits));
    assert!(screen(&app, 130, 50).contains("Shown on the Usage page"));
    assert!(matches!(&press(&mut app, &[Enter])[..], [Act::Limits(false)]));
}

#[test]
fn a_room_can_have_an_agent_and_account_of_its_own() {
    let mut app = app(busy_room());
    app.go(Tab::Settings);
    select(&mut app, Row::Set(Set::Room("game".into())));
    click(&mut app, (130, 50), "enter Change");
    click(&mut app, (130, 50), "Opens with: ✻ Claude Code");
    let text = screen(&app, 130, 50);
    assert!(text.contains("◉ Ollama (not running)") && text.contains("≡ LM Studio (not running)"), "{text}");
    click(&mut app, (130, 50), "+ Another account");
    let text = screen(&app, 130, 50);
    assert!(text.contains("⊘ Grok Build") && !text.contains("▲ Antigravity"), "one with a single account:\n{text}");
    click(&mut app, (130, 50), "⬡ Codex");
    write(&mut app, "work");
    let act = press(&mut app, &[Enter]);
    assert!(
        matches!(&act[..], [Act::Call(Request::ConfigureRoom { room, key, value: Some(name) }, _)] if room == "game" && key == "account" && name == "codex/work"),
        "{act:?}"
    );
    let mut data = busy_room();
    data.room_settings = vec![("game".into(), "account".into(), "grok/work".into())];
    let mut app = self::app(data);
    app.go(Tab::Settings);
    let text = screen(&app, 130, 50);
    assert!(text.contains(", ⊘ Grok Build, work") && !text.contains("own lock settings"), "{text}");
    select(&mut app, Row::Set(Set::Room("site".into())));
    press(&mut app, &[Enter]);
    click(&mut app, (130, 50), "Opens with: ✻ Claude Code");
    assert!(screen(&app, 130, 50).contains("⊘ Grok Build, work"), "one that another room uses is offered");
}

#[test]
fn every_agent_shows_what_it_runs_in() {
    let mut data = full();
    for (n, program) in ["codex", "antigravity", ""].into_iter().enumerate() {
        data.agents[n].agent.program = program.into();
    }
    let mut app = app(data);
    for size in [(130, 40), (80, 40)] {
        let text = screen(&app, size.0, size.1);
        let line = |name: &str| text.lines().find(|l| l.contains(name)).unwrap().to_string();
        assert!(line(" api ").starts_with("  ⬡ api") && line(" web ").starts_with("  ▲ web"), "{text}");
        assert!(line(" net ").starts_with("    net"), "an older computer does not say:\n{text}");
    }
    assert!(!app.readable("api@mac") && app.readable("net@mac"));
    select(&mut app, Row::Agent("api@mac".into()));
    press(&mut app, &[Enter]);
    assert!(screen(&app, 130, 40).contains("⬡ Codex"));
}

#[test]
fn settings_can_reach_account_switch() {
    let mut app = app(full());
    app.go(Tab::Settings);
    let text = screen(&app, 130, 50);
    assert!(
        text.contains("Account switch")
            && text.contains("Off")
            && text.contains("Spare accounts")
            && text.contains("Models to switch to"),
        "{text}"
    );
    select(&mut app, Row::Set(Set::AccountSwitch));
    press(&mut app, &[Enter]);
    let menu = screen(&app, 130, 50);
    assert!(
        menu.contains("When a limit is hit") && menu.contains("When near a limit") && menu.contains("A custom amount"),
        "{menu}"
    );
    let act = click(&mut app, (130, 50), "When a limit is hit");
    assert!(
        matches!(&act[..], [Act::Call(Request::Configure { key, value }, _)] if key == "account-switch" && value == "hit"),
        "{act:?}"
    );
    select(&mut app, Row::Set(Set::AccountSpares));
    press(&mut app, &[Enter]);
    let ticks = screen(&app, 130, 50);
    assert!(ticks.contains("Spare accounts") && ticks.contains("Tick the accounts"), "{ticks}");
    press(&mut app, &[Esc]);
    select(&mut app, Row::Set(Set::Room("game".into())));
    press(&mut app, &[Enter]);
    assert!(screen(&app, 130, 50).contains("Account switch: as in the other projects"));
}
