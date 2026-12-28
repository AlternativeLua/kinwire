use super::{App, Field, Layer, Row, Set, Tab};
use crate::mcp;
use crate::node::{Letter, Overview, Settings};
use crate::wire::{Level, now};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The terminal's own colours, so it fits light and dark themes alike.
#[derive(Clone, Copy)]
struct Look {
    color: bool,
}

impl Look {
    fn tint(self, color: Color) -> Style {
        if self.color { Style::new().fg(color) } else { Style::new() }
    }
    fn accent(self) -> Style {
        self.tint(Color::Cyan).add_modifier(Modifier::BOLD)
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

const QUIET: Style = Style::new().add_modifier(Modifier::DIM);
const STRONG: Style = Style::new().add_modifier(Modifier::BOLD);

type Item = (Option<Row>, Line<'static>);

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

fn column(text: &str, width: usize) -> String {
    let text = fit(text, width.saturating_sub(1));
    let gap = width.saturating_sub(text.width());
    text + &" ".repeat(gap)
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            if !line.is_empty() && line.width() + 1 + word.width() > width {
                lines.push(std::mem::take(&mut line));
            } else if !line.is_empty() {
                line.push(' ');
            }
            for c in word.chars() {
                if line.width() + c.width().unwrap_or(0) > width {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(c);
            }
        }
        lines.push(line);
    }
    lines
}

fn ago(ms: i64) -> String {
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
        "everyone" => "Everyone in the room",
        _ => "Off",
    }
}

pub fn me_name(s: &Settings) -> String {
    s.credit.as_ref().map_or("Not shared".into(), |c| format!("{} <{}>", c.name, c.email))
}

fn network_name(mode: &str) -> String {
    match mode {
        "public" => "Anywhere, with help from public servers".into(),
        "direct" => "Only my own network".into(),
        url => url.into(),
    }
}

pub fn draw(app: &App, frame: &mut Frame) {
    let look = Look { color: app.color };
    let area = frame.area().inner(Margin::new(2, 0));
    let [head, _, body, status, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    header(app, look, frame, head);
    match &app.data {
        Some(data) => match app.tab {
            Tab::Overview => overview(app, data, look, frame, body),
            Tab::Messages => messages(app, data, look, frame, body),
            Tab::Settings => settings(app, data, look, frame, body),
        },
        None if app.problem.is_none() => frame.render_widget(quiet("Connecting to the background program…"), body),
        None => {}
    }
    let line = match (&app.problem, app.busy, &app.toast) {
        (Some(problem), ..) => Line::from(vec![Span::styled("Not connected: ", look.bad()), plain(problem.clone()), quiet(". Press s to start kinwire")]),
        (_, Some(busy), _) => Line::from(quiet(format!("{busy}…"))),
        (_, _, Some((good, text, _))) if !text.is_empty() => {
            let style = if *good { look.good() } else { look.bad() };
            Line::from(Span::styled(if *good { text.clone() } else { format!("Not done: {text}") }, style))
        }
        _ => Line::default(),
    };
    frame.render_widget(line, status);
    frame.render_widget(keys(hints(app)), foot);
    if let Some(layer) = app.layers.last() {
        for part in [head, body, status] {
            frame.buffer_mut().set_style(part, QUIET);
        }
        dialog(layer, app, look, frame);
    }
}

fn header(app: &App, look: Look, frame: &mut Frame, area: Rect) {
    let mut left = vec![strong("Kinwire"), plain("    ")];
    for tab in Tab::ALL {
        let style = if tab == app.tab { look.accent().add_modifier(Modifier::UNDERLINED) } else { QUIET };
        left.push(Span::styled(tab.name(), style));
        left.push(plain("   "));
    }
    frame.render_widget(Line::from(left), area);
    if let Some(d) = &app.data
        && area.width > 70
    {
        frame.render_widget(Line::from(quiet(format!("{} · {}", d.device, d.person))).right_aligned(), area);
    }
}

fn keys(hints: Vec<(&'static str, &'static str)>) -> Line<'static> {
    let mut spans = Vec::new();
    for (key, what) in hints {
        spans.push(strong(key));
        spans.push(quiet(format!(" {what}    ")));
    }
    Line::from(spans)
}

fn hints(app: &App) -> Vec<(&'static str, &'static str)> {
    if let Some(top) = app.layers.last() {
        return match top {
            Layer::Help | Layer::Note { .. } | Layer::Paired { .. } => vec![("enter", "Close")],
            Layer::Reading { .. } => vec![("↑↓", "Scroll"), ("esc", "Close")],
            Layer::Menu { .. } => vec![("↑↓", "Move"), ("enter", "Choose"), ("esc", "Back")],
            Layer::Ask { fields, .. } if fields.len() > 1 => vec![("tab", "Next field"), ("enter", "Continue"), ("esc", "Back")],
            Layer::Ask { .. } => vec![("enter", "Continue"), ("esc", "Back")],
            Layer::Rooms { .. } => vec![("space", "Tick"), ("enter", "Continue"), ("esc", "Back")],
            Layer::Code { .. } => vec![("c", "Copy"), ("esc", "Close; the code keeps working")],
        };
    }
    let what = match app.selected() {
        Some(Row::Here) => "Settings",
        Some(Row::Agent(_)) => "Details",
        Some(Row::Letter(_)) => "Read",
        Some(Row::Set(_)) => "Change",
        _ => "Actions",
    };
    vec![("↑↓", "Move"), ("enter", what), ("a", "Add computer"), ("tab", "Next page"), ("?", "Help"), ("q", "Quit")]
}

/// Draws a list so that the chosen row is always in sight.
fn list(items: Vec<Item>, chosen: Option<&Row>, look: Look, frame: &mut Frame, area: Rect) {
    let height = area.height as usize;
    let at = items.iter().position(|(row, _)| row.is_some() && row.as_ref() == chosen).unwrap_or(0);
    let skip = if items.len() <= height { 0 } else { at.saturating_sub(height * 2 / 3).min(items.len() - height) };
    for (n, (row, line)) in items.into_iter().skip(skip).take(height).enumerate() {
        let here = row.is_some() && row.as_ref() == chosen;
        let mut spans = vec![Span::styled(if here { "› " } else { "  " }, look.accent())];
        spans.extend(line.spans);
        let line = Line::from(spans);
        let line = if here { line.patch_style(STRONG) } else { line };
        frame.render_widget(line, Rect { y: area.y + n as u16, height: 1, ..area });
    }
}

fn overview(app: &App, d: &Overview, look: Look, frame: &mut Frame, area: Rect) {
    let (left, right) = if area.width >= 100 {
        let [left, _, right] =
            Layout::horizontal([Constraint::Percentage(54), Constraint::Length(4), Constraint::Min(20)]).areas(area);
        (left, Some(right))
    } else if area.height >= 20 {
        let [top, _, bottom] =
            Layout::vertical([Constraint::Min(8), Constraint::Length(1), Constraint::Length(area.height / 3)]).areas(area);
        (top, Some(bottom))
    } else {
        (area, None)
    };
    list(overview_items(d, look, (left.width as usize).saturating_sub(2)), app.selected(), look, frame, left);
    if let Some(right) = right {
        recent(d, look, frame, right);
    }
}

fn overview_items(d: &Overview, look: Look, width: usize) -> Vec<Item> {
    let gap = || (None, Line::default());
    let agents = |at: &str| {
        let end = format!("@{at}");
        d.agents
            .iter()
            .filter(|a| a.address.ends_with(&end))
            .map(|a| {
                let room = a.agent.room.as_ref().map(|r| format!("#{r}")).unwrap_or_default();
                let level = match a.agent.level {
                    Level::Member => "",
                    other => other.name(),
                };
                let used = 2 + 16 + 14 + 8;
                let line = Line::from(vec![
                    plain("  "),
                    plain(column(&a.agent.name, 16)),
                    quiet(column(&room, 14)),
                    Span::styled(column(level, 8), if a.agent.level == Level::Lead { look.accent() } else { QUIET }),
                    quiet(fit(a.agent.working_on.as_deref().unwrap_or_default(), width.saturating_sub(used))),
                ]);
                (Some(Row::Agent(a.address.clone())), line)
            })
            .collect::<Vec<Item>>()
    };
    let mut items: Vec<Item> = vec![(Some(Row::Here), Line::from(vec![strong(column(&d.device, 18)), quiet("this computer")]))];
    let own = agents(&d.device);
    if own.is_empty() {
        items.push((None, Line::from(quiet("  No sessions are open here"))));
    }
    items.extend(own);
    for p in &d.peers {
        items.push(gap());
        let whose = if p.mine { "yours".to_string() } else { p.person.clone() };
        let (state, style) = match (p.paused, p.online, &p.problem) {
            (true, ..) => ("paused".to_string(), look.warn()),
            (_, true, _) => (p.path.as_ref().map_or("online".into(), |path| format!("online, {}", path.trim_start_matches("direct, "))), look.good()),
            (_, _, Some(problem)) => (format!("offline, {problem}"), look.warn()),
            _ => ("offline".into(), QUIET),
        };
        let state = fit(&state, width.saturating_sub(18 + 14));
        items.push((
            Some(Row::Computer(p.name.clone())),
            Line::from(vec![strong(column(&p.name, 18)), quiet(column(&whose, 14)), Span::styled(state, style)]),
        ));
        items.extend(agents(&p.name));
    }
    if d.peers.is_empty() {
        items.push(gap());
        items.push((None, Line::from(vec![plain("No other computers yet. Press "), strong("a"), plain(" to add one")])));
    }
    items.push(gap());
    items.push((None, Line::from(strong("Locked files"))));
    if d.locks.is_empty() {
        items.push((None, Line::from(quiet("  None"))));
    }
    let wide = width.saturating_sub(2 + 20 + 12).max(12);
    items.extend(d.locks.iter().map(|l| {
        let left = if l.ignored { "ignored here".to_string() } else { mcp::left(l) };
        let line = Line::from(vec![plain("  "), plain(column(&tail(&l.path, wide - 1), wide)), quiet(column(&l.holder, 20)), quiet(fit(&left, 12))]);
        (Some(Row::Lock(l.id.clone())), line)
    }));
    items
}

/// The end of a path says more than its beginning.
fn tail(path: &str, width: usize) -> String {
    if path.width() <= width {
        return path.to_string();
    }
    let mut kept: Vec<char> = Vec::new();
    let mut used = 1;
    for c in path.chars().rev() {
        used += c.width().unwrap_or(0);
        if used > width {
            break;
        }
        kept.push(c);
    }
    std::iter::once('…').chain(kept.into_iter().rev()).collect()
}

fn state_of(l: &Letter, look: Look) -> Option<Span<'static>> {
    match l.state.as_str() {
        "queued" => Some(Span::styled("waiting for that computer", look.warn())),
        "waiting" => Some(Span::styled("waiting for a session", look.warn())),
        "refused" => Some(Span::styled("refused", look.bad())),
        "stored" => Some(Span::styled("waits there for a session", look.warn())),
        _ => None,
    }
}

