//! Everything that was used and done on this computer, on a card of the overview: tokens, what they would cost, time, the model that
//! did most of it, lines, commits and pull requests, with a calendar of the last year.

use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::overview::{card, head};
use super::parts::{self, Tipped as _};
use super::talk::{git::git, hub};
use super::tally::{Date, Day, Tally, Tokens, is_priced};
use super::theme::{self, Money, Tone};
use super::{Shell, reach};
use crate::providers;
use crate::tui::view::short;
use anyhow::{Context as _, Result};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, assets::IconName, div,
    prelude::FluentBuilder as _, px,
};
use jiff::{Timestamp, ToSpan as _, civil, tz::TimeZone};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WEEKS: i32 = 53;
/// The least width of a day, which is a little more where there is room for it.
const CELL: f32 = 12.0;
/// Where the words of a card begin, below its name and not below its icon.
const IN: f32 = 24.0;
/// The least width of a figure.
const FIGURE: f32 = 104.0;
const GAP: f32 = 3.0;
/// How high the names of the months are.
const NAMES: f32 = 15.0;
/// Between two looks at what is new, while somebody has the card in front of them.
const OFTEN: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Span {
    Today,
    Week,
    #[default]
    Month,
    Year,
    All,
}

impl Span {
    const ALL: [Span; 5] = [Span::Today, Span::Week, Span::Month, Span::Year, Span::All];

    fn name(self) -> &'static str {
        match self {
            Span::Today => "Today",
            Span::Week => "Last 7 days",
            Span::Month => "Last 30 days",
            Span::Year => "Last 12 months",
            Span::All => "All time",
        }
    }

    fn first(self, today: Date) -> Date {
        match self {
            Span::Today => today,
            Span::Week => today - 6,
            Span::Month => today - 29,
            Span::Year => today - 364,
            Span::All => Date::MIN,
        }
    }
}

type ByDay = BTreeMap<Date, u32>;

/// How many dollars one euro is, and since which day.
type Rate = (f64, String);

#[derive(Default)]
struct Known {
    days: BTreeMap<Date, Day>,
    commits: ByDay,
    /// Those the person opened on GitHub, or why that is not known.
    pulls: Option<Result<ByDay, String>>,
}

#[derive(Default)]
pub struct Total {
    known: Option<Arc<Known>>,
    counts: bool,
    looked: Option<Instant>,
    span: Span,
    /// One day of the calendar instead of that.
    day: Option<Date>,
    rate: Option<Result<Rate, String>>,
}

/// Everything in some days together.
#[derive(Default)]
struct Sum {
    models: BTreeMap<String, Tokens>,
    added: u64,
    removed: u64,
    minutes: u64,
    commits: u64,
    pulls: u64,
}

impl Sum {
    fn of(known: &Known, others: &BTreeMap<Date, Vec<(String, Tokens)>>, from: Date, to: Date) -> Self {
        let mut sum = Self::default();
        for day in known.days.range(from..=to).map(|(_, day)| day) {
            day.models.iter().for_each(|(model, tokens)| sum.models.entry(model.clone()).or_default().add(tokens));
            (sum.added, sum.removed, sum.minutes) =
                (sum.added + day.added, sum.removed + day.removed, sum.minutes + day.minutes());
        }
        for (name, tokens) in others.range(from..=to).flat_map(|(_, all)| all) {
            sum.models.entry(name.clone()).or_default().add(tokens);
        }
        sum.commits = Self::count(&known.commits, from, to);
        sum.pulls = known.pulls.iter().flatten().map(|all| Self::count(all, from, to)).sum();
        sum
    }

    fn count(all: &ByDay, from: Date, to: Date) -> u64 {
        all.range(from..=to).map(|(_, n)| u64::from(*n)).sum()
    }

    fn tokens(&self) -> Tokens {
        self.models.values().fold(Tokens::default(), |mut all, one| {
            all.add(one);
            all
        })
    }

