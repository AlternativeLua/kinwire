use super::{App, Field, Hit, Layer, Reader, Row, Set, Tab};
use crate::locks::issue_name;
use crate::node::{Letter, Overview, Seen, Settings, held_until};
use crate::providers;
use crate::runs::{self, Standing};
use crate::wire::{Level, Spent, Window, now};
use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Constraint, Layout, Margin, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use std::cell::RefCell;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Where all text begins. What marks a line hangs in this margin, so it never moves the text.
const EDGE: u16 = 2;
/// The lines everything on the overview stands on.
const INDENT: usize = 2;
const SECOND: usize = 18;
const THIRD: usize = 32;
const FOURTH: usize = 40;
const VALUE: usize = 26;

/// The terminal's own colours, so it fits light and dark themes alike. The accent is for focus only.
#[derive(Clone, Copy)]
struct Look<'a> {
    color: bool,
    hits: &'a RefCell<Vec<(Rect, Hit)>>,
}

impl Look<'_> {
    /// A click there does this.
    fn hit(self, area: Rect, hit: Hit) {
        self.hits.borrow_mut().push((area, hit));
    }

    fn tint(self, color: Color) -> Style {
        if self.color { Style::new().fg(color) } else { Style::new() }
    }
    fn accent(self) -> Style {
        self.tint(Color::Magenta)
    }
    fn good(self) -> Style {
        self.tint(Color::Green)
    }
    fn warn(self) -> Style {
        self.tint(Color::Yellow)
    }
    fn bad(self) -> Style {
        self.tint(Color::Red)
    }
}

const PLAIN: Style = Style::new();
const QUIET: Style = Style::new().add_modifier(Modifier::DIM);
const STRONG: Style = Style::new().add_modifier(Modifier::BOLD);

/// One line of a list: what it is about, its text from the left edge, and what ends at the right edge.
struct Item {
    row: Option<Row>,
    left: Vec<Span<'static>>,
    right: Option<Span<'static>>,
}

impl Item {
    fn gap() -> Self {
        Self { row: None, left: Vec::new(), right: None }
    }

    fn heading(text: &str) -> Self {
        Self { row: None, left: vec![strong(text)], right: None }
    }
}

fn plain(text: impl Into<String>) -> Span<'static> {
    Span::raw(text.into())
}

fn quiet(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), QUIET)
}

fn strong(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), STRONG)
}

/// Cut to a width in cells, with a mark where something is missing.
fn fit(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 1;
    for c in text.chars() {
        used += c.width().unwrap_or(0);
        if used > width {
            break;
        }
        out.push(c);
    }
    if width > 0 {
        out.push('…');
    }
    out
}

/// Paths are cut in the middle, so the name of the file and its ending stay.
pub(crate) fn middle(path: &str, width: usize) -> String {
    if path.width() <= width {
        return path.to_string();
    }
    let end = width.saturating_sub(1) * 2 / 3;
    let mut kept: Vec<char> = Vec::new();
    let mut used = 0;
    for c in path.chars().rev() {
        used += c.width().unwrap_or(0);
        if used > end {
            break;
        }
        kept.push(c);
    }
    let start = fit(path, width.saturating_sub(kept.iter().map(|c| c.width().unwrap_or(0)).sum()));
    start.chars().chain(kept.into_iter().rev()).collect()
}

/// Puts each text at its own column and cuts it before the next one.
fn cells(width: usize, texts: Vec<(usize, Span<'static>)>) -> Vec<Span<'static>> {
    let starts: Vec<usize> = texts.iter().map(|(at, _)| *at).collect();
    let mut out = Vec::new();
    let mut used = 0;
    for (n, (at, span)) in texts.into_iter().enumerate() {
        if at >= width || span.content.is_empty() {
            continue;
        }
        // What follows closes up only when it brings its own space, as the word after a dot does.
        let end = starts
            .get(n + 1)
            .map_or(width, |next| if at + span.content.width() == *next { *next } else { next.saturating_sub(1) })
            .min(width);
        let text = fit(&span.content, end.saturating_sub(at));
        out.push(plain(" ".repeat(at.saturating_sub(used))));
        used = at.max(used) + text.width();
        out.push(Span::styled(text, span.style));
    }
    out
}

/// A state is a dot in its colour and a word.
fn state(dot: &'static str, color: Style, word: impl Into<String>) -> Vec<Span<'static>> {
    vec![Span::styled(dot, color), quiet(format!(" {}", word.into()))]
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    // Marks without a width would otherwise make one endless line.
    let most = width * 4;
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let (mut line, mut used, mut count) = (String::new(), 0, 0);
        for word in paragraph.split(' ') {
            if !line.is_empty() {
                if used + 1 + word.width() > width {
                    lines.push(std::mem::take(&mut line));
                    (used, count) = (0, 0);
                } else {
                    line.push(' ');
                    (used, count) = (used + 1, count + 1);
                }
            }
            for c in word.chars() {
                let wide = c.width().unwrap_or(0);
                if used + wide > width || count >= most {
                    lines.push(std::mem::take(&mut line));
                    (used, count) = (0, 0);
                }
                line.push(c);
                (used, count) = (used + wide, count + 1);
            }
        }
        lines.push(line);
    }
    lines
}

pub(crate) fn ago(ms: i64) -> String {
    let minutes = (now() - ms).max(0) / 60_000;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

pub fn locks_name(mode: &str) -> &'static str {
    match mode {
        "manual" => "Only when an agent asks",
        "off" => "Off",
        _ => "Automatic",
    }
}

pub fn coauthor_name(mode: &str) -> &'static str {
    match mode {
        "helped" => "People who helped",
        "everyone" => "Everyone in the project",
        _ => "Off",
    }
}

pub fn me_name(s: &Settings) -> String {
    s.credit.as_ref().map_or("Not shared".into(), |c| format!("{} <{}>", c.name, c.email))
}

pub fn scope_name(scope: &str) -> &'static str {
    match scope {
        "branch" => "Per git branch",
        _ => "On every branch",
    }
}

/// A length of time in its largest whole unit.
pub fn span(minutes: u64) -> String {
    match minutes {
        m if m >= 1440 && m % 1440 == 0 => format!("{} h", m / 60),
        m if m >= 60 && m % 60 == 0 => format!("{} h", m / 60),
        m => format!("{m} min"),
    }
}

pub fn days(number: &str) -> String {
    if number == "1" { "1 day".into() } else { format!("{number} days") }
}

pub fn minutes_left(until: i64) -> u64 {
    ((until - now()).max(0) as u64).div_ceil(60_000)
}

/// People by their name and computer, everyone else by their address.
pub fn name_of(d: &Overview, address: &str) -> String {
    match address.strip_prefix("human@") {
        Some(computer) if computer == d.device => "you".into(),
        // With the computer, as people choose their own names and two can choose the same.
        Some(computer) => {
            d.peers.iter().find(|p| p.name == computer).map_or(address.into(), |p| format!("{} on {computer}", p.person))
        }
        None if address == "human" => "you".into(),
        None => address.into(),
    }
}

pub(crate) fn who(d: &Overview, l: &Letter) -> String {
    let from = if l.human.is_some() && !l.incoming { "you".into() } else { name_of(d, &l.from) };
    format!("{from} → {}", name_of(d, &l.to))
}

pub(crate) fn network_name(mode: &str) -> String {
    match mode {
        "public" => "Anywhere, with help from public servers".into(),
        "direct" => "Only my own network".into(),
        url => url.into(),
    }
}

pub fn draw(app: &App, frame: &mut Frame) {
    let look = Look { color: app.color, hits: &app.hits };
    app.hits.borrow_mut().clear();
    let full = frame.area();
    let edge = u16::from(full.height >= 24);
    let area = full.inner(Margin::new(EDGE, edge));
    // Space gets smaller from outside to inside: the page, its parts, then groups.
    let part = if full.height >= 30 { 2 } else { 1 };
    let [head, _, body, status, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(part),
        Constraint::Min(1),
        Constraint::Length(part),
        Constraint::Length(1),
    ])
    .areas(area);
    let reading = app.session.as_ref().filter(|_| app.layers.iter().any(|l| matches!(l, Layer::Session)));
    match reading {
        Some(reader) => session(reader, look, frame, head, body),
        None => header(app, look, frame, head),
    }
    match app.data.as_ref().filter(|_| reading.is_none()) {
        Some(data) => match app.tab {
            Tab::Overview => overview(app, data, look, frame, body, part),
            Tab::Issues => issues(app, data, look, frame, body),
            Tab::Tests => tests(app, data, look, frame, body),
            Tab::Messages => messages(app, data, look, frame, body),
            Tab::Usage => usage(app, data, look, frame, body),
            Tab::Settings => settings(app, data, look, frame, body),
        },
        None if app.problem.is_none() && reading.is_none() => {
            frame.render_widget(quiet("Connecting to the background program…"), body)
        }
        None => {}
    }
    let status = Rect { y: status.y + status.height.saturating_sub(1), height: status.height.min(1), ..status };
    let (mark, text) = match (&app.problem, app.busy(), &app.toast) {
        (Some(problem), ..) => (Span::styled("!", look.bad()), format!("{problem}. Press s to start it")),
        (_, Some(busy), _) => (plain(""), format!("{busy}…")),
        (_, _, Some((true, text, _))) if !text.is_empty() => (Span::styled("✓", look.good()), text.clone()),
        (_, _, Some((false, text, _))) => (Span::styled("!", look.bad()), text.clone()),
        _ => (plain(""), String::new()),
    };
    if !text.is_empty() {
        hang(mark, frame, status);
        frame.render_widget(plain(fit(&text, status.width as usize)), status);
    }
    if let Some(layer) = app.layers.last().filter(|l| !matches!(l, Layer::Session)) {
        app.hits.borrow_mut().clear();
        for part in [head, body, status] {
            let part = Rect { x: full.x, width: full.width, ..part };
            frame.buffer_mut().set_style(part, QUIET);
        }
        dialog(layer, app, look, frame);
    }
    key_hints(app, look, frame, foot);
}

