//! When automations run: at times, or when something happens in a project. Times are those of this computer, also where its clock
//! changes in spring and autumn.

use super::talk::{Mode, Options};
use jiff::civil::Time;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _, ZonedDateTime};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// More often than this, one run would hardly be over before the next.
pub const LEAST_MINUTES: u32 = 5;
pub const WEEK: u8 = 0b111_1111;
pub const WORKDAYS: u8 = 0b001_1111;
pub const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
/// So many runs are remembered.
const RUNS: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum When {
    /// A bit for each day, from Monday on.
    At {
        hour: i8,
        minute: i8,
        days: u8,
    },
    Every {
        minutes: u32,
    },
    Once {
        at: i64,
    },
    /// The branch of the project has others than before.
    Commits,
    /// Somebody assigned an issue of the project to the person, which only those can do who may write there.
    Assigned,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ran {
    pub at: i64,
    pub talk: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Automation {
    pub id: String,
    pub name: String,
    pub on: bool,
    pub folder: PathBuf,
    pub text: String,
    /// As `providers` writes it, or nothing for the agent that the project uses.
    #[serde(default)]
    pub login: Option<String>,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub worktree: bool,
    /// On a laptop, it waits until that is plugged in.
    #[serde(default)]
    pub plugged: bool,
    pub when: When,
    /// Since when it counts: it was made, changed or turned on, or ran last.
    pub since: i64,
    /// What there was already of whatever it waits for.
    #[serde(default)]
    pub seen: Option<Vec<String>>,
    #[serde(default)]
    pub runs: Vec<Ran>,
}

fn zoned(ms: i64, tz: &TimeZone) -> Option<ZonedDateTime> {
    Some(Timestamp::from_millisecond(ms).ok()?.to_zoned_datetime(tz.clone()))
}

impl When {
    /// The next time after this one, for those that go by time.
    pub fn next(&self, after: i64, tz: &TimeZone) -> Option<i64> {
        match self {
            When::Every { minutes } => Some(after + i64::from((*minutes).max(LEAST_MINUTES)) * 60_000),
            When::Once { at } => (*at > after).then_some(*at),
            When::At { hour, minute, days } => {
                let (time, from) = (Time::new(*hour, *minute, 0, 0).ok()?, zoned(after, tz)?.date());
                (0..9).find_map(|n| {
                    let day = from.checked_add(n.days()).ok()?;
                    let there = days & 1 << day.weekday().to_monday_zero_offset() != 0;
                    // A time that the clock leaves out in spring is an hour later then.
                    let at = day.to_datetime(time).to_zoned_datetime(tz.clone()).ok()?.timestamp().as_millisecond();
                    (there && at > after).then_some(at)
                })
            }
            When::Commits | When::Assigned => None,
        }
    }

    pub fn words(&self, tz: &TimeZone) -> String {
        match self {
            When::At { hour, minute, days } => {
                let all = DAYS.iter().enumerate().filter(|(n, _)| days & 1 << n != 0).map(|(_, day)| *day);
                let days = match *days & WEEK {
                    WEEK => "Every day".into(),
                    WORKDAYS => "On workdays".into(),
                    _ => all.collect::<Vec<_>>().join(", "),
                };
                format!("{days} at {hour:02}:{minute:02}")
            }
            When::Every { minutes } => match minutes {
                60 => "Every hour".into(),
                m if m % 60 == 0 => format!("Every {} hours", m / 60),
                m => format!("Every {m} minutes"),
            },
            When::Once { at } => format!("Once, {}", day_words(*at, crate::wire::now(), tz).to_lowercase()),
            When::Commits => "When there are new commits".into(),
            When::Assigned => "When an issue is assigned to you".into(),
        }
    }
}

/// Today at 09:00, or Mon 4 Jan at 09:00.
pub fn day_words(at: i64, now: i64, tz: &TimeZone) -> String {
    let (Some(at), Some(now)) = (zoned(at, tz), zoned(now, tz)) else { return String::new() };
    let day = match now.date().until(at.date()).map(|span| span.get_days()) {
        Ok(0) => "Today".into(),
        Ok(1) => "Tomorrow".into(),
        Ok(-1) => "Yesterday".into(),
        _ => at.strftime("%a %-d %b").to_string(),
    };
    format!("{day} at {}", at.strftime("%H:%M"))
}

/// 9:30 as its parts.
pub fn time_in(text: &str) -> Option<(i8, i8)> {
    let (hour, minute) = text.trim().split_once([':', '.'])?;
    let (hour, minute) = (hour.parse().ok()?, minute.parse().ok().filter(|_| minute.len() == 2)?);
    ((0..24).contains(&hour) && (0..60).contains(&minute)).then_some((hour, minute))
}

/// `2027-01-04 09:30` here, in milliseconds.
pub fn moment_in(text: &str, tz: &TimeZone) -> Option<i64> {
    let (day, time) = text.trim().split_once(' ')?;
    let (hour, minute) = time_in(time)?;
    let day: jiff::civil::Date = day.parse().ok()?;
    Some(day.to_datetime(Time::new(hour, minute, 0, 0).ok()?).to_zoned_datetime(tz.clone()).ok()?.timestamp().as_millisecond())
}

pub fn moment_words(at: i64, tz: &TimeZone) -> String {
    zoned(at, tz).map(|at| at.strftime("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

impl Automation {
    pub fn next(&self, tz: &TimeZone) -> Option<i64> {
        self.when.next(self.since, tz).filter(|_| self.on)
    }

    /// Whether its time has come. What was missed while nobody was there is one run, however often that was.
    pub fn is_due(&self, now: i64, tz: &TimeZone) -> bool {
        self.next(tz).is_some_and(|at| at <= now)
    }

    pub fn begun(&mut self, now: i64, talk: &str) {
        self.since = now;
        self.runs.insert(0, Ran { at: now, talk: talk.into() });
        self.runs.truncate(RUNS);
        if matches!(self.when, When::Once { .. }) {
            self.on = false;
        }
    }

    /// What is new among what there is now. The first look only learns what there was before.
    pub fn news(&mut self, now: Vec<String>) -> Vec<String> {
        let new = match &self.seen {
            Some(seen) => now.iter().filter(|one| !seen.contains(one)).cloned().collect(),
            None => Vec::new(),
        };
        self.seen = Some(now);
        new
    }

    /// Nobody looks at it while it runs, so it is never without any limit.
    pub fn mode(&self, modes: &[Mode]) -> Mode {
        let mode = if self.options.mode == Mode::Full { Mode::Auto } else { self.options.mode };
        if modes.contains(&mode) { mode } else { modes.first().copied().unwrap_or_default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn at(text: &str) -> i64 {
        moment_in(text, &berlin()).unwrap()
    }

    fn automation(when: When, since: &str) -> Automation {
        Automation {
            id: "a".into(),
            name: "Look".into(),
            on: true,
            folder: "/work".into(),
            text: "Look".into(),
            login: None,
            options: Options::default(),
            worktree: false,
            plugged: false,
            when,
            since: at(since),
            seen: None,
            runs: Vec::new(),
        }
    }

    #[test]
    fn times_come_on_their_days() {
        // 2027-01-01 is a Friday.
        let next = |days, after: &str| When::At { hour: 9, minute: 30, days }.next(at(after), &berlin());
        assert_eq!(next(WEEK, "2027-01-01 08:00"), Some(at("2027-01-01 09:30")));
        assert_eq!(next(WEEK, "2027-01-01 09:30"), Some(at("2027-01-02 09:30")));
        assert_eq!(next(WORKDAYS, "2027-01-01 10:00"), Some(at("2027-01-04 09:30")));
        assert_eq!(next(1 << 4, "2027-01-01 10:00"), Some(at("2027-01-08 09:30")));
        assert_eq!(next(0, "2027-01-01 10:00"), None);
    }

    #[test]
    fn a_day_with_another_length_keeps_the_time_of_the_clock() {
        let daily = When::At { hour: 9, minute: 0, days: WEEK };
        // The clock goes forward in the night to 2027-03-28, and that day has 23 hours.
        let (before, after) = (at("2027-03-27 09:00"), at("2027-03-28 09:00"));
        assert_eq!((daily.next(before, &berlin()), after - before), (Some(after), 23 * 3_600_000));
        // Half past two is left out that night.
        let night = When::At { hour: 2, minute: 30, days: WEEK };
        let there = night.next(at("2027-03-27 12:00"), &berlin()).unwrap();
        assert_eq!(moment_words(there, &berlin()), "2027-03-28 03:30");
    }

    #[test]
    fn what_was_missed_runs_once() {
        let mut daily = automation(When::At { hour: 9, minute: 0, days: WEEK }, "2027-01-01 08:00");
        assert!(!daily.is_due(at("2027-01-01 08:59"), &berlin()));
        // Kinwire was closed for three days.
        let now = at("2027-01-04 12:00");
        assert!(daily.is_due(now, &berlin()));
        daily.begun(now, "t-1");
        assert!(!daily.is_due(now, &berlin()));
        assert_eq!(daily.next(&berlin()), Some(at("2027-01-05 09:00")));

        let mut once = automation(When::Once { at: at("2027-01-02 09:00") }, "2027-01-01 08:00");
        assert!(once.is_due(now, &berlin()));
        once.begun(now, "t-2");
        assert!(!once.on && once.next(&berlin()).is_none());
        let off = Automation { on: false, ..automation(When::Every { minutes: 30 }, "2027-01-01 08:00") };
        assert!(!off.is_due(now, &berlin()));
        // However short it was written down, it is never without a pause.
        assert_eq!(When::Every { minutes: 0 }.next(0, &berlin()), Some(5 * 60_000));
    }

    #[test]
    fn only_what_is_new_counts() {
        let mut issues = automation(When::Assigned, "2027-01-01 08:00");
        let list = |all: &[&str]| all.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(issues.news(list(&["1", "2"])).is_empty(), "those were there before");
        assert_eq!(issues.news(list(&["2", "3"])), ["3"]);
        assert!(issues.news(list(&["2", "3"])).is_empty());
    }

    #[test]
    fn it_never_runs_without_any_limit() {
        let mut all = automation(When::Commits, "2027-01-01 08:00");
        all.options.mode = Mode::Full;
        assert_eq!(all.mode(&Mode::ALL), Mode::Auto);
        all.options.mode = Mode::Plan;
        assert_eq!(all.mode(&[Mode::Auto, Mode::Full]), Mode::Auto);
    }

    #[test]
    fn times_are_read_and_said() {
        assert_eq!((time_in("9:05"), time_in("23.59"), time_in(" 09:30 ")), (Some((9, 5)), Some((23, 59)), Some((9, 30))));
        assert!(["", "9", "24:00", "9:5", "9:60", "x:10", "-1:00"].iter().all(|t| time_in(t).is_none()));
        assert!(moment_in("2027-02-30 09:00", &berlin()).is_none());
        let now = at("2027-01-01 12:00");
        let words = |text: &str| day_words(at(text), now, &berlin());
        assert_eq!(words("2027-01-01 18:00"), "Today at 18:00");
        assert_eq!(
            (words("2027-01-02 09:00"), words("2027-01-04 09:00")),
            ("Tomorrow at 09:00".into(), "Mon 4 Jan at 09:00".into())
        );
        let say = |when: When| when.words(&berlin());
        assert_eq!(say(When::At { hour: 9, minute: 0, days: WORKDAYS }), "On workdays at 09:00");
        assert_eq!(say(When::At { hour: 9, minute: 0, days: 0b101 }), "Mon, Wed at 09:00");
        assert_eq!(
            (say(When::Every { minutes: 120 }), say(When::Every { minutes: 30 })),
            ("Every 2 hours".into(), "Every 30 minutes".into())
        );
    }
}