    /// The model with the most tokens, and its part of all in percent.
    fn top(&self) -> Option<(&str, u64)> {
        let (name, tokens) = self.models.iter().max_by_key(|(_, t)| t.all()).filter(|(_, t)| t.all() > 0)?;
        Some((name, (tokens.all() * 100).div_ceil(self.tokens().all().max(1)).min(100)))
    }
}

fn zone() -> TimeZone {
    TimeZone::system()
}

fn epoch() -> civil::Date {
    civil::date(1970, 1, 1)
}

fn date_of(second: i64, zone: &TimeZone) -> Option<Date> {
    let day = Timestamp::from_second(second).ok()?.to_zoned_datetime(zone.clone()).date();
    Some((day - epoch()).get_days())
}

fn today() -> Date {
    date_of(crate::wire::now() / 1000, &zone()).unwrap_or_default()
}

fn civil_of(date: Date) -> civil::Date {
    epoch().checked_add(date.days()).unwrap_or(epoch())
}

/// 2 May 2026.
fn named(date: Date) -> String {
    let day = civil_of(date);
    format!("{} {} {}", day.day(), month(day.month()), day.year())
}

fn month(number: i8) -> &'static str {
    const ALL: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    ALL.get(usize::try_from(number - 1).unwrap_or_default()).copied().unwrap_or_default()
}

/// `claude-opus-5-6` as Opus 5.6, and any other one as it is called.
fn model_name(id: &str) -> String {
    let Some(rest) = id.strip_prefix("claude-") else { return id.to_string() };
    let parts: Vec<&str> = rest.split('[').next().unwrap_or(rest).split('-').filter(|p| p.len() < 8).collect();
    let (words, numbers): (Vec<&str>, Vec<&str>) = parts.iter().partition(|p| !p.bytes().all(|b| b.is_ascii_digit()));
    super::pages::sentence(format!("{} {}", words.join(" "), numbers.join(".")).trim())
}

fn large(count: u64) -> String {
    match count {
        0..1_000_000_000 => short(count),
        _ => format!("{:.1}B", count as f64 / 1e9),
    }
}

fn lasted(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h @ 1..10, m) => format!("{h} h {m} min"),
        (h, _) => format!("{} h", grouped(h)),
    }
}

fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let parts: Vec<&str> = digits.as_bytes().rchunks(3).rev().map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
    parts.join(",")
}

fn money(dollars: f64, rate: Option<&Rate>) -> String {
    let (sign, amount) = rate.map_or(("$", dollars), |(rate, _)| ("€", dollars / rate));
    match amount {
        a if a <= 0.0 => format!("{sign}0"),
        a if a < 0.01 => format!("under {sign}0.01"),
        a if a < 100.0 => format!("{sign}{a:.2}"),
        a => format!("{sign}{}", grouped(a.round() as u64)),
    }
}

/// How much was used on a day, from 0 for nothing to 4, measured by the other days. A single day with very much does not make all
/// others look empty like that.
fn strength(amount: u64, steps: &[u64; 3]) -> usize {
    if amount == 0 { 0 } else { 1 + steps.iter().filter(|step| amount > **step).count() }
}

fn steps(mut amounts: Vec<u64>) -> [u64; 3] {
    amounts.retain(|a| *a > 0);
    amounts.sort_unstable();
    [1, 2, 3].map(|n| amounts.get((amounts.len() * n / 4).min(amounts.len().saturating_sub(1))).copied().unwrap_or_default())
}

/// The commits of the person in the projects where sessions worked, each once.
fn commits(folders: impl Iterator<Item = PathBuf>, zone: &TimeZone) -> ByDay {
    let (mut places, mut seen, mut days) = (HashSet::new(), HashSet::new(), ByDay::new());
    for folder in folders.filter(|f| f.is_dir()) {
        // Worktrees share their history.
        let Ok(place) = git(&folder, &["rev-parse", "--path-format=absolute", "--git-common-dir"]) else { continue };
        if !places.insert(place) {
            continue;
        }
        let Ok(email) = git(&folder, &["config", "user.email"]) else { continue };
        let author = format!("--author=<{email}>");
        let args =
            ["-c", "log.showSignature=false", "log", "--all", "--no-merges", "--fixed-strings", &author, "--format=%H %at"];
        let Ok(all) = git(&folder, &args) else { continue };
        for (id, at) in all.lines().filter_map(|l| l.split_once(' ')) {
            if let Some(date) = at.parse().ok().and_then(|at| date_of(at, zone)).filter(|_| seen.insert(id.to_string())) {
                *days.entry(date).or_default() += 1;
            }
        }
    }
    days
}