/// The keys at the bottom, which can be clicked as well.
fn key_hints(app: &App, look: Look<'_>, frame: &mut Frame, foot: Rect) {
    if app.layers.last().is_some_and(|_| foot.height > 0) {
        let covered = app.hits.borrow().iter().any(|(area, hit)| *hit == Hit::Nothing && area.intersects(foot));
        if covered {
            return;
        }
    }
    let mut x = foot.x;
    let line = keys(hints(app), foot.width as usize);
    for pair in line.spans.chunks(2) {
        let wide = pair.iter().map(|s| s.content.width()).sum::<usize>() as u16;
        let code = match pair[0].content.as_ref() {
            "enter" => Some(KeyCode::Enter),
            "esc" => Some(KeyCode::Esc),
            "tab" => Some(KeyCode::Tab),
            "space" => Some(KeyCode::Char(' ')),
            "home" => Some(KeyCode::Home),
            "end" => Some(KeyCode::End),
            one if one.chars().count() == 1 => one.chars().next().map(KeyCode::Char),
            _ => None,
        };
        if let Some(code) = code {
            let words = pair.iter().map(|s| s.content.as_ref()).collect::<String>().trim_end().width() as u16;
            look.hit(Rect { x, width: words, ..foot }.intersection(foot), Hit::Key(code));
        }
        x = x.saturating_add(wide);
    }
    frame.render_widget(line, foot);
}

/// One line of a session: what marks it, and its text.
pub type Row2 = (Option<Span<'static>>, Line<'static>);

/// A session as Claude Code shows it: what the person wrote stands out, and results show how they begin.
fn session_lines(r: &Reader, look: Look<'_>, width: usize) -> Vec<Row2> {
    const BEGIN: usize = 4;
    let mut out: Vec<Row2> = Vec::new();
    let mut before = "";
    for p in &r.pieces {
        let result = matches!(p.who.as_str(), "result" | "failed");
        if !out.is_empty() && !result && !(before == "tool" && p.who == "tool") {
            out.push((None, Line::default()));
        }
        before = p.who.as_str();
        let (mark, style, inset) = match p.who.as_str() {
            "you" => (Some(Span::styled("›", look.accent())), STRONG, 0),
            "tool" => (Some(Span::styled("●", look.good())), PLAIN, 0),
            "failed" => (Some(Span::styled("!", look.bad())), QUIET, 2),
            "result" | "other" | "summary" => (None, QUIET, if result { 2 } else { 0 }),
            _ => (None, PLAIN, 0),
        };
        let text = p.text.replace('\t', "    ");
        let mut lines = wrap(&text, width.saturating_sub(inset));
        let short = match p.who.as_str() {
            "result" | "failed" | "other" | "summary" => BEGIN,
            "tool" => 2,
            _ => usize::MAX,
        };
        let more = if r.whole { 0 } else { lines.len().saturating_sub(short) };
        // One more line is as good as saying that there is one more.
        if more > 1 {
            lines.truncate(short);
            lines.push(format!("… {more} more lines"));
        }
        let count = lines.len();
        for (n, line) in lines.into_iter().enumerate() {
            let style = if more > 1 && n + 1 == count { QUIET } else { style };
            out.push((mark.clone().filter(|_| n == 0), Line::from(vec![plain(" ".repeat(inset)), Span::styled(line, style)])));
        }
    }
    out
}

fn session(r: &Reader, look: Look<'_>, frame: &mut Frame, head: Rect, body: Rect) {
    let width = (body.width as usize).min(110);
    let height = body.height as usize;
    let mut kept = r.lines.borrow_mut();
    if kept.as_ref().is_none_or(|(known, _)| *known != width) {
        *kept = Some((width, session_lines(r, look, width)));
    }
    let lines = kept.as_ref().map(|(_, lines)| lines.as_slice()).unwrap_or_default();
    if r.keep.replace(false) {
        r.up.set(r.up.get() + lines.len().saturating_sub(r.total.get()));
    }
    let most = lines.len().saturating_sub(height);
    r.up.set(r.up.get().min(most));
    r.total.set(lines.len());
    r.height.set(height);
    let place = match (r.problem.is_empty(), r.loaded, r.up.get()) {
        (false, ..) => r.problem.clone(),
        (_, false, _) => "Opening…".into(),
        (_, _, 0) => "Live".into(),
        (_, _, up) if up >= most && r.from_start() => "Beginning".into(),
        (_, _, up) if up >= most => "Loading what came before…".into(),
        (_, _, up) => format!("{up} lines further down"),
    };
    let place = fit(&place, (head.width as usize).saturating_sub(r.address.width() + 4));
    frame.render_widget(strong(fit(&r.address, head.width as usize)), head);
    frame.render_widget(Line::from(quiet(place)).right_aligned(), head);
    if r.loaded && lines.is_empty() {
        frame.render_widget(quiet("Nothing has been said in this session yet"), body);
    }
    for (n, (mark, line)) in lines.iter().skip(most - r.up.get()).take(height).enumerate() {
        let at = Rect { y: body.y + n as u16, height: 1, ..body };
        if let Some(mark) = mark {
            hang(mark.clone(), frame, at);
        }
        frame.render_widget(line.clone(), at);
    }
}

/// Draws a mark in the margin before a line.
fn hang(mark: Span<'static>, frame: &mut Frame, line: Rect) {
    if line.x >= EDGE && line.height > 0 {
        frame.render_widget(mark, Rect { x: line.x - EDGE, width: 1, height: 1, ..line });
    }
}

fn header(app: &App, look: Look<'_>, frame: &mut Frame, area: Rect) {
    let mut left = vec![strong("Kinwire"), plain("    ")];
    let mut x = area.x + 11;
    for tab in Tab::ALL {
        look.hit(Rect { x, width: tab.name().len() as u16, ..area }.intersection(area), Hit::Tab(tab));
        x += tab.name().len() as u16 + 4;
        left.push(Span::styled(tab.name(), if tab == app.tab { PLAIN } else { QUIET }));
        // Stands in the gap, so nothing moves when news comes.
        match tab == Tab::Messages && app.news() {
            true => left.extend([plain(" "), Span::styled("●", look.accent()), plain("  ")]),
            false => left.push(plain("    ")),
        }
    }
    frame.render_widget(Line::from(left), area);
    let Some(d) = &app.data else { return };
    // Which rooms are shown, wherever there is a choice.
    let (only, all) = (app.only(), app.every_room().len());
    let room = match &only[..] {
        [room] => format!("#{room}"),
        [] if all > 1 => "All projects".into(),
        [] => String::new(),
        some => format!("{} of {all} projects", some.len()),
    };
    let who = format!("{} · {}", d.device, d.person);
    let gap = if room.is_empty() { "" } else { "    " };
    let free = (area.width as usize).saturating_sub(73);
    let who = if room.width() + gap.len() + who.width() < free { format!("{gap}{who}") } else { String::new() };
    if room.width() + who.width() < free {
        let wide = room.width() as u16;
        let x = area.right() - wide - who.width() as u16;
        look.hit(Rect { x, width: wide, ..area }, Hit::Key(KeyCode::Char('f')));
        let shown = if only.is_empty() { quiet(room) } else { plain(room) };
        frame.render_widget(Line::from(vec![shown, quiet(who)]).right_aligned(), area);
    }
}

/// The last hint says how to get out, so it is the one that always stays.
fn keys(mut hints: Vec<(&'static str, &'static str)>, width: usize) -> Line<'static> {
    let long = |hints: &[(&str, &str)], gap: usize| {
        hints.iter().map(|(key, what)| key.width() + 1 + what.width()).sum::<usize>() + gap * hints.len().saturating_sub(1)
    };
    let gap = if long(&hints, 4) <= width { 4 } else { 2 };
    while hints.len() > 1 && long(&hints, gap) > width {
        hints.remove(hints.len() - 2);
    }
    let mut spans = Vec::new();
    for (key, what) in hints {
        spans.push(plain(key));
        spans.push(quiet(format!(" {what}{}", " ".repeat(gap))));
    }
    Line::from(spans)
}