fn recent(d: &Overview, look: Look, frame: &mut Frame, area: Rect) {
    let width = area.width as usize;
    let mut lines = vec![Line::from(strong("Messages"))];
    if d.letters.is_empty() {
        lines.push(Line::from(quiet("None yet")));
    }
    let room = (area.height as usize).saturating_sub(1);
    let count = (room / 3).max(1);
    for l in d.letters.iter().skip(d.letters.len().saturating_sub(count)) {
        let who = fit(&format!("{} → {}", l.from, l.to), width.saturating_sub(34).max(20));
        let mut head = vec![plain(who), quiet(format!("  {}", ago(l.sent_at)))];
        if let Some(state) = state_of(l, look) {
            head.extend([plain("  "), state]);
        }
        lines.push(Line::from(head));
        lines.push(Line::from(quiet(fit(&l.text, width))));
        lines.push(Line::default());
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn messages(app: &App, d: &Overview, look: Look, frame: &mut Frame, area: Rect) {
    if d.letters.is_empty() {
        let text = vec![Line::from("No messages yet"), Line::from(quiet("Ask a session: \"Who is on kinwire? Say hello to them.\""))];
        frame.render_widget(Paragraph::new(text), area);
        return;
    }
    let width = (area.width as usize).saturating_sub(2);
    let who = (width / 3).clamp(18, 44);
    let items = d
        .letters
        .iter()
        .rev()
        .map(|l| {
            let mut spans = vec![quiet(column(&ago(l.sent_at), 8)), plain(column(&format!("{} → {}", l.from, l.to), who))];
            let state = state_of(l, look);
            let taken = state.as_ref().map_or(0, |s| s.content.width() + 2);
            if let Some(state) = state {
                spans.extend([state, plain("  ")]);
            }
            spans.push(quiet(fit(&l.text, width.saturating_sub(8 + who + taken))));
            (Some(Row::Letter(l.seq)), Line::from(spans))
        })
        .collect();
    list(items, app.selected(), look, frame, area);
}

fn settings(app: &App, d: &Overview, look: Look, frame: &mut Frame, area: Rect) {
    let [top, _, about] = Layout::vertical([Constraint::Min(4), Constraint::Length(1), Constraint::Length(2)]).areas(area);
    let s = &d.settings;
    let chosen = app.selected().cloned();
    let width = (area.width as usize).saturating_sub(2);
    let mut items: Vec<Item> = Vec::new();
    let mut add = |heading: Option<&str>, set: Set, label: &str, value: String, steps: bool| {
        if let Some(heading) = heading {
            if !items.is_empty() {
                items.push((None, Line::default()));
            }
            items.push((None, Line::from(strong(heading.to_string()))));
        }
        let row = Some(Row::Set(set));
        let value = fit(&value, width.saturating_sub(30));
        let value = if steps && row == chosen { format!("‹ {value} ›") } else { value };
        let value = if row == chosen { Span::styled(value, look.accent()) } else { plain(value) };
        items.push((row, Line::from(vec![plain("  "), plain(column(label, 26)), value])));
    };
    add(Some("This computer"), Set::Device, "Name", d.device.clone(), false);
    add(None, Set::Person, "Your name", d.person.clone(), false);
    add(None, Set::Network, "Connections", network_name(&s.network), false);
    for (n, (name, path)) in d.rooms.iter().enumerate() {
        add((n == 0).then_some("Rooms"), Set::Room(name.clone()), &format!("#{name}"), tail(&path.display().to_string(), width.saturating_sub(30)), false);
    }
    add(d.rooms.is_empty().then_some("Rooms"), Set::AddRoom, "Link a project folder", String::new(), false);
    add(Some("Agents"), Set::Level, "New sessions start as", s.level.name().into(), true);
    add(None, Set::Locks, "File locks", locks_name(&s.locks).into(), true);
    add(None, Set::LockMinutes, "Locked after an edit for", format!("{} min", s.lock_minutes), true);
    add(Some("Co-authors in commits"), Set::Coauthor, "Who is named", coauthor_name(&s.coauthor).into(), true);
    add(None, Set::CoauthorHours, "Help counts for", format!("{} h", s.coauthor_hours), true);
    add(None, Set::Me, "Others name me as", me_name(s), false);
    for c in &d.credits {
        let state = if c.allowed { "Named" } else { "Not named" };
        add(None, Set::Credit(c.computer.clone()), &format!("{} ({})", c.credit.name, c.computer), format!("{state}, as {}", c.credit.email), true);
    }
    list(items, chosen.as_ref(), look, frame, top);
    let text = match &chosen {
        Some(Row::Set(set)) => match set {
            Set::Device => "Part of each address, such as api@laptop.",
            Set::Person => "Shown to people you pair with.",
            Set::Network => "Public servers help two computers find each other. They cannot read messages, but see addresses and times.",
            Set::Room(_) => "Sessions opened in this folder are in the room, with everyone who shares it.",
            Set::AddRoom => "A room is one project folder that you can share with other people.",
            Set::Level => "Leads decide how shared work is split, and can take over file locks. Set one session's level on the overview page.",
            Set::Locks => "Automatic: a file is locked for the others while an agent edits it. Their locks stop edits here as well.",
            Set::LockMinutes => "Counts from the last edit. Agents can also lock files by name for longer.",
            Set::Coauthor => "Adds Co-authored-by lines, which GitHub shows. Only people you agree to below are ever named.",
            Set::CoauthorHours => "Someone helped when their agent wrote to the session that makes the commit.",
            Set::Me => "What you share so that others can name you. Needed on each side.",
            Set::Credit(_) => "Agree only if the name and address are really theirs. A change on their side asks you again.",
        },
        _ => "",
    };
    let lines: Vec<Line> = wrap(text, width).into_iter().map(|l| Line::from(quiet(format!("  {l}")))).collect();
    frame.render_widget(Paragraph::new(lines), about);
}

fn dialog(layer: &Layer, app: &App, look: Look, frame: &mut Frame) {
    let full = frame.area();
    let width = full.width.saturating_sub(4).min(if matches!(layer, Layer::Reading { .. }) { 100 } else { 74 });
    let inside = width.saturating_sub(6) as usize;
    let mut cursor = None;
    let (title, lines, scroll) = content(layer, app, look, inside, &mut cursor);
    let height = (lines.len() as u16 + 4).min(full.height.saturating_sub(2));
    let area = Rect { x: full.x + (full.width - width) / 2, y: full.y + (full.height - height) / 2, width, height };
    let shown = height.saturating_sub(4);
    let furthest = (lines.len() as u16).saturating_sub(shown);
    // Follows the cursor when a small window cannot show the whole form.
    let scroll = cursor.map_or(scroll, |(_, y): (u16, u16)| y.saturating_sub(shown.saturating_sub(1))).min(furthest);
    frame.render_widget(Clear, area);
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(QUIET).title(Span::styled(format!(" {title} "), STRONG.remove_modifier(Modifier::DIM)));
    frame.render_widget(block, area);
    let body = area.inner(Margin::new(3, 2));
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), body);
    if let Some((x, y)) = cursor {
        frame.set_cursor_position(Position::new(body.x + x.min(body.width.saturating_sub(1)), body.y + y - scroll));
    }
}