/// What the central bank says of today. Nothing about the person or their use is sent for it.
fn rate() -> Result<Rate> {
    let address = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";
    let out = Command::new("curl")
        .args(["--silent", "--fail", "--proto", "=https", "--max-filesize", "1000000", "--max-time", "15", address])
        .stdin(Stdio::null())
        .output()?;
    anyhow::ensure!(out.status.success(), "the European Central Bank does not answer");
    rate_in(&String::from_utf8_lossy(&out.stdout)).context("the European Central Bank gave an answer that makes no sense")
}

fn rate_in(text: &str) -> Option<Rate> {
    let after = |mark: &str| text.split_once(mark).map(|(_, rest)| rest);
    let quoted = |rest: &str| rest.split(['\'', '"']).next().map(String::from);
    let day = after("time='").or_else(|| after("time=\"")).and_then(quoted).filter(|d| d.parse::<civil::Date>().is_ok())?;
    let (_, rest) = after("'USD'").or_else(|| after("\"USD\""))?.split_once("rate=")?;
    let rate = quoted(rest.get(1..)?)?.parse().ok().filter(|r| (0.2..5.0).contains(r))?;
    Some((rate, day))
}

fn said(error: &anyhow::Error) -> String {
    super::pages::sentence(&format!("{error:#}"))
}

#[cfg(feature = "gui-preview")]
impl Total {
    /// A year of somebody who takes weekends off, mostly.
    pub fn sample() -> Self {
        let (today, mut known) = (today(), Known::default());
        for (n, date) in (today - 300..=today).enumerate() {
            let wave = (n as f64 * 0.7).sin() * 0.5 + (n as f64 * 0.13).sin() * 0.4 + 1.0;
            let free = civil_of(date).weekday().to_monday_zero_offset() > 4 && n % 3 > 0 || n % 11 == 4;
            if free && date != today {
                continue;
            }
            let mut day = Day::default();
            (day.added, day.removed) = ((wave * 420.0) as u64, (wave * 130.0) as u64);
            (540..540 + (wave * 200.0) as usize).for_each(|minute| day.mark(minute));
            for (model, part) in [("claude-opus-5-6", 0.7), ("claude-sonnet-5-6", 0.2), ("claude-haiku-5-5", 0.1)] {
                let tokens = (wave * part * 9e6) as u64;
                let dollars = wave * part * 7.5;
                day.models.insert(
                    model.into(),
                    Tokens { input: 900, cached: tokens, written: tokens / 20, output: tokens / 90, dollars },
                );
            }
            known.days.insert(date, day);
            known.commits.insert(date, (wave * 4.0) as u32);
        }
        known.pulls = Some(Ok((0..40).map(|n| (today - n * 7, 1)).collect()));
        Self { known: Some(Arc::new(known)), rate: Some(Ok((1.06, "2026-12-31".into()))), ..Self::default() }
    }
}