fn hints(app: &App) -> Vec<(&'static str, &'static str)> {
    if let Some(top) = app.layers.last() {
        return match top {
            Layer::Session => {
                let whole = app.session.as_ref().is_some_and(|r| r.whole);
                let results = if whole { "Shorten results" } else { "Results in full" };
                vec![("↑↓", "Scroll"), ("home", "Older"), ("end", "Newest"), ("e", results), ("m", "Write"), ("esc", "Back")]
            }
            Layer::Help | Layer::Note { .. } | Layer::Paired { .. } => vec![("enter", "Close")],
            Layer::Reading { .. } => vec![("↑↓", "Scroll"), ("r", "Reply"), ("d", "Delete"), ("esc", "Close")],
            Layer::Write { .. } => vec![("enter", "Send"), ("alt enter", "New line"), ("tab", "Urgent"), ("esc", "Back")],
            Layer::Menu { .. } | Layer::Agent { .. } => vec![("↑↓", "Move"), ("enter", "Choose"), ("esc", "Back")],
            Layer::Ask { fields, .. } if fields.len() > 1 => vec![("tab", "Next field"), ("enter", "Continue"), ("esc", "Back")],
            Layer::Ask { .. } => vec![("enter", "Continue"), ("esc", "Back")],
            Layer::Rooms { .. } | Layer::Spares { .. } => vec![("space", "Tick"), ("enter", "Continue"), ("esc", "Back")],
            Layer::Code { code, long, .. } => {
                let mut hints = vec![("c", "Copy")];
                hints.extend(code.short.is_some().then_some(("l", if *long { "Short code" } else { "Long code" })));
                hints.push(("esc", "Close, the code keeps working"));
                hints
            }
        };
    }
    match app.selected() {
        Some(Row::Letter(_)) => {
            vec![("enter", "Read"), ("r", "Reply"), ("m", "Write"), ("d", "Delete"), ("?", "Keys"), ("esc", "Quit")]
        }
        _ if app.tab == Tab::Tests => {
            let open = app.selected().map(|_| ("enter", "Open"));
            open.into_iter().chain([("n", "New test run"), ("tab", "Next page"), ("?", "Keys"), ("esc", "Quit")]).collect()
        }
        _ if app.tab == Tab::Issues => {
            let open = app.selected().map(|_| ("enter", "Open"));
            open.into_iter().chain([("m", "Write"), ("tab", "Next page"), ("?", "Keys"), ("esc", "Quit")]).collect()
        }
        row if app.tab == Tab::Usage => {
            let mut hints: Vec<_> = row.map(|_| ("enter", "Open")).into_iter().collect();
            hints.extend((app.limits == Ok(false)).then_some(("l", "Show plan limits")));
            hints.extend((app.every_room().len() > 1).then_some(("f", "Projects")));
            hints.extend([("tab", "Next page"), ("?", "Keys"), ("esc", "Quit")]);
            hints
        }
        Some(Row::Set(_)) => vec![("↑↓", "Move"), ("enter", "Change"), ("tab", "Next page"), ("?", "Keys"), ("esc", "Quit")],
        row => {
            let open = if row == Some(&Row::Here) { "Settings" } else { "Open" };
            let mut hints = vec![("enter", open), ("m", "Write")];
            hints.extend(matches!(row, Some(Row::Agent(address)) if app.readable(address)).then_some(("v", "Read session")));
            hints.extend((app.every_room().len() > 1).then_some(("f", "Projects")));
            hints.extend([("a", "Add computer"), ("tab", "Next page"), ("?", "Keys"), ("esc", "Quit")]);
            hints
        }
    }
}

/// Draws a list so that the chosen row is always in sight.
fn list(items: Vec<Item>, chosen: Option<&Row>, look: Look<'_>, frame: &mut Frame, area: Rect) {
    let height = area.height as usize;
    let at = items.iter().position(|i| i.row.is_some() && i.row.as_ref() == chosen).unwrap_or(0);
    let skip = if items.len() <= height { 0 } else { at.saturating_sub(height * 2 / 3).min(items.len() - height) };
    for (n, item) in items.into_iter().skip(skip).take(height).enumerate() {
        let line = Rect { y: area.y + n as u16, height: 1, ..area };
        let here = item.row.is_some() && item.row.as_ref() == chosen;
        // The chosen row takes the full colour of the text, and nothing in it moves.
        let lit = |span: Span<'static>| {
            let style = if here { span.style.remove_modifier(Modifier::DIM) } else { span.style };
            Span::styled(span.content, style)
        };
        if let Some(row) = &item.row {
            look.hit(Rect { x: line.x.saturating_sub(EDGE), width: line.width + EDGE, ..line }, Hit::Row(row.clone()));
        }
        if here {
            hang(Span::styled("›", look.accent()), frame, line);
        }
        frame.render_widget(Line::from(item.left.into_iter().map(lit).collect::<Vec<_>>()), line);
        if let Some(right) = item.right {
            frame.render_widget(Line::from(lit(right)).right_aligned(), line);
        }
    }
}

fn overview(app: &App, d: &Overview, look: Look<'_>, frame: &mut Frame, area: Rect, part: u16) {
    let (top, bottom) = if area.height >= 17 && !(d.letters.is_empty() && d.agents.is_empty()) {
        let [top, _, bottom] =
            Layout::vertical([Constraint::Min(8), Constraint::Length(part), Constraint::Length((area.height / 3).min(10))])
                .areas(area);
        (top, Some(bottom))
    } else {
        (area, None)
    };
    list(overview_items(d, look, top.width as usize, part), app.selected(), look, frame, top);
    let Some(bottom) = bottom else { return };
    // Whoever is chosen is shown in the same place as the messages, so nothing else moves.
    let chosen = app.selected().and_then(|row| match row {
        Row::Agent(address) => d.agents.iter().find(|a| a.address == *address),
        _ => None,
    });
    match chosen {
        Some(a) => {
            frame.render_widget(strong(fit(&a.address, bottom.width as usize)), bottom);
            let rest = Rect { y: bottom.y + 1, height: bottom.height - 1, ..bottom };
            for (n, line) in
                about_agent(app, d, a, look, bottom.width as usize).into_iter().take(rest.height as usize).enumerate()
            {
                frame.render_widget(line, Rect { y: rest.y + n as u16, height: 1, ..rest });
            }
        }
        None if !d.letters.is_empty() => recent(d, look, frame, bottom),
        None => {}
    }
}

/// What is known about the work of an agent, by what it is.
pub(crate) fn facts(app: &App, d: &Overview, a: &Seen) -> Vec<(&'static str, String)> {
    let s = &a.agent.status;
    let some = |list: Vec<String>| {
        let more = if list.len() > 3 { format!(" and {} more", list.len() - 3) } else { String::new() };
        (!list.is_empty()).then(|| format!("{}{more}", list.iter().take(3).cloned().collect::<Vec<_>>().join(", ")))
    };
    let editing = s.file.as_ref().map(|f| format!("Editing {f}"));
    let task = a.agent.working_on.clone().or_else(|| s.doing.clone()).filter(|t| Some(t) != editing.as_ref());
    let issue = d.claims.iter().find(|c| c.holder == a.address).map(|c| {
        let title = c.why.as_ref().map(|t| format!(" {t}")).unwrap_or_default();
        format!("{}{title}", issue_name(&c.path))
    });
    let task = task.filter(|t| issue.as_ref().is_none_or(|_| !t.starts_with("Issue ")));
    let (name, computer) = a.address.split_once('@').unwrap_or_default();
    let checks = d.runs.iter().flat_map(|v| {
        let its = move |c: &&crate::wire::Check| c.running.iter().any(|m| m.agent == name && v.run.name(m.computer) == computer);
        v.run.checks.iter().filter(its).map(|c| format!("{} ({})", c.text, v.run.title))
    });
    let files: Vec<String> = d.locks.iter().filter(|l| l.holder == a.address).map(|l| l.path.clone()).collect();
    let tokens =
        app.usage.iter().flatten().filter(|(at, _)| at == computer).flat_map(|(_, u)| &u.sessions).find(|s| s.agent == name);
    let tokens = tokens.map(|s| format!("{} in context, {} written in all", context_of(s), short(s.output)));
    let rows = [
        ("Waits for", s.waits_for.clone()),
        ("Task", task),
        ("Issue", issue),
        ("Check", checks.into_iter().next()),
        ("Editing", s.file.clone()),
        ("Has locked", some(files)),
        ("Will change", some(a.agent.files.clone())),
        ("Tokens", tokens),
    ];
    rows.into_iter().filter_map(|(label, value)| Some((label, value?))).collect()
}

/// A step an agent took, in words.
pub(crate) fn step_words(step: &crate::node::Step) -> String {
    match (&step.doing, &step.waits_for) {
        (_, Some(waits)) if step.state == "waits" => format!("Waited for {waits}"),
        (Some(doing), _) if step.state != "idle" => doing.clone(),
        _ => state_word(&step.state).to_string(),
    }
}