fn content(layer: &Layer, app: &App, look: Look, width: usize, cursor: &mut Option<(u16, u16)>) -> (String, Vec<Line<'static>>, u16) {
    let text = |text: &str| wrap(text, width).into_iter().map(Line::from).collect::<Vec<_>>();
    let options = |labels: Vec<String>, at: usize| {
        labels
            .into_iter()
            .enumerate()
            .map(|(n, label)| {
                let here = n == at;
                let style = if here { STRONG } else { Style::new() };
                Line::from(vec![Span::styled(if here { "› " } else { "  " }, look.accent()), Span::styled(fit(&label, width.saturating_sub(2)), style)])
            })
            .collect::<Vec<_>>()
    };
    match layer {
        Layer::Help => {
            let rows = [
                ("↑ ↓", "Move through the list"),
                ("enter", "Open what is chosen"),
                ("← →", "Change a setting"),
                ("tab, 1 2 3", "Go to another page"),
                ("a", "Add a computer"),
                ("esc", "Close or go back"),
                ("q", "Quit; kinwire keeps running"),
            ];
            let lines = rows.iter().map(|(key, what)| Line::from(vec![strong(column(key, 14)), plain(*what)])).collect();
            ("Keys".into(), lines, 0)
        }
        Layer::Note { title, text: body } => (title.clone(), text(body), 0),
        Layer::Paired { name, person } => {
            let whose = if person.is_empty() { format!("{name} is now one of your computers.") } else { format!("{name} belongs to {person}.") };
            let mut lines = vec![Line::from(Span::styled(whose, look.good())), Line::default()];
            lines.extend(text("Open new Claude Code sessions in the project on both computers. Then ask one of them: \"Who is on kinwire?\""));
            ("Paired".into(), lines, 0)
        }
        Layer::Menu { title, text: body, items, at } => {
            let mut lines = Vec::new();
            if !body.is_empty() {
                lines.extend(text(body));
                lines.push(Line::default());
            }
            lines.extend(options(items.iter().map(|(label, _)| label.clone()).collect(), *at));
            (fit(title, width), lines, 0)
        }
        Layer::Rooms { items, at, peer } => {
            let mut lines = text(match peer {
                Some(_) => "Tick the rooms their agents can reach.",
                None => "Which rooms may they reach? They see nothing else on this computer.",
            });
            lines.push(Line::default());
            let mut labels: Vec<String> = items.iter().map(|(name, on)| format!("[{}] #{name}", if *on { "x" } else { " " })).collect();
            if peer.is_none() {
                labels.push("Link another folder".into());
            }
            lines.extend(options(labels, *at));
            (peer.as_ref().map_or("Share rooms".into(), |p| format!("Rooms shared with {p}")), lines, 0)
        }
        Layer::Code { code, mine, rooms, expires, copied, .. } => {
            let mut lines = text(&match mine {
                true => "Run this on your other computer. It will reach every session here, so do not give it to anyone.".to_string(),
                false => format!("Send this to the other person privately. It lets their agents into #{}.", rooms.join(" and #")),
            });
            lines.push(Line::default());
            lines.extend(wrap(&format!("kinwire join {code}"), width).into_iter().map(|l| Line::from(Span::styled(l, look.accent()))));
            lines.push(Line::default());
            let left = (expires - now()).max(0) / 60_000 + 1;
            let state = match (*expires > now(), copied) {
                (false, _) => Span::styled("This code has expired. Close it and make a new one", look.warn()),
                (_, true) => Span::styled(format!("Copied. Works once, for {left} more min. Waiting for the other computer…"), look.good()),
                _ => quiet(format!("Works once, for {left} more min. Waiting for the other computer…")),
            };
            lines.extend(wrap(&state.content, width).into_iter().map(|l| Line::from(Span::styled(l, state.style))));
            ("Pair a computer".into(), lines, 0)
        }
        Layer::Ask { title, hint, fields, at, problem, .. } => {
            let mut lines = text(hint);
            for (n, field) in fields.iter().enumerate() {
                lines.push(Line::default());
                lines.push(Line::from(if n == *at { strong(field.label) } else { quiet(field.label) }));
                let (shown, x) = window(field, width);
                if n == *at {
                    *cursor = Some((x as u16, lines.len() as u16));
                }
                let blank = width.saturating_sub(shown.width());
                lines.push(Line::from(Span::styled(shown + &" ".repeat(blank), Style::new().add_modifier(Modifier::UNDERLINED))));
            }
            lines.push(Line::default());
            match (problem.is_empty(), app.busy) {
                (false, _) => lines.extend(wrap(problem, width).into_iter().map(|l| Line::from(Span::styled(l, look.bad())))),
                (_, Some(busy)) => lines.push(Line::from(quiet(format!("{busy}…")))),
                _ => lines.push(Line::default()),
            }
            ((*title).into(), lines, 0)
        }
        Layer::Reading { letter: l, scroll } => {
            let place = l.room.as_ref().map(|r| format!(", in #{r}")).unwrap_or_default();
            let person = l.person.as_ref().map(|p| format!(" ({p})")).unwrap_or_default();
            let mut head = vec![quiet(format!("{} ago{place}", ago(l.sent_at)).replace("now ago", "Just now"))];
            if let Some(state) = state_of(l, look) {
                head.extend([plain("  "), state]);
            }
            let mut lines = vec![Line::from(head)];
            if !l.note.is_empty() {
                lines.extend(wrap(&l.note, width).into_iter().map(|t| Line::from(quiet(t))));
            }
            lines.push(Line::default());
            lines.extend(text(&l.text.replace('\t', "    ")));
            (fit(&format!("{}{person} → {}", l.from, l.to), width), lines, *scroll)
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
