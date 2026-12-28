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
    let code = ipc::Code { short: Some("k7f2-9qxm-4wtr".into()), long: format!("kinwire-{}", "A".repeat(300)) };
    assert!(app.on(Event::Invited { code, mine: false, rooms: vec!["game".into()] }).is_empty());
    let text = screen(&app, 90, 30);
    assert!(text.contains(" k7f2-9qxm-4wtr ") && !text.contains("kinwire-AAA") && text.contains("Works once, for 15 more min"), "{text}");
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
    press(&mut app, &[Char('3')]);
    let text = screen(&app, 100, 46);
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
    press(&mut app, &[Char('2'), Enter]);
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
    press(&mut app, &[Down, Down, Down, Enter, Down, Enter]);
    press(&mut app, &[Char('2')]);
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
    app.on(Event::Answer(invite, Box::new(Event::Invited { code: ipc::Code { short: Some("abcd-efgh-jkmn".into()), long: "kinwire-abc".into() }, mine: true, rooms: vec![] })));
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
    assert!(text.contains("Messages ●") && text.contains("net@arch → you  ● new") && text.contains("you → net@arch  ✓ read"), "{text}");
    app.go(Tab::Messages);
    select(&mut app, Row::Letter(59));
    press(&mut app, &[Char('r')]);
    assert!(screen(&app, 90, 30).contains("To net@arch"));
    write(&mut app, "Yes,\nplease");
    app.on(Event::Input(Input::Key(KeyEvent::new(Enter, KeyModifiers::ALT))));
    press(&mut app, &[Char('!'), TabKey, Char(' ')]);
    assert!(screen(&app, 90, 30).contains("[x] Urgent"));
    let acts = press(&mut app, &[Enter]);
    assert!(matches!(&acts[..], [Act::Say { to: None, reply: Some(id), text, urgent: true }] if id == "m-59" && text == "Yes,\nplease\n!"), "{acts:?}");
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
    assert!(matches!(&press(&mut app, &[Enter])[..], [Act::Say { to: Some(to), text, urgent: false, .. }] if to == "net@arch" && text == "hi!"));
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
    for part in ["Quiet mode                45 min left", "Say when I read them      Yes", "Keep them for             30 days", "Delete messages", "Locks count               On every branch", "own lock settings"] {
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
    assert!(format!("{:?}", press(&mut app, &[Char('k'), Char('k'), Char('k'), Enter])).contains(r#"ConfigureRoom { room: "game", key: "locks", value: None }"#));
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
    let messy: String = long.as_bytes().chunks(40).map(|part| format!("  │   {}   │\r\n", String::from_utf8_lossy(part))).collect();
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
    assert!(screen(&app, 130, 32).contains("esc Quit") && screen(&app, 60, 24).contains("esc Quit") && screen(&app, 24, 24).contains("esc Quit"));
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