/// What an agent is busy with right now, and then what it did before that, newest first.
fn about_agent(app: &App, d: &Overview, a: &Seen, look: Look<'_>, width: usize) -> Vec<Line<'static>> {
    const VALUES: usize = 12;
    let s = &a.agent.status;
    let row = |label: &str, value: String| Line::from(cells(width, vec![(0, quiet(label)), (VALUES, plain(value))]));
    let (dot, color, word) = state_mark(&s.state, look);
    let since = match ago(now() - s.age_seconds as i64 * 1000).as_str() {
        "now" => "since just now".to_string(),
        time => format!("for {time}"),
    };
    let mut lines = vec![match s.state.is_empty() {
        true => row("Now", "Its computer does not say".into()),
        false => {
            let texts =
                vec![(0, quiet("Now")), (VALUES, Span::styled(dot, color)), (VALUES + 2, plain(format!("{word} {since}")))];
            Line::from(cells(width, texts))
        }
    }];
    lines.extend(facts(app, d, a).into_iter().map(|(label, value)| row(label, value)));
    // The newest step is what is shown as now.
    for (n, step) in a.steps.iter().rev().skip(1).enumerate() {
        let text = step_words(step);
        let label = if n == 0 { "Before" } else { "" };
        let time = ago(step.at);
        let room = width.saturating_sub(time.width() + 2);
        let mut left = cells(room, vec![(0, quiet(label)), (VALUES, quiet(text))]);
        let used: usize = left.iter().map(|s| s.content.width()).sum();
        left.push(quiet(format!("{}{time}", " ".repeat(width.saturating_sub(used + time.width())))));
        lines.push(Line::from(left));
    }
    // Last, so that it takes no room from what goes on where there is little; the icon in the list says it as well.
    lines.extend(providers::find(&a.agent.program).map(|p| row("Runs in", format!("{} {}", p.icon, p.name))));
    lines
}

pub(crate) fn state_word(state: &str) -> &'static str {
    match state {
        "works" => "At work",
        "waits" => "Waiting",
        "idle" => "Idle",
        _ => "",
    }
}

fn state_mark(state: &str, look: Look<'_>) -> (&'static str, Style, &'static str) {
    let (dot, color) = match state {
        "works" => ("●", look.good()),
        "waits" => ("●", look.warn()),
        "idle" => ("○", QUIET),
        _ => (" ", QUIET),
    };
    (dot, color, state_word(state))
}

/// What an agent does, and what it waits for.
pub(crate) fn busy_with(d: &Overview, a: &Seen) -> (Option<String>, Option<String>) {
    let s = &a.agent.status;
    let says = a.agent.working_on.clone().filter(|_| s.doing.is_none());
    let doing = says.or_else(|| s.doing.clone()).or_else(|| on_issue(d, &a.address));
    let waits = s.waits_for.as_ref().map(|w| format!("waits for {w}")).or_else(|| (s.state == "idle").then(|| "idle".into()));
    (doing, waits)
}

/// One line for an agent: what it does, what it waits for, and since when.
fn agent_item(d: &Overview, a: &Seen, look: Look<'_>, width: usize) -> Item {
    let s = &a.agent.status;
    let level = match a.agent.level {
        Level::Lead => plain("lead"),
        Level::Member => plain(""),
        Level::Helper => quiet("helper"),
    };
    let (dot, color, _) = state_mark(&s.state, look);
    let (doing, waits) = busy_with(d, a);
    // The icon hangs before the name, so names stay on the same line as everything else.
    let mut texts = vec![(0, quiet(providers::icon(&a.agent.program))), (INDENT, plain(a.agent.name.clone()))];
    let at = if width >= 72 { FOURTH } else { SECOND };
    if at == FOURTH {
        texts.extend([(SECOND, quiet(a.agent.room.as_ref().map(|r| format!("#{r}")).unwrap_or_default())), (THIRD, level)]);
    }
    texts.push((at, Span::styled(dot, color)));
    let working = || if s.state == "works" { "at work".to_string() } else { String::new() };
    if width >= 96 {
        texts.push((at + 2, quiet(doing.unwrap_or_else(working))));
        texts.push((at + 2 + (width - at - 10) / 2, quiet(waits.unwrap_or_default())));
    } else {
        let both = match (waits, doing) {
            // In a narrow window, what it waits for says more than what it does.
            (Some(waits), Some(doing)) if s.state == "works" && at + 2 + doing.width() + 3 + waits.width() + 8 <= width => {
                format!("{doing} · {waits}")
            }
            (Some(_), Some(doing)) if s.state == "works" => doing,
            (Some(waits), Some(doing)) if at + 2 + waits.width() + 3 + doing.width() + 8 <= width => format!("{waits} · {doing}"),
            (Some(waits), Some(_)) => waits,
            (Some(one), None) | (None, Some(one)) => one,
            _ => working(),
        };
        texts.push((at + 2, quiet(both)));
    }
    let since = (!s.state.is_empty()).then(|| ago(now() - s.age_seconds as i64 * 1000));
    let right = match (a.agent.quiet, since) {
        (true, Some(since)) => Some(format!("quiet, {since}")),
        (true, None) => Some("quiet".into()),
        (false, since) => since,
    };
    let room = width.saturating_sub(right.as_ref().map_or(0, |r| r.width() + 2));
    Item { row: Some(Row::Agent(a.address.clone())), left: cells(room, texts), right: right.map(quiet) }
}

/// `direct, 24.1 ms` as a whole number of milliseconds, which is as exact as anyone needs here.
pub(crate) fn speed(path: &str) -> String {
    let (kind, time) = path.rsplit_once(", ").unwrap_or(("", path));
    let ms: f64 = time.trim_end_matches(" ms").parse().unwrap_or(0.0);
    let time = if ms < 1.0 { "1 ms".to_string() } else { format!("{ms:.0} ms") };
    if kind == "direct" { time } else { format!("relayed, {time}") }
}

fn overview_items(d: &Overview, look: Look<'_>, width: usize, part: u16) -> Vec<Item> {
    let agents = |at: &str| {
        let end = format!("@{at}");
        d.agents.iter().filter(|a| a.address.ends_with(&end)).map(|a| agent_item(d, a, look, width)).collect::<Vec<Item>>()
    };
    let here = cells(width, vec![(0, strong(d.device.clone())), (SECOND, quiet("this computer"))]);
    let hush = minutes_left(d.settings.quiet_until);
    let mut items =
        vec![Item { row: Some(Row::Here), left: here, right: (hush > 0).then(|| quiet(format!("quiet, {hush} min"))) }];
    let own = agents(&d.device);
    if own.is_empty() {
        items.push(Item { row: None, left: cells(width, vec![(INDENT, quiet("No sessions are open"))]), right: None });
    }
    items.extend(own);
    for p in &d.peers {
        items.push(Item::gap());
        let whose = if p.mine { "yours".to_string() } else { p.person.clone() };
        let (dot, color, word) = match (p.paused, p.online, &p.problem) {
            (true, ..) => ("●", look.warn(), "paused".to_string()),
            (_, true, _) => ("●", look.good(), "online".into()),
            (_, _, Some(problem)) => ("●", look.warn(), problem.clone()),
            _ => ("○", QUIET, "offline".into()),
        };
        let texts = vec![
            (0, strong(p.name.clone())),
            (SECOND, quiet(whose)),
            (THIRD, Span::styled(dot, color)),
            (THIRD + 2, quiet(word)),
        ];
        let right = p.path.as_deref().filter(|_| p.online).map(|path| quiet(speed(path)));
        let room = width.saturating_sub(right.as_ref().map_or(0, |r| r.content.width() + 2));
        items.push(Item { row: Some(Row::Computer(p.name.clone())), left: cells(room, texts), right });
        items.extend(agents(&p.name));
    }
    if d.peers.is_empty() {
        items.push(Item::gap());
        items.push(Item {
            row: None,
            left: vec![quiet("No other computers yet. Press "), plain("a"), quiet(" to add one")],
            right: None,
        });
    }
    if d.locks.is_empty() {
        return items;
    }
    items.extend((0..part).map(|_| Item::gap()));
    items.push(Item { right: Some(quiet("free in")), ..Item::heading("Locked files") });
    let longest = d.locks.iter().map(|l| l.path.width()).max().unwrap_or(0);
    let holder = if longest > THIRD - INDENT - 1 && width >= FOURTH + 24 { FOURTH } else { THIRD };
    items.extend(d.locks.iter().map(|l| {
        let right =
            if l.ignored { "ignored".to_string() } else { format!("{} min", ((l.until - now()).max(0) as u64).div_ceil(60_000)) };
        let path = middle(&l.path, holder.min(width).saturating_sub(INDENT + 1));
        let texts = vec![(INDENT, plain(path)), (holder, quiet(l.holder.clone()))];
        Item {
            row: Some(Row::Lock(l.id.clone())),
            left: cells(width.saturating_sub(right.width() + 2), texts),
            right: Some(quiet(right)),
        }
    }));
    items
}

/// What an agent that says nothing about its work has claimed.
fn on_issue(d: &Overview, address: &str) -> Option<String> {
    let claim = d.claims.iter().find(|c| c.holder == address)?;
    let title = claim.why.as_ref().map(|t| format!(": {t}")).unwrap_or_default();
    Some(format!("Issue {}{title}", issue_name(&claim.path)))
}