impl Shell {
    /// Counts what is new, beside everything else. Only while somebody looks at it.
    pub(super) fn count_total(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(link) = self.link.as_ref().filter(|_| self.look.total) else { return };
        if self.look.money == Money::Euros && self.total.rate.is_none() {
            self.total.rate = Some(Err("Asking for the rate…".into()));
            let found = cx.background_spawn(async { rate() });
            cx.spawn_in(window, async move |this, cx| {
                let found = found.await;
                reach(&this, cx, |this, _, cx| {
                    this.total.rate = Some(found.map_err(|e| said(&e)));
                    cx.notify();
                })
                .await;
            })
            .detach();
        }
        if self.total.counts || self.total.looked.is_some_and(|at| at.elapsed() < OFTEN) {
            return;
        }
        (self.total.counts, self.total.looked) = (true, Some(Instant::now()));
        let (kept, path) = (link.home.path().join("usage.json"), self.path.clone());
        let rooms: Vec<PathBuf> = self.rooms().into_iter().map(|(_, folder)| folder).collect();
        let found = cx.background_spawn(async move {
            let (zone, mut tally) = (zone(), Tally::load(&kept));
            let logins = crate::claude::logins();
            let folders: Vec<PathBuf> =
                logins.iter().filter_map(|l| crate::claude::login_folder(l).ok()).map(|f| f.join("projects")).collect();
            if tally.read(&folders, &zone)
                && let Err(error) = tally.save(&kept)
            {
                tracing::warn!("what was used is counted again the next time: {error:#}");
            }
            let commits = commits(rooms.into_iter().chain(tally.folders.iter().cloned()), &zone);
            let pulls = hub::opened(Path::new("/"), path.as_deref()).map(|all| {
                let days = all.into_iter().filter_map(|at| date_of(at.parse::<Timestamp>().ok()?.as_second(), &zone));
                days.fold(ByDay::new(), |mut all, day| {
                    *all.entry(day).or_default() += 1;
                    all
                })
            });
            Known { days: tally.days, commits, pulls: Some(pulls.map_err(|e| said(&e))) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            reach(&this, cx, |this, _, cx| {
                (this.total.known, this.total.counts) = (Some(Arc::new(found)), false);
                cx.notify();
            })
            .await;
        })
        .detach();
        cx.notify();
    }

    /// What other agents used in this window. They tell only how much it was in all, so it counts for the day of the last message.
    fn used_by_others(&self) -> BTreeMap<Date, Vec<(String, Tokens)>> {
        let (zone, mut days) = (zone(), BTreeMap::<Date, Vec<_>>::new());
        for talk in &self.chats.talks {
            let Ok(login) = providers::parse(&talk.thread.login) else { continue };
            // Claude Code writes down its own, also with a model on this computer.
            if !matches!(login.provider.kind, providers::Kind::Folder { .. }) {
                continue;
            }
            let all = talk.thread.used_up();
            if let Some(date) = date_of(talk.thread.used / 1000, &zone).filter(|_| all.tokens() > 0) {
                let tokens =
                    Tokens { input: all.input, cached: all.cached, written: 0, output: all.output, dollars: all.dollars };
                days.entry(date).or_default().push((login.provider.name.to_string(), tokens));
            }
        }
        days
    }

    pub(super) fn total_card(&self, cx: &mut Context<Self>) -> Div {
        let total = &self.total;
        let (this, now) = (cx.weak_entity(), total.span);
        let label = total.day.map_or_else(|| now.name().to_string(), named);
        let span = parts::text_button("total-span", label).dropdown_caret(true).dropdown_menu(move |menu, _, _| {
            Span::ALL.into_iter().fold(menu, |menu, span| {
                let this = this.clone();
                menu.item(PopupMenuItem::new(span.name()).checked(span == now).on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        (this.total.span, this.total.day) = (span, None);
                        cx.notify();
                    });
                }))
            })
        });
        let other = if self.look.money == Money::Euros { Money::Dollars } else { Money::Euros };
        let coin = parts::text_button("total-money", self.look.money.sign()).tooltip(match other {
            Money::Euros => "Show euros",
            Money::Dollars => "Show dollars",
        });
        let coin = coin.on_click(cx.listener(move |this, _, window, cx| {
            this.set_look(theme::Look { money: other, ..this.look }, cx);
            this.count_total(window, cx);
        }));
        let counts = total.counts.then(|| parts::state(parts::Mark::Works, "Counting…").text_size(theme::letters(12.0)));
        let top = head(
            IconName::ChartColumn,
            "Total usage",
            div().children(counts.filter(|_| total.known.is_some())),
            vec![coin.into_any_element(), span.into_any_element()],
        );
        let Some(known) = total.known.clone() else {
            let words = "Counting what your sessions used. With a long history this takes a moment the first time.";
            return card().child(top).child(parts::state(parts::Mark::Works, words).py_2());
        };
        let (today, others) = (today(), self.used_by_others());
        let (from, to) = total.day.map_or((now.first(today), today), |day| (day, day));
        let sum = Sum::of(&known, &others, from, to);
        card().child(top).child(self.total_figures(&known, &sum)).child(self.calendar(&known, &others, today, cx))
    }

    fn total_figures(&self, known: &Known, sum: &Sum) -> Div {
        // All are as wide as each other, also where they need more than one line.
        let place = || div().flex().flex_col().flex_grow(1.0).flex_basis(theme::letters(FIGURE)).min_w_0().overflow_hidden();
        let tile = |id: &'static str, label: &'static str, value: AnyElement, about: String| {
            let label = parts::muted(label).text_size(theme::letters(12.0));
            let value = parts::figures(div().text_size(theme::letters(18.0)).line_height(theme::letters(26.0)).child(value));
            let tile = place().id(id).pt_3().child(label).child(value);
            tile.tipped(about).test_support().into_any_element()
        };
        let words = |text: String| div().child(text).into_any_element();
        let tokens = sum.tokens();
        let parts_of = [
            (tokens.input, "read"),
            (tokens.cached, "read again from what was kept"),
            (tokens.written, "kept for that"),
            (tokens.output, "written"),
        ];
        let parts_of =
            parts_of.iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{} {what}", large(*n))).collect::<Vec<_>>();

        let euros = self.look.money == Money::Euros;
        let rate = self.total.rate.as_ref().filter(|_| euros);
        let mut cost = vec![
            "An estimate with the prices of the API from 1 January 2027. A plan covers this, so it is not what you paid."
                .to_string(),
        ];
        let unknown: Vec<String> = sum
            .models
            .iter()
            .filter(|(m, t)| !is_priced(m) && t.dollars == 0.0 && t.all() > 0)
            .map(|(m, _)| model_name(m))
            .collect();
        cost.extend(
            (!unknown.is_empty())
                .then(|| format!("Without {}, whose price is not known or that runs on your computer.", unknown.join(", "))),
        );
        cost.extend(rate.map(|rate| match rate {
            Ok((rate, day)) => format!("One euro is ${rate:.4}, as the European Central Bank said on {day}."),
            Err(why) => format!("In dollars, as the rate is not known. {why}"),
        }));
        let amount = money(tokens.dollars, rate.and_then(|r| r.as_ref().ok()));

        let (top, share) = sum
            .top()
            .map_or(("Nothing yet".into(), String::new()), |(m, part)| (model_name(m), format!("{part}% of all tokens")));
        let mut each: Vec<(&String, &Tokens)> = sum.models.iter().collect();
        each.sort_by_key(|(_, t)| std::cmp::Reverse(t.all()));
        let each = each.iter().take(8).map(|(m, t)| format!("{}: {}", model_name(m), large(t.all())));
        let models = std::iter::once(share).chain(each).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");

        let lines = div()
            .flex()
            .gap(px(6.0))
            .whitespace_nowrap()
            .child(div().text_color(theme::sign(Tone::Good)).child(format!("+{}", large(sum.added))))
            .child(div().text_color(theme::sign(Tone::Bad)).child(format!("−{}", large(sum.removed))));
        let (pulls, why) = match &known.pulls {
            Some(Ok(_)) => (grouped(sum.pulls), "Those you opened on GitHub".to_string()),
            Some(Err(why)) => ("–".into(), why.clone()),
            None => ("–".into(), "Not asked yet".into()),
        };
        let all = [
            tile("total-tokens", "Tokens", words(large(tokens.all())), parts_of.join("\n")),
            tile("total-cost", "API cost", words(amount), cost.join("\n")),
            tile(
                "total-time",
                "Time spent",
                words(lasted(sum.minutes)),
                "How long at least one session was at work. Those beside each other count once".into(),
            ),
            tile("total-model", "Top model", words(top), models),
            tile(
                "total-lines",
                "Lines",
                lines.into_any_element(),
                format!(
                    "{} added and {} removed by edits of Claude Code. What a command changed is not in it",
                    grouped(sum.added),
                    grouped(sum.removed)
                ),
            ),
            tile("total-commits", "Commits", words(grouped(sum.commits)), "Yours, in the projects where sessions worked".into()),
            tile("total-pulls", "Pull requests", words(pulls), why),
        ];
        // What is left of the last line is filled with nothing, so that its figures stand below the others.
        let rest = (1..all.len()).map(|_| place().h_0());
        div().flex().flex_wrap().gap_x_3().pl(px(IN)).children(all).children(rest)
    }

    /// A year of days, each darker or brighter by what was used on it. One that is pressed is shown by itself.
    fn calendar(
        &self,
        known: &Known,
        others: &BTreeMap<Date, Vec<(String, Tokens)>>,
        today: Date,
        cx: &mut Context<Self>,
    ) -> Div {
        let weekday = i32::from(civil_of(today).weekday().to_monday_zero_offset());
        let first = today - weekday - (WEEKS - 1) * 7;
        let amount = |date: Date| {
            let own = known.days.get(&date).map_or(0, |d| d.tokens().all());
            own + others.get(&date).into_iter().flatten().map(|(_, t)| t.all()).sum::<u64>()
        };
        let amounts: Vec<u64> = (first..=today).map(amount).collect();
        let steps = steps(amounts.clone());
        let fill = |step: usize| match step {
            0 => theme::line().opacity(0.5),
            step => theme::sign(Tone::Good).opacity([0.3, 0.52, 0.76, 1.0][step.min(4) - 1]),
        };
        let cell = || div().flex_none().w_full().h(px(CELL)).rounded(px(3.0));
        let rate = self.total.rate.as_ref().filter(|_| self.look.money == Money::Euros).and_then(|r| r.as_ref().ok());
        let weeks = (0..WEEKS).rev().map(|week| {
            let monday = first + week * 7;
            // The name of a month stands above the week that it begins in.
            let begins = (monday..monday + 7).map(civil_of).find(|d| d.day() == 1);
            let above =
                div().relative().flex_none().h(px(NAMES)).w_full().children(begins.filter(|_| week < WEEKS - 1).map(|day| {
                    parts::muted(month(day.month()))
                        .absolute()
                        .left_0()
                        .top_0()
                        .text_size(px(10.0))
                        .line_height(px(12.0))
                        .whitespace_nowrap()
                }));
            let days = (monday..monday + 7).map(|date| {
                if date > today {
                    return cell().into_any_element();
                }
                let used = amounts[(date - first) as usize];
                let about = || {
                    let sum = Sum::of(known, others, date, date);
                    let commits = if sum.commits == 1 { "1 commit".into() } else { format!("{} commits", sum.commits) };
                    let lines = format!("+{} −{} lines, {commits}", large(sum.added), large(sum.removed));
                    let cost = money(sum.tokens().dollars, rate);
                    format!("{}\n{} tokens, {cost}, {}\n{lines}", named(date), large(used), lasted(sum.minutes))
                };
                let about = if used == 0 { format!("{}\nNothing", named(date)) } else { about() };
                let on = self.total.day == Some(date);
                cell()
                    .id(SharedString::from(format!("day-{}", today - date)))
                    .bg(fill(strength(used, &steps)))
                    .when(on, |cell| cell.border_1().border_color(theme::text()))
                    .hover(|cell| cell.opacity(0.75))
                    .cursor_pointer()
                    .tipped(about)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.total.day = (this.total.day != Some(date)).then_some(date);
                        cx.notify();
                    }))
                    .test_support()
                    .into_any_element()
            });
            let week = div().flex().flex_col().flex_grow(1.0).flex_shrink_0().flex_basis(px(CELL));
            week.gap(px(GAP)).child(above).children(days)
        });
        let small = |words: &'static str| parts::muted(words).text_size(theme::letters(11.0));
        let scale = (0..5).map(|step| cell().w(px(CELL)).bg(fill(step)));
        let legend = div().flex().items_center().justify_end().gap(px(GAP)).pt_2();
        let legend = legend.child(small("Less").pr_1()).children(scale).child(small("More").pl_1());
        // From the newest to the oldest. Where it is narrow, the oldest go to a line of their own, which is not shown, so that the
        // others fill the whole width.
        let weeks = div().flex().flex_row_reverse().flex_wrap().gap_x(px(GAP)).children(weeks);
        let weeks = weeks.h(px(NAMES + 7.0 * (CELL + GAP))).overflow_hidden();
        div().flex().flex_col().pt_5().pl(px(IN)).child(weeks).child(legend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_are_said_shortly() {
        let names =
            ["claude-opus-5-6", "claude-haiku-4-5-20251001", "claude-fable-5", "claude-opus-5-5[1m]", "qwen3:8b"].map(model_name);
        assert_eq!(names, ["Opus 5.6", "Haiku 4.5", "Fable 5", "Opus 5.5", "qwen3:8b"]);
        assert_eq!([950, 84_200, 1_500_000, 27_520_000_000].map(large), ["950", "84k", "1.5M", "27.5B"]);
        assert_eq!([5, 187, 16_270, 90_000].map(lasted), ["5 min", "3 h 7 min", "271 h", "1,500 h"]);
        let rate = (1.0585, "2026-12-31".to_string());
        assert_eq!(money(13_466.05, None), "$13,466");
        assert_eq!(
            (money(10.585, Some(&rate)), money(0.001, None), money(0.0, None)),
            ("€10.00".into(), "under $0.01".into(), "$0".into())
        );
    }

    #[test]
    fn the_rate_is_read_and_nothing_strange_is_taken_for_one() {
        let text = "<Cube time='2026-12-31'><Cube currency='USD' rate='1.0585'/><Cube currency='JPY' rate='160.1'/></Cube>";
        assert_eq!(rate_in(text), Some((1.0585, "2026-12-31".into())));
        for bad in ["", "<html>", "<Cube time='2026-12-31'>", &text.replace("1.0585", "0"), &text.replace("2026-12-31", "soon")] {
            assert_eq!(rate_in(bad), None, "{bad}");
        }
    }

    #[test]
    fn days_are_told_apart_by_how_much_they_had() {
        let steps = steps(vec![0, 1, 2, 3, 4, 5, 6, 7, 1000]);
        assert_eq!([0, 1, 4, 6, 1000].map(|a| strength(a, &steps)), [0, 1, 2, 3, 4]);
        assert_eq!(strength(5, &super::steps(vec![5])), 1);
        assert_eq!(super::steps(Vec::new()), [0; 3]);
    }

    #[test]
    fn spans_end_today_and_dates_have_names() {
        let day = date_of("2027-01-01T12:00:00Z".parse::<Timestamp>().unwrap().as_second(), &TimeZone::UTC).unwrap();
        assert_eq!((named(day), named(day - 1)), ("1 Jan 2027".into(), "31 Dec 2026".into()));
        assert_eq!(Span::ALL.map(|s| (day - s.first(day).max(day - 1000)) + 1), [1, 7, 30, 365, 1001]);
    }

    #[test]
    fn a_sum_has_everything_of_its_days() {
        let mut known = Known::default();
        for (date, output) in [(1, 10), (2, 20), (3, 40)] {
            let models = [("a".to_string(), Tokens { output, ..Tokens::default() })].into();
            let mut day = Day::default();
            (day.models, day.added) = (models, output);
            known.days.insert(date, day);
            known.commits.insert(date, 1);
        }
        let others = [(2, vec![("Codex".to_string(), Tokens { output: 100, ..Tokens::default() })])].into();
        let sum = Sum::of(&known, &others, 1, 2);
        assert_eq!((sum.tokens().all(), sum.added, sum.commits), (130, 30, 2));
        assert_eq!(sum.top(), Some(("Codex", 77)));
        assert!(Sum::of(&known, &others, 9, 9).top().is_none());
    }
}
