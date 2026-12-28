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
    };
    Seen { address: address.into(), person: None, agent }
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
        locks: vec![lock("l-1", "src/net/mod.rs", "net@arch", false), lock("l-2", "server/src/very/deep/folder/with/a/long/name/session.rs", "api@mac", true)],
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
        },
        room_settings: vec![],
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

use KeyCode::{BackTab, Char, Down, Enter, Esc, Right, Tab as TabKey};

#[test]
fn the_overview_shows_everything_at_once() {
    let app = app(full());
    for (width, height) in [(130, 30), (80, 34)] {
        let text = screen(&app, width, height);
        for part in ["› mac", "this computer", "api", "lead", "arch", "Ben", "● online", "24 ms", "desk", "○ offline", "Locked files", "free in", "src/net/mod.rs", "12 min", "session.rs", "7777", "● waits for that computer"] {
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
    for data in [full(), long] {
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
    app.layers = vec![ask(Form::Welcome, "Welcome to Kinwire", "", vec![Field::new("This computer", ""), Field::new("Your name", "")])];
    write(&mut app, "My Mac");
    press(&mut app, &[TabKey]);
    write(&mut app, "Ann");
    assert!(press(&mut app, &[Enter]).is_empty());
    assert!(screen(&app, 90, 30).contains("such as my-mac"));
    press(&mut app, &[BackTab, KeyCode::Home, KeyCode::Delete]);
    let Some(Layer::Ask { fields, .. }) = app.layers.last_mut() else { panic!() };
    fields[0] = Field::new("This computer", "mac");
    assert!(matches!(&press(&mut app, &[Enter, Enter])[..], [Act::Name { device, person }] if device == "mac" && person == "Ann"));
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
    app.on(Event::Invited { code: format!("kinwire-{}", "A".repeat(300)), mine: false, rooms: vec!["game".into()] });
    let text = screen(&app, 90, 30);
    assert!(text.contains("kinwire-AAA") && text.contains("Works once, for 15 more min"), "{text}");
    assert!(matches!(&press(&mut app, &[Char('c')])[..], [Act::Copy(line)] if line.starts_with("kinwire join kinwire-")));
    fresh.peers.push(peer("arch", "Ben", false, true));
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
    assert!(screen(&app, 90, 30).contains("not a kinwire invite code"));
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
    press(&mut app, &[Down, Down, Down, Down, Enter]);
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
    press(&mut app, &[Char('3')]);
    let text = screen(&app, 100, 34);
    for part in ["Your name", "#game", "File locks", "Automatic", "Others name me as", "Not shared", "Ben on arch", "not named, as 7+ben@"] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
    let mut change = |row: Set, keys: &[KeyCode]| {
        app.row[2] = Some(Row::Set(row));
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
    assert!(screen(&app, 100, 34).contains("no account called ben"));
    press(&mut app, &[Enter]);
    app.on(answer(&app, Event::Github(Credit { name: "Ann".into(), email: "1+ann@users.noreply.github.com".into() })));
    assert!(screen(&app, 100, 34).contains("Share this name?"));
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
    press(&mut app, &[Char('2'), Enter]);
    assert!(screen(&app, 130, 30).contains("● waits for that computer  Run the benchmark"));
    app.on(Event::Letter(letter(1, "net@arch", "api", &"word ".repeat(2000), "handed")));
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
        assert_eq!(at(&["Kinwire", "mac   ", "arch   ", "desk   ", "Locked files", "Changed something", "↑↓ Move"]), 2);
        assert_eq!(at(&["api ", "web ", "net ", "src/net/mod.rs"]), 4);
        assert_eq!(at(&["this computer", "Ben", "yours", "#game", "#site"]), 20);
        assert_eq!(at(&["● online", "○ offline", "lead"]), 34);
        assert_eq!(at(&["›", "✓"]), 0);
        let end = |wanted: &str| text.lines().find_map(|l| l.find(wanted).map(|at| l[..at].chars().count() + wanted.chars().count())).unwrap();
        assert!(["24 ms", "free in", "12 min"].windows(2).all(|w| end(w[0]) == end(w[1])), "{text}");
    }
    let before = |app: &App| starts(&screen(app, 100, 40), &["mac", "Automatic", "Off", "Not shared"]);
    app.go(Tab::Settings);
    let still = before(&app);
    assert_eq!(still[1..], [Some(28); 3]);
    app.row[2] = Some(Row::Set(Set::Locks));
    app.settle();
    let text = screen(&app, 100, 40);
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
    app.row[2] = Some(Row::Set(Set::Me));
    app.settle();
    press(&mut app, &[Enter, Enter]);
    write(&mut app, "ann");
    assert_eq!(press(&mut app, &[Enter]).len(), 1);
    assert!(press(&mut app, &[Enter]).is_empty(), "a second press while waiting");
    let late = answer(&app, Event::Github(Credit { name: "Ann".into(), email: "1+ann@users.noreply.github.com".into() }));
    press(&mut app, &[Esc, Esc]);
    app.row[2] = Some(Row::Set(Set::Person));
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
    press(&mut app, &[Down, Down, Down, Enter, Enter]);
    press(&mut app, &[Char('2')]);
    assert!(matches!(press(&mut app, &[Enter])[..], [Act::Read(58)]));
    let number = app.ticket(&Act::Read(58));
    assert!(number > 0);
    app.on(Event::Answer(number, Box::new(Event::Letter(letter(58, "api", "tools@desk", "the whole text", "queued")))));
    assert!(screen(&app, 90, 30).contains("the whole text"));

    // A code arrives although help was opened and closed, and a message was read meanwhile.
    press(&mut app, &[Esc, Char('a')]);
    assert!(matches!(press(&mut app, &[Enter])[..], [Act::Invite { mine: true, .. }]));
    let invite = app.waiting.last().unwrap().0;
    press(&mut app, &[Char('?'), Esc]);
    assert_eq!(press(&mut app, &[Enter]).len(), 1);
    let read = app.waiting.last().unwrap().0;
    app.on(Event::Answer(read, Box::new(Event::Letter(letter(58, "api", "x", "read", "sent")))));
    press(&mut app, &[Esc]);
    assert_eq!(app.busy(), Some("Making a code"));
    app.on(Event::Answer(invite, Box::new(Event::Invited { code: "kinwire-abc".into(), mine: true, rooms: vec![] })));
    assert!(screen(&app, 90, 30).contains("kinwire join kinwire-abc") && app.busy().is_none());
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
    app.row[2] = Some(Row::Set(Set::Person));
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
        app.layers = vec![Layer::Reading { letter: letter(1, "net@arch", "api", &text, "handed"), scroll: 0 }];
        let start = Instant::now();
        screen(&app, 120, 40);
        assert!(start.elapsed() < Duration::from_millis(900), "{:?}", start.elapsed());
    }
}