fn issues(app: &App, d: &Overview, look: Look<'_>, frame: &mut Frame, area: Rect) {
    let rooms = app.rooms_shown();
    if d.rooms.is_empty() {
        frame.render_widget(quiet("Issues belong to a project. Link its folder first, under Settings"), area);
        return;
    }
    let width = area.width as usize;
    let lines = app.issue_lines();
    let number = lines.iter().map(|l| issue_name(&l.key).width()).max().unwrap_or(0).max(3) + 2;
    let at = (width * 3 / 5).max(number + 12);
    let mut items: Vec<Item> = Vec::new();
    if rooms.is_empty() {
        frame.render_widget(quiet("This project has no folder here, so its issues are not known"), area);
        return;
    }
    for room in &rooms {
        if !items.is_empty() {
            items.push(Item::gap());
        }
        items.push(Item::heading(&format!("#{room}")));
        let count = items.len();
        items.extend(lines.iter().filter(|l| l.room == *room).map(|l| {
            let mut texts = vec![(0, plain(issue_name(&l.key))), (number, plain(l.title.clone()))];
            let (dot, color, words) = match &l.claim {
                Some(c) if c.ignored => ("○", QUIET, format!("{}, ignored here", c.holder)),
                Some(c) => ("●", look.good(), c.holder.clone()),
                None if l.remarks.is_empty() => ("○", QUIET, "free".into()),
                None => ("○", QUIET, l.remarks.join("; ")),
            };
            texts.extend([(at, Span::styled(dot, color)), (at + 2, quiet(words))]);
            let time = l.claim.as_ref().map(|c| quiet(ago(c.since)));
            let room = width.saturating_sub(time.as_ref().map_or(0, |t| t.content.width() + 2));
            Item { row: Some(Row::Issue(l.room.clone(), l.key.clone(), l.nth)), left: cells(room, texts), right: time }
        }));
        let say = match app.issues.get(room) {
            None => Some("Asking GitHub…".to_string()),
            Some(Err(error)) => Some(format!("Not listed: {error}")),
            Some(Ok(_)) if items.len() == count => Some("No open issues".into()),
            _ => None,
        };
        items.extend(say.map(|text| Item { row: None, left: vec![quiet(fit(&text, width))], right: None }));
    }
    list(items, app.selected(), look, frame, area);
}

fn tests(app: &App, d: &Overview, look: Look<'_>, frame: &mut Frame, area: Rect) {
    if d.runs.is_empty() {
        let text = "No test runs yet. Ask a session to plan one, or press n to start one from a checklist";
        frame.render_widget(quiet(fit(text, area.width as usize)), area);
        return;
    }
    let width = area.width as usize;
    let text_at = INDENT + 4;
    let wide = width >= 90;
    let place_at = if wide { width * 2 / 5 } else { width / 2 };
    let state_at = if wide { place_at + 18 } else { place_at };
    let mut items: Vec<Item> = Vec::new();
    for v in &d.runs {
        if !items.is_empty() {
            items.push(Item::gap());
        }
        let run = &v.run;
        let (done, all) = run.count();
        let right = if v.connected { format!("{done} of {all} done") } else { format!("{} is offline", run.name(0)) };
        let commit = run.commit.as_ref().map(|c| format!(", commit {}", runs::short(c))).unwrap_or_default();
        let texts = vec![(0, strong(run.title.clone())), (place_at, quiet(format!("#{}{commit}", run.room)))];
        items.push(Item {
            row: Some(Row::Run(v.name.clone())),
            left: cells(width.saturating_sub(right.width() + 2), texts),
            right: Some(quiet(right)),
        });
        for (n, check) in run.checks.iter().enumerate() {
            let (dot, color) = match run.standing(check) {
                Standing::Passed => ("✓", look.good()),
                Standing::Failed => ("●", look.bad()),
                Standing::Running | Standing::Partly => ("●", look.warn()),
                Standing::Open | Standing::Waits | Standing::Skipped => ("○", QUIET),
            };
            let mut texts = vec![(INDENT, quiet(format!("{:>2}", n + 1))), (text_at, plain(check.text.clone()))];
            if wide {
                texts.push((place_at, quiet(run.place(check))));
            }
            texts.extend([(state_at, Span::styled(dot, color)), (state_at + 2, quiet(run.words(check)))]);
            items.push(Item { row: Some(Row::Check(v.name.clone(), n as u32 + 1)), left: cells(width, texts), right: None });
        }
    }
    list(items, app.selected(), look, frame, area);
}

/// What a state means, however it is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Sign {
    News,
    Good,
    Waits,
    Bad,
}

pub(crate) fn letter_state(l: &Letter) -> Option<(Sign, &'static str)> {
    if l.to_human && l.read_at == 0 {
        return Some((Sign::News, if l.urgent { "new, urgent" } else { "new" }));
    }
    if !l.incoming && l.read_at > 0 {
        return Some((Sign::Good, "read"));
    }
    match l.state.as_str() {
        "queued" => Some((Sign::Waits, "waits for that computer")),
        "stored" if held_until(l).is_some_and(|until| until <= now()) => None,
        "stored" if held_until(l).is_some() => Some((Sign::Waits, "arrived in quiet mode")),
        "waiting" | "stored" => Some((Sign::Waits, "waits for a session")),
        "refused" => Some((Sign::Bad, "refused")),
        _ => None,
    }
}

fn state_of(l: &Letter, look: Look<'_>) -> Option<Vec<Span<'static>>> {
    letter_state(l).map(|(sign, words)| match sign {
        Sign::News => state("●", look.accent(), words),
        Sign::Good => state("✓", look.good(), words),
        Sign::Waits => state("●", look.warn(), words),
        Sign::Bad => state("●", look.bad(), words),
    })
}

fn recent(d: &Overview, look: Look<'_>, frame: &mut Frame, area: Rect) {
    let width = area.width as usize;
    frame.render_widget(strong("Messages"), area);
    let count = (area.height as usize / 3).max(1);
    let mut y = area.y + 1;
    for l in d.letters.iter().skip(d.letters.len().saturating_sub(count)) {
        if y >= area.bottom() {
            break;
        }
        let line = Rect { y, height: 1, ..area };
        let time = ago(l.sent_at);
        let mut head = vec![plain(fit(&who(d, l), width.saturating_sub(time.width() + 2)))];
        if let Some(state) = state_of(l, look) {
            let taken: usize = head.iter().chain(&state).map(|s| s.content.width()).sum();
            if taken + time.width() + 4 <= width {
                head.push(plain("  "));
                head.extend(state);
            }
        }
        frame.render_widget(Line::from(head), line);
        frame.render_widget(Line::from(quiet(time)).right_aligned(), line);
        if y + 1 < area.bottom() {
            frame.render_widget(quiet(fit(&l.text, width)), Rect { y: y + 1, ..line });
        }
        y += 3;
    }
}

fn messages(app: &App, d: &Overview, look: Look<'_>, frame: &mut Frame, area: Rect) {
    if d.letters.is_empty() {
        frame.render_widget(quiet("No messages yet. Ask a session “Who is on kinwire?”"), area);
        return;
    }
    let width = area.width as usize;
    let text_at = (width / 3).clamp(20, 46);
    let items = d
        .letters
        .iter()
        .rev()
        .map(|l| {
            let time = ago(l.sent_at);
            let room = width.saturating_sub(time.width() + 2);
            let mut texts = vec![(0, plain(who(d, l)))];
            let mut at = text_at;
            for span in state_of(l, look).into_iter().flatten() {
                let wide = span.content.width();
                texts.push((at, span));
                at += wide;
            }
            texts.push((if at > text_at { at + 2 } else { at }, quiet(l.text.clone())));
            Item { row: Some(Row::Letter(l.seq)), left: cells(room, texts), right: Some(quiet(time)) }
        })
        .collect();
    list(items, app.selected(), look, frame, area);
}

/// 950, 84k, 1.2M: short enough to compare at a glance.
pub(crate) fn short(count: u64) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..999_500 => format!("{}k", (count + 500) / 1000),
        _ => format!("{:.1}M", count as f64 / 1e6),
    }
}

/// 40 min, 1 h 20 min, 3 days.
pub(crate) fn soon(minutes: u64) -> String {
    match (minutes / 1440, minutes / 60, minutes % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, 0) => format!("{h} h"),
        (0, h, m) => format!("{h} h {m} min"),
        (1, ..) => format!("1 day {} h", minutes / 60 - 24),
        (d, ..) => format!("{d} days"),
    }
}

pub(crate) fn context_of(s: &Spent) -> String {
    match (s.context, s.window) {
        (0, _) => "–".into(),
        (used, Some(size)) => format!("{} of {}", short(used), short(size)),
        (used, None) => short(used),
    }
}

/// How much is used in percent, and when it begins anew.
pub(crate) fn limit_words(w: &Window, seen_at: i64) -> (f64, String) {
    let left = w.resets_at.saturating_mul(1000).saturating_sub(now());
    let used = if left <= 0 { 0.0 } else { w.used_percentage };
    let old = (now() - seen_at) / 60_000;
    let end = match left {
        ..=0 => "started anew".into(),
        _ => format!("resets in {}", soon(((left + 59_999) / 60_000) as u64)),
    };
    (used, if old >= 10 && left > 0 { format!("{end}, as of {} ago", soon(old as u64)) } else { end })
}

fn limit(name: &str, w: &Window, seen_at: i64, look: Look<'_>, width: usize) -> Item {
    let (used, end) = limit_words(w, seen_at);
    let bar = (width / 4).clamp(4, 30);
    let full = ((used / 100.0 * bar as f64).round() as usize).min(bar);
    let color = if used >= 90.0 { look.bad() } else { PLAIN };
    let texts = vec![
        (INDENT, quiet(name)),
        (INDENT + 10, Span::styled("━".repeat(full), color)),
        (INDENT + 10 + full, quiet("─".repeat(bar - full))),
        (INDENT + 12 + bar, Span::styled(format!("{used:>3.0}%"), color)),
        (INDENT + 18 + bar, quiet(end)),
    ];
    Item { row: None, left: cells(width, texts), right: None }
}

fn usage(app: &App, d: &Overview, look: Look<'_>, frame: &mut Frame, area: Rect) {
    if app.usage.is_none() {
        frame.render_widget(quiet("Counting…"), area);
        return;
    }
    let width = area.width as usize;
    let wide = width >= 90;
    // Numbers end at the same place, so that they can be compared.
    let column = if wide { 12 } else { 9 };
    let context_at = width.saturating_sub(3 * column);
    let numbers = |context: String, new: String, cached: String, out: String, style: Style| {
        let line = format!("{context:>16}{new:>column$}{cached:>column$}{out:>column$}");
        Span::styled(line, style)
    };
    let room_at = if wide { width / 3 } else { width };
    let mut items: Vec<Item> = Vec::new();
    for (computer, plans, sessions) in app.spent() {
        if !items.is_empty() {
            items.push(Item::gap());
        }
        let own = if computer == d.device { "this computer" } else { "" };
        items.push(Item {
            row: None,
            left: cells(width, vec![(0, strong(computer.to_string())), (room_at.min(20), quiet(own))]),
            right: None,
        });
        for plan in plans {
            if !plan.login.is_empty() || plans.len() > 1 {
                items.push(Item {
                    row: None,
                    left: cells(width, vec![(INDENT, quiet(providers::label(&plan.login)))]),
                    right: None,
                });
            }
            for (name, window) in [
                ("5 hours", &plan.five_hour),
                ("7 days", &plan.seven_day),
                ("Opus", &plan.seven_day_opus),
                ("Sonnet", &plan.seven_day_sonnet),
                ("Fable", &plan.seven_day_fable),
            ] {
                items.extend(window.as_ref().map(|w| limit(name, w, plan.seen_at, look, width)));
            }
        }
        if plans.is_empty() && computer == d.device {
            let text = match app.limits {
                Ok(true) => "The limits of the plan come with the next answer, if it is a Pro, Max or Ultra plan",
                _ => "Press l to show how much of your plan is used",
            };
            items.push(Item { row: None, left: cells(width, vec![(INDENT, quiet(text))]), right: None });
        }
        items.push(Item::gap());
        if sessions.is_empty() {
            items.push(Item {
                row: None,
                left: cells(width, vec![(INDENT, quiet("No tokens used in open sessions"))]),
                right: None,
            });
            continue;
        }
        items.push(Item {
            row: None,
            left: cells(context_at.saturating_sub(17), vec![(INDENT, quiet("Session")), (room_at, quiet("Project"))]),
            right: Some(numbers("Context".into(), "New".into(), "Cached".into(), "Written".into(), QUIET)),
        });
        for (address, s) in sessions {
            let room = s.room.as_ref().map(|r| format!("#{r}")).unwrap_or_default();
            let icon = d.agents.iter().find(|a| a.address == address).map_or("", |a| providers::icon(&a.agent.program));
            items.push(Item {
                left: cells(
                    context_at.saturating_sub(17),
                    vec![(0, quiet(icon)), (INDENT, plain(s.agent.clone())), (room_at, quiet(room))],
                ),
                row: Some(Row::Agent(address)),
                right: Some(numbers(context_of(s), short(s.input), short(s.cached), short(s.output), PLAIN)),
            });
        }
    }
    list(items, app.selected(), look, frame, area);
}

pub(crate) struct Setting {
    /// Only for the first of a group.
    pub heading: Option<&'static str>,
    pub label: String,
    pub value: String,
    /// Goes from one value to the next, without asking anything.
    pub steps: bool,
}

/// A setting as it stands. Paths are cut to fit into `width`.
pub(crate) fn setting(app: &App, d: &Overview, set: &Set, width: usize) -> Option<Setting> {
    let s = &d.settings;
    let (heading, label, value, steps) = match set {
        Set::Device => (Some("This computer"), "Name".to_string(), d.device.clone(), false),
        Set::Person => (None, "Your name".into(), d.person.clone(), false),
        Set::Network => (None, "Connections".into(), network_name(&s.network), false),
        Set::Remote => {
            let value = match &app.remote {
                Ok(Some(true)) => "On for new sessions".to_string(),
                Ok(Some(false)) => "Off".into(),
                Ok(None) => "As Claude Code decides".into(),
                Err(error) => error.clone(),
            };
            (None, "Remote Control".into(), value, false)
        }
        Set::Limits => {
            let value = match &app.limits {
                Ok(on) => if *on { "Shown on the Usage page" } else { "Not shown" }.to_string(),
                Err(error) => error.clone(),
            };
            (None, "Plan limits".into(), value, false)
        }
        Set::AccountSwitch => (None, "Account switch".into(), crate::switch::mode_name(&s.account_switch), false),
        Set::AccountSpares => {
            let value = match s.account_spares.as_str() {
                "" => "Every other account here".into(),
                "none" => "None".into(),
                names => names.into(),
            };
            (None, "Spare accounts".into(), value, false)
        }
        Set::AccountModels => {
            let value = if s.account_models.is_empty() { crate::switch::MODELS.into() } else { s.account_models.clone() };
            (None, "Models to switch to".into(), value, false)
        }
        Set::Room(name) => {
            let path = d.rooms.iter().find(|(n, _)| n == name).map(|(_, p)| p.display().to_string()).unwrap_or_default();
            let first = d.rooms.first().is_some_and(|(n, _)| n == name);
            let mut own = String::new();
            for (_, _, account) in d.room_settings.iter().filter(|(r, key, _)| r == name && key == "account") {
                own = format!(", {}", providers::label(account));
            }
            if d.room_settings.iter().any(|(r, key, _)| r == name && key == "account-switch") {
                own.push_str(", own account switch");
            }
            if d.room_settings.iter().any(|(r, key, _)| r == name && key != "account" && key != "account-switch") {
                own.push_str(", own lock settings");
            }
            let path = middle(&path, width.saturating_sub(VALUE + own.width() + 2));
            (first.then_some("Projects"), format!("#{name}"), format!("{path}{own}"), false)
        }
        Set::AddRoom => (d.rooms.is_empty().then_some("Projects"), "Link a project folder".into(), String::new(), false),
        Set::Help => (Some("Agents"), "Work from my computers".into(), help_name(&s.help).into(), true),
        Set::HelpAfter => (None, "Idle after".into(), span(s.help_after), true),
        Set::Level => (None, "New sessions start as".into(), s.level.name().into(), true),
        Set::Locks => (None, "File locks".into(), locks_name(&s.locks).into(), true),
        Set::LockMinutes => (None, "Locked after an edit".into(), format!("{} min", s.lock_minutes), true),
        Set::LockScope => (None, "Locks count".into(), scope_name(&s.lock_scope).into(), true),
        Set::Quiet => {
            let left = minutes_left(s.quiet_until);
            (Some("Messages"), "Quiet mode".into(), if left > 0 { format!("{left} min left") } else { "Off".into() }, true)
        }
        Set::Receipts => (None, "Say when I read them".into(), if s.receipts { "Yes" } else { "No" }.into(), true),
        Set::KeepDays => (None, "Keep them for".into(), days(&s.keep_days.to_string()), true),
        Set::Forget => (None, "Delete messages".into(), String::new(), false),
        Set::Coauthor => (Some("Co-authors in commits"), "Who is named".into(), coauthor_name(&s.coauthor).into(), true),
        Set::CoauthorHours => (None, "Help counts for".into(), format!("{} h", s.coauthor_hours), true),
        Set::Me => (None, "Others name me as".into(), me_name(s), false),
        Set::Credit(computer) => {
            let c = d.credits.iter().find(|c| c.computer == *computer)?;
            let state = if c.allowed { "named" } else { "not named" };
            (None, format!("{} on {computer}", c.credit.name), format!("{state}, as {}", c.credit.email), true)
        }
    };
    Some(Setting { heading, label, value, steps })
}

/// What a setting means.
pub(crate) fn help_name(help: &str) -> &'static str {
    match help {
        "asked" => "When this one is chosen",
        "idle" => "Also by itself when idle",
        _ => "Off",
    }
}

pub(crate) fn about_setting(set: &Set) -> &'static str {
    match set {
        Set::Device => "Part of each address, such as api@laptop.",
        Set::Person => "Shown to people you pair with.",
        Set::Network => {
            "Public servers help two computers find each other. They cannot read messages, but see addresses and times."
        }
        Set::Remote => {
            "Follow and steer new Claude Code sessions from claude.ai/code and the Claude app. It is Claude Code’s own setting."
        }
        Set::Limits => "How much of your Claude plan is used. Kinwire gets it as the status line of Claude Code.",
        Set::AccountSwitch => {
            "Off until you turn it on. Then a session can use another account here, including another agent, or another model, when a limit is hit, near, or at a custom amount."
        }
        Set::AccountSpares => "Accounts that may take the work, including other agents. Empty means every other account here.",
        Set::AccountModels => {
            "When a model has reached its own limit, the next of these is used. Empty means fable, then opus, sonnet and haiku."
        }
        Set::Room(_) => "Sessions opened in this folder belong to the project, with everyone who shares it.",
        Set::AddRoom => "A project is a folder that you can share with other people.",
        Set::Help => {
            "Agents on your other computers can begin sessions here, in folders that are linked. It needs Kinwire’s window open here."
        }
        Set::HelpAfter => {
            "Without work here for this long, and with the processor mostly free, it takes what waits for any computer."
        }
        Set::Level => {
            "Leads decide how shared work is split, and can take over file locks. One session’s level is set on the overview."
        }
        Set::Locks => "Automatic: a file is locked for the others while an agent edits it. Their locks stop edits here as well.",
        Set::LockMinutes => "Counts from the last edit. Agents can also lock files by name for longer.",
        Set::LockScope => {
            "Per git branch: agents on different branches can edit the same file. It needs this setting on both computers."
        }
        Set::Quiet => "Messages wait and come together when it ends. Urgent ones from people and leads get through.",
        Set::Receipts => "Senders see when their message was read here, by an agent or by you.",
        Set::KeepDays => "Older messages are deleted from this computer by themselves.",
        Set::Forget => "For good, and only on this computer.",
        Set::Coauthor => "Adds Co-authored-by lines, which GitHub shows. Only people you agree to are ever named.",
        Set::CoauthorHours => "Someone helped when their agent wrote to the session that makes the commit.",
        Set::Me => "What you share so that others can name you.",
        Set::Credit(_) => "Agree only if the name and address are really theirs. A change on their side asks you again.",
    }
}

fn settings(app: &App, d: &Overview, look: Look<'_>, frame: &mut Frame, area: Rect) {
    let [top, _, about] = Layout::vertical([Constraint::Min(4), Constraint::Length(1), Constraint::Length(2)]).areas(area);
    let chosen = app.selected();
    let width = area.width as usize;
    let mut items: Vec<Item> = Vec::new();
    for row in app.rows() {
        let Row::Set(set) = &row else { continue };
        let Some(Setting { heading, label, value, steps }) = setting(app, d, set, width) else { continue };
        if let Some(heading) = heading {
            if !items.is_empty() {
                items.push(Item::gap());
            }
            items.push(Item::heading(heading));
        }
        let here = chosen == Some(&row);
        let value = fit(&value, width.saturating_sub(VALUE + 2));
        let end = VALUE + value.width() + 1;
        let mut texts = vec![(0, quiet(label))];
        // The arrows stand around the value, which itself stays where it is.
        if steps && here {
            texts.push((VALUE - 2, Span::styled("‹", look.accent())));
        }
        texts.push((VALUE, plain(value)));
        if steps && here {
            texts.push((end, Span::styled("›", look.accent())));
        }
        items.push(Item { row: Some(row), left: cells(width, texts), right: None });
    }
    list(items, chosen, look, frame, top);
    let text = match chosen {
        Some(Row::Set(set)) => about_setting(set),
        _ => "",
    };
    let lines: Vec<Line> = wrap(text, width.min(100)).into_iter().map(|l| Line::from(quiet(l))).collect();
    frame.render_widget(Paragraph::new(lines), about);
}

/// A line in a dialog, with what hangs before it in the margin.
struct Said {
    mark: Option<Span<'static>>,
    line: Line<'static>,
    right: Option<Span<'static>>,
    hit: Option<Hit>,
}

impl From<Line<'static>> for Said {
    fn from(line: Line<'static>) -> Self {
        Self { mark: None, line, right: None, hit: None }
    }
}

fn dialog(layer: &Layer, app: &App, look: Look<'_>, frame: &mut Frame) {
    let full = frame.area();
    let mut width = full.width.saturating_sub(4).min(if matches!(layer, Layer::Reading { .. }) { 104 } else { 76 });
    // The same space at both sides, to the cell.
    width -= (full.width - width) % 2 * u16::from(width > 0);
    let inside = width.saturating_sub(8) as usize;
    let mut cursor = None;
    let (title, lines, scroll) = content(layer, app, look, inside, &mut cursor);
    let count = lines.len().min(60_000) as u16;
    let height = (count + 4).min(full.height.saturating_sub(2));
    let area =
        Rect { x: full.x + (full.width - width) / 2, y: full.y + (full.height - height) / 2, width, height }.intersection(full);
    let body = area.inner(Margin::new(4, 2));
    // Follows the cursor when a small window cannot show the whole form.
    let furthest = count.saturating_sub(body.height);
    // The chosen item is always in sight, however long the text above it is.
    let scroll = match layer {
        Layer::Menu { items, at, .. } | Layer::Agent { items, at, .. } => {
            let line = lines.len().saturating_sub(items.len() - at) as u16;
            (line + 1).saturating_sub(body.height)
        }
        _ => scroll,
    };
    let scroll = cursor.map_or(scroll, |(_, y): (u16, u16)| y.saturating_sub(body.height.saturating_sub(1))).min(furthest);
    frame.render_widget(Clear, area);
    look.hit(area, Hit::Nothing);
    let title = Span::styled(format!(" {title} "), STRONG.remove_modifier(Modifier::DIM));
    let title = Line::from(vec![Span::styled("──", QUIET), title]);
    frame.render_widget(Block::bordered().border_type(BorderType::Rounded).border_style(QUIET).title(title), area);
    for (n, said) in lines.into_iter().skip(scroll as usize).take(body.height as usize).enumerate() {
        let line = Rect { y: body.y + n as u16, height: 1, ..body };
        if let Some(hit) = said.hit {
            look.hit(Rect { x: line.x.saturating_sub(EDGE), width: line.width + EDGE, ..line }, hit);
        }
        if let Some(mark) = said.mark {
            hang(mark, frame, line);
        }
        frame.render_widget(said.line, line);
        if let Some(right) = said.right {
            frame.render_widget(Line::from(right).right_aligned(), line);
        }
    }
    if let Some((x, y)) = cursor
        && body.width > 0
        && body.height > 0
    {
        frame.set_cursor_position(Position::new(body.x + x.min(body.width - 1), body.y + (y - scroll).min(body.height - 1)));
    }
}

fn content(layer: &Layer, app: &App, look: Look<'_>, width: usize, cursor: &mut Option<(u16, u16)>) -> (String, Vec<Said>, u16) {
    let text = |text: &str| wrap(text, width).into_iter().map(|l| Line::from(l).into()).collect::<Vec<Said>>();
    let blank = || Said::from(Line::default());
    let option = |label: &str, here: bool, chosen: bool| Said {
        mark: here.then(|| Span::styled("›", look.accent())),
        line: Line::from(Span::styled(fit(label, width.saturating_sub(3)), if here { PLAIN } else { QUIET })),
        right: chosen.then(|| plain("✓")),
        hit: None,
    };
    match layer {
        Layer::Session => (String::new(), Vec::new(), 0),
        Layer::Help => {
            let rows = [
                ("↑ ↓", "Move through the list"),
                ("enter", "Open what is chosen"),
                ("← →", "Change a setting"),
                ("tab, 1 to 6", "Go to another page"),
                ("m", "Write a message"),
                ("r", "Reply to a message"),
                ("d", "Delete a message"),
                ("a", "Add a computer"),
                ("n", "Start a test run, on the page Tests"),
                ("f", "Choose which projects are shown"),
                ("v", "Read the whole session of an agent"),
                ("esc", "Go back, or quit"),
                ("q", "Quit"),
                ("", "Kinwire keeps running after you quit"),
                ("mouse", "Click to choose, click again to open"),
                ("", "To mark text, hold option or shift"),
            ];
            let lines = rows
                .iter()
                .map(|(key, what)| Line::from(cells(width, vec![(0, plain(*key)), (14, quiet(*what))])).into())
                .collect();
            ("Keys".into(), lines, 0)
        }
        Layer::Note { title, text: body } => (fit(title, width), text(body), 0),
        Layer::Paired { name, person } => {
            let whose = if person.is_empty() {
                format!("{name} is now one of your computers.")
            } else {
                format!("{name} belongs to {person}.")
            };
            let mut lines = vec![
                Said { mark: Some(Span::styled("✓", look.good())), line: Line::from(whose), right: None, hit: None },
                blank(),
            ];
            lines.extend(text(
                "Open new Claude Code sessions in the project on both computers. Then ask one of them “Who is on kinwire?”",
            ));
            ("Paired".into(), lines, 0)
        }
        Layer::Agent { address, items, at } => {
            let found = app.data.as_ref().and_then(|d| Some((d, d.agents.iter().find(|a| a.address == *address)?)));
            let mut lines: Vec<Said> = match found {
                Some((d, a)) => about_agent(app, d, a, look, width).into_iter().map(Said::from).collect(),
                None => text("This session is not open any more."),
            };
            if let Some((d, a)) = found {
                if !a.address.ends_with(&format!("@{}", d.device)) {
                    lines.push(blank());
                    lines.extend(text(&format!(
                        "Its say here: {}. That is set on its own computer, up to what you allow the computer.",
                        a.agent.level.name()
                    )));
                }
                if a.agent.quiet {
                    lines.push(blank());
                    lines
                        .extend(text("It wants quiet for now, so messages wait. Urgent ones from people and leads get through."));
                }
            }
            lines.push(blank());
            lines.extend(
                items
                    .iter()
                    .enumerate()
                    .map(|(n, (label, _))| Said { hit: Some(Hit::Item(n)), ..option(label, n == *at, false) }),
            );
            (fit(address, width), lines, 0)
        }
        Layer::Menu { title, text: body, items, at, chosen } => {
            let mut lines = Vec::new();
            if !body.is_empty() {
                lines.extend(text(body));
                lines.push(blank());
            }
            lines.extend(
                items
                    .iter()
                    .enumerate()
                    .map(|(n, (label, _))| Said { hit: Some(Hit::Item(n)), ..option(label, n == *at, *chosen == Some(n)) }),
            );
            (fit(title, width), lines, 0)
        }
        Layer::Rooms { items, at, peer } => {
            let mut lines = text(match peer {
                Some(_) => "Tick the projects their agents can reach.",
                None => "Which projects may they reach? They see nothing else on this computer.",
            });
            lines.push(blank());
            lines.extend(items.iter().enumerate().map(|(n, (name, on))| Said {
                hit: Some(Hit::Item(n)),
                ..option(&format!("[{}] #{name}", if *on { "x" } else { " " }), n == *at, false)
            }));
            if peer.is_none() {
                lines.push(blank());
                lines
                    .push(Said { hit: Some(Hit::Item(items.len())), ..option("Link another folder", *at == items.len(), false) });
            }
            (peer.as_ref().map_or("Share projects".into(), |p| format!("Projects shared with {p}")), lines, 0)
        }
        Layer::Spares { items, at } => {
            let mut lines = text("Tick the accounts that may take the work. Leave them all on to use every other account here.");
            lines.push(blank());
            if items.is_empty() {
                lines.extend(text("No account is signed in here."));
            }
            lines.extend(items.iter().enumerate().map(|(n, (key, on))| {
                let label = format!("[{}] {}", if *on { "x" } else { " " }, providers::label(key));
                Said { hit: Some(Hit::Item(n)), ..option(&label, n == *at, false) }
            }));
            ("Spare accounts".into(), lines, 0)
        }
        Layer::Code { code, long, mine, rooms, expires, copied, .. } => {
            let short = code.short.as_ref().filter(|_| !long);
            let mut lines = text(match short {
                Some(_) => "On the other computer, open kinwire, press a, choose “I was sent a code” and type:",
                None => {
                    "This long code is for computers that cannot use a short one. It is copied, so paste it in kinwire on the other computer."
                }
            });
            lines.push(blank());
            match short {
                Some(short) => lines.push(Line::from(strong(short.clone())).into()),
                None => lines.extend(wrap(&code.long, width).into_iter().map(|l| Line::from(quiet(l)).into())),
            }
            lines.push(blank());
            lines.extend(text(&match mine {
                true => "That computer will then reach every session here, so give the code to nobody else.".to_string(),
                false => format!("Give it to the other person privately. It lets their agents into #{}.", rooms.join(" and #")),
            }));
            lines.push(blank());
            let left = ((expires - now()).max(0) as u64).div_ceil(60_000);
            let (mark, words) = match (*expires > now(), copied) {
                (false, _) => {
                    (Some(Span::styled("!", look.warn())), "This code has expired. Close it and make a new one".to_string())
                }
                (_, true) => (
                    Some(Span::styled("✓", look.good())),
                    format!("Copied. Works once, for {left} more min. Waiting for the other computer…"),
                ),
                _ => (None, format!("Works once, for {left} more min. Waiting for the other computer…")),
            };
            for (n, l) in wrap(&words, width).into_iter().enumerate() {
                lines.push(Said { mark: mark.clone().filter(|_| n == 0), line: Line::from(quiet(l)), right: None, hit: None });
            }
            ("Pair a computer".into(), lines, 0)
        }
        Layer::Ask { title, hint, fields, at, problem, .. } => {
            let mut lines = text(hint);
            for (n, field) in fields.iter().enumerate() {
                let here = n == *at;
                lines.push(blank());
                lines.push(Line::from(if here { plain(field.label) } else { quiet(field.label) }).into());
                let (shown, x) = window(field, width);
                if here {
                    *cursor = Some((x as u16, lines.len() as u16));
                }
                let rest = width.saturating_sub(shown.width());
                let line = Line::from(Span::styled(shown + &" ".repeat(rest), Style::new().add_modifier(Modifier::UNDERLINED)));
                lines.push(Said { hit: Some(Hit::Item(n)), ..line.into() });
            }
            lines.push(blank());
            match (problem.is_empty(), app.busy()) {
                (false, _) => lines.extend(wrap(problem, width).into_iter().enumerate().map(|(n, l)| Said {
                    mark: (n == 0).then(|| Span::styled("!", look.bad())),
                    line: Line::from(l),
                    right: None,
                    hit: None,
                })),
                (_, Some(busy)) => lines.push(Line::from(quiet(format!("{busy}…"))).into()),
                _ => lines.push(blank()),
            }
            ((*title).into(), lines, 0)
        }
        Layer::Write { shown, text: field, urgent, on_tick, problem, .. } => {
            let mut lines = Vec::new();
            let flow = flow(&field.text, width);
            let row = flow.iter().rposition(|part| part.start <= field.at).unwrap_or(0);
            let before: usize = field.text[flow[row].start..field.at].iter().map(|c| c.width().unwrap_or(0)).sum();
            if !on_tick {
                *cursor = Some((before as u16, row as u16));
            }
            let count = flow.len().max(3);
            for n in 0..count {
                let part: String =
                    flow.get(n).map(|part| field.text[part.clone()].iter().filter(|c| **c != '\n').collect()).unwrap_or_default();
                let style = if n + 1 == count { Style::new().add_modifier(Modifier::UNDERLINED) } else { PLAIN };
                let rest = width.saturating_sub(part.width());
                lines.push(Line::from(Span::styled(part + &" ".repeat(rest), style)).into());
            }
            lines.push(blank());
            let tick = format!("[{}] Urgent, gets through quiet mode", if *urgent { "x" } else { " " });
            if *on_tick {
                *cursor = Some((1, lines.len() as u16));
            }
            lines.push(Said { hit: Some(Hit::Tick), ..option(&tick, *on_tick, false) });
            lines.push(blank());
            match (problem.is_empty(), app.busy()) {
                (false, _) => lines.extend(wrap(problem, width).into_iter().enumerate().map(|(n, l)| Said {
                    mark: (n == 0).then(|| Span::styled("!", look.bad())),
                    line: Line::from(l),
                    right: None,
                    hit: None,
                })),
                (_, Some(busy)) => lines.push(Line::from(quiet(format!("{busy}…"))).into()),
                _ => lines.push(blank()),
            }
            (fit(&format!("To {shown}"), width), lines, 0)
        }
        Layer::Reading { letter: l, scroll } => {
            let time = match ago(l.sent_at).as_str() {
                "now" => "Just now".to_string(),
                time => format!("{time} ago"),
            };
            let place = l.room.as_ref().map(|r| format!(", in #{r}")).unwrap_or_default();
            let person = l.person.as_ref().filter(|_| l.human.is_none()).map(|p| format!(" ({p})")).unwrap_or_default();
            let read = if l.read_at > 0 && !l.incoming { format!(", {}", crate::mcp::fate(l)) } else { String::new() };
            let mut head = vec![quiet(format!("{time}{place}{read}"))];
            if let Some(state) = state_of(l, look).filter(|_| read.is_empty()) {
                head.push(plain("  "));
                head.extend(state);
            }
            let mut lines = vec![Said::from(Line::from(head))];
            if !l.note.is_empty() && held_until(l).is_none() {
                lines.extend(wrap(&l.note, width).into_iter().map(|t| Said::from(Line::from(quiet(t)))));
            }
            lines.push(blank());
            lines.extend(text(&l.text.replace('\t', "    ")));
            let title = app.data.as_ref().map_or_else(|| l.from.clone(), |d| who(d, l).replacen(" →", &format!("{person} →"), 1));
            (fit(&title, width), lines, *scroll)
        }
    }
}

/// The part of a long text around the cursor, and where the cursor is in it.
fn window(field: &Field, width: usize) -> (String, usize) {
    let mut start = 0;
    let wide = |from: usize, to: usize| field.text[from..to].iter().map(|c| c.width().unwrap_or(0)).sum::<usize>();
    while start < field.at && wide(start, field.at) >= width {
        start += 1;
    }
    let mut shown = String::new();
    for c in &field.text[start..] {
        if shown.width() + c.width().unwrap_or(0) > width {
            break;
        }
        shown.push(*c);
    }
    (shown, wide(start, field.at))
}

/// Where the lines of a text begin and end when words are kept whole.
fn flow(text: &[char], width: usize) -> Vec<std::ops::Range<usize>> {
    let width = width.max(8);
    let mut lines = Vec::new();
    let (mut start, mut used, mut gap) = (0, 0, None);
    for (n, c) in text.iter().enumerate() {
        if *c == '\n' {
            lines.push(start..n);
            (start, used, gap) = (n + 1, 0, None);
            continue;
        }
        let wide = c.width().unwrap_or(0);
        if used + wide > width {
            let cut = gap.filter(|at| *at > start).unwrap_or(n);
            lines.push(start..cut);
            used = text[cut..n].iter().map(|c| c.width().unwrap_or(0)).sum();
            (start, gap) = (cut, None);
        }
        used += wide;
        if *c == ' ' {
            gap = Some(n + 1);
        }
    }
    lines.push(start..text.len());
    lines
}
