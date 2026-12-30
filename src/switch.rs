//! Opening another account when a plan limit is reached. Off until the person turns it on.

use crate::claude;
use crate::providers;
use crate::wire::{Plan, Window, now};
use anyhow::{Result, anyhow, bail, ensure};
use std::collections::HashMap;

/// Near a limit means this much of a window is used.
pub const NEAR: f64 = 90.0;

/// When to leave the preferred account. `None` is off.
pub fn threshold(value: &str) -> Result<Option<f64>> {
    match value {
        "" | "off" => Ok(None),
        "hit" => Ok(Some(100.0)),
        "near" => Ok(Some(NEAR)),
        other => {
            let amount: u8 =
                other.parse().map_err(|_| anyhow!("account-switch can be off, hit, near, or a number from 1 to 100"))?;
            ensure!((1..=100).contains(&amount), "account-switch can be off, hit, near, or a number from 1 to 100");
            Ok(Some(f64::from(amount)))
        }
    }
}

/// The stored value, or an error when it cannot be used.
pub fn parse_mode(value: &str) -> Result<String> {
    threshold(value)?;
    if value.is_empty() {
        bail!("account-switch can be off, hit, near, or a number from 1 to 100");
    }
    Ok(value.into())
}

/// Spare names as stored: `usual` for the usual Claude account, otherwise as `providers` writes them.
pub fn parse_spares(value: &str) -> Result<String> {
    let mut names = Vec::new();
    for name in value.split_whitespace() {
        let key = if name == "usual" { String::new() } else { providers::parse(name)?.key() };
        let name = if key.is_empty() { "usual".to_string() } else { key };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names.join(" "))
}

fn spare_login(name: &str) -> String {
    if name == "usual" { String::new() } else { name.into() }
}

/// How much of a window is used. A reset that has already passed counts as unused.
pub fn window_used(window: Window, now_ms: i64) -> f64 {
    if window.resets_at > 0 && window.resets_at.saturating_mul(1000) <= now_ms { 0.0 } else { window.used_percentage }
}

/// The highest known window, or none when the plan has no window.
pub fn plan_used(plan: &Plan, now_ms: i64) -> Option<f64> {
    let mut used = None;
    for window in [plan.five_hour, plan.seven_day].into_iter().flatten() {
        let value = window_used(window, now_ms);
        used = Some(used.map_or(value, |seen: f64| seen.max(value)));
    }
    used
}

fn over(plan: Option<&Plan>, at: f64, now_ms: i64) -> Option<bool> {
    plan.and_then(|plan| plan_used(plan, now_ms)).map(|used| used >= at)
}

/// Which login `kinwire open` opens, and why.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pick {
    pub login: String,
    /// `hit`, `near`, the custom amount, or `missing`.
    pub why: Option<String>,
    /// Switching is on, the preferred account is over, and no spare can be used.
    pub blocked: bool,
    /// Switching is on and the preferred account is known to be at or over the threshold.
    pub over: bool,
}

fn why_of(mode: &str) -> String {
    match mode {
        "hit" | "near" => mode.into(),
        other => other.into(),
    }
}

fn candidates(preferred: &str, spares: &str, local: &[String]) -> Vec<String> {
    let listed: Vec<String> = if spares.split_whitespace().next().is_none() {
        // Another agent only takes over when the person named it.
        let same = |login: &String| providers::parse(login).is_ok_and(|l| l.provider.is_claude());
        local.iter().filter(|login| *login != preferred && same(login)).cloned().collect()
    } else {
        spares.split_whitespace().map(spare_login).filter(|login| login != preferred).collect()
    };
    listed.into_iter().filter(|login| local.iter().any(|here| here == login)).collect()
}

fn spare(candidates: &[String], plans: &HashMap<String, Plan>, at: f64, now_ms: i64) -> Option<String> {
    let mut known: Vec<(String, f64)> = Vec::new();
    let mut unknown = Vec::new();
    for login in candidates {
        match plans.get(login).and_then(|plan| plan_used(plan, now_ms)) {
            Some(used) if used >= at => {}
            Some(used) => known.push((login.clone(), used)),
            None => unknown.push(login.clone()),
        }
    }
    known.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    known.into_iter().next().map(|(login, _)| login).or_else(|| unknown.into_iter().next())
}

/// Stay on the preferred account unless switching is on and a spare can take the work.
pub fn pick(preferred: &str, mode: &str, spares: &str, plans: &HashMap<String, Plan>, local: &[String], now_ms: i64) -> Pick {
    let stay = Pick { login: preferred.into(), ..Pick::default() };
    let Ok(Some(at)) = threshold(mode) else { return stay };
    let missing = !preferred.is_empty() && !local.iter().any(|login| login == preferred);
    let used = over(plans.get(preferred), at, now_ms);
    // Without a usable plan, stay, unless the preferred folder itself is gone.
    if !missing && used != Some(true) {
        return stay;
    }
    let found = spare(&candidates(preferred, spares, local), plans, at, now_ms);
    match found {
        Some(login) => Pick {
            login,
            why: Some(if missing && used != Some(true) { "missing".into() } else { why_of(mode) }),
            blocked: false,
            over: used == Some(true),
        },
        None if missing => stay,
        None => Pick { login: preferred.into(), why: None, blocked: true, over: true },
    }
}

/// The same choice, from the folders and plans on this computer.
pub fn pick_here(preferred: &str, mode: &str, spares: &str, plans: &HashMap<String, Plan>) -> Pick {
    let other = |key: &str| providers::parse(key).ok().filter(|l| !l.provider.is_claude());
    let mut local = claude::logins();
    // Whether the chosen agent can be opened is found out, and said, when it is.
    local.extend(other(preferred).map(|l| l.key()));
    local.extend(spares.split_whitespace().filter_map(other).filter(|l| l.ready()).map(|l| l.key()));
    pick(preferred, mode, spares, plans, &local, now())
}

/// What `kinwire set` and the overview show for a switch mode.
pub fn mode_name(mode: &str) -> String {
    match mode {
        "hit" => "When a limit is hit".into(),
        "near" => "When near a limit".into(),
        "off" | "" => "Off".into(),
        amount => format!("At {amount}%"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Window;

    fn window(used: f64, resets_at: i64) -> Window {
        Window { used_percentage: used, resets_at }
    }

    fn plan(login: &str, five: Option<Window>, seven: Option<Window>) -> Plan {
        Plan { login: login.into(), five_hour: five, seven_day: seven, seen_at: 0 }
    }

    fn plans(entries: Vec<Plan>) -> HashMap<String, Plan> {
        entries.into_iter().map(|plan| (plan.login.clone(), plan)).collect()
    }

    fn local() -> Vec<String> {
        vec![String::new(), "home".into(), "work".into()]
    }

    #[test]
    fn a_threshold_is_off_hit_near_or_an_amount() {
        assert_eq!(threshold("off").unwrap(), None);
        assert_eq!(threshold("hit").unwrap(), Some(100.0));
        assert_eq!(threshold("near").unwrap(), Some(90.0));
        assert_eq!(threshold("80").unwrap(), Some(80.0));
        assert_eq!(threshold("1").unwrap(), Some(1.0));
        assert_eq!(threshold("100").unwrap(), Some(100.0));
        assert!(threshold("0").is_err());
        assert!(threshold("101").is_err());
        assert!(threshold("maybe").is_err());
        assert_eq!(parse_spares("usual  work usual").unwrap(), "usual work");
        assert!(parse_spares("../x").is_err());
    }

    #[test]
    fn a_window_past_its_reset_counts_as_unused() {
        let now = 2_000_000;
        assert_eq!(window_used(window(100.0, 1_000), now), 0.0);
        assert_eq!(window_used(window(100.0, 3_000), now), 100.0);
        assert_eq!(window_used(window(40.0, 0), now), 40.0);
        let stale = plan("work", Some(window(100.0, 1_000)), Some(window(20.0, 3_000)));
        assert_eq!(plan_used(&stale, now), Some(20.0));
    }

    #[test]
    fn switching_stays_off_even_when_the_plan_is_full() {
        let plans = plans(vec![plan("work", Some(window(100.0, 0)), None), plan("", Some(window(10.0, 0)), None)]);
        let pick = pick("work", "off", "", &plans, &local(), 0);
        assert_eq!(pick, Pick { login: "work".into(), ..Pick::default() });
    }

    #[test]
    fn hit_near_and_a_custom_amount_pick_a_spare() {
        let full = plans(vec![
            plan("work", Some(window(100.0, 0)), Some(window(40.0, 0))),
            plan("", Some(window(50.0, 0)), None),
            plan("home", Some(window(20.0, 0)), None),
        ]);
        assert_eq!(pick("work", "hit", "", &full, &local(), 0).login, "home");
        let near = plans(vec![plan("work", Some(window(90.0, 0)), None), plan("", Some(window(10.0, 0)), None)]);
        assert_eq!(pick("work", "near", "", &near, &local(), 0).login, "");
        assert_eq!(pick("work", "near", "", &near, &local(), 0).why.as_deref(), Some("near"));
        let under_near = plans(vec![plan("work", Some(window(89.0, 0)), None), plan("", Some(window(10.0, 0)), None)]);
        assert_eq!(pick("work", "near", "", &under_near, &local(), 0).login, "work");
        let custom = plans(vec![plan("work", Some(window(80.0, 0)), None), plan("home", Some(window(5.0, 0)), None)]);
        let chosen = pick("work", "80", "home", &custom, &local(), 0);
        assert_eq!((chosen.login.as_str(), chosen.why.as_deref()), ("home", Some("80")));
        let either =
            plans(vec![plan("work", Some(window(10.0, 0)), Some(window(100.0, 0))), plan("", Some(window(1.0, 0)), None)]);
        assert_eq!(pick("work", "hit", "usual", &either, &local(), 0).login, "");
    }

    #[test]
    fn another_agent_takes_over_only_when_it_is_named() {
        let mut local = local();
        local.push("codex".into());
        let full = plans(vec![
            plan("work", Some(window(100.0, 0)), None),
            plan("", Some(window(100.0, 0)), None),
            plan("home", Some(window(100.0, 0)), None),
        ]);
        assert!(pick("work", "hit", "", &full, &local, 0).blocked);
        assert_eq!(pick("work", "hit", "home codex", &full, &local, 0).login, "codex");
        assert_eq!(pick("codex", "hit", "", &full, &local, 0), Pick { login: "codex".into(), ..Pick::default() });
        assert_eq!(parse_spares("usual claude codex/usual ollama/qwen3:8b").unwrap(), "usual codex ollama/qwen3:8b");
    }

    #[test]
    fn unknown_usage_does_not_switch() {
        let plans = plans(vec![plan("", Some(window(10.0, 0)), None)]);
        let chosen = pick("work", "hit", "", &plans, &local(), 0);
        assert_eq!(chosen.login, "work");
        assert!(!chosen.over && !chosen.blocked);
        let empty = HashMap::new();
        assert_eq!(pick("work", "near", "", &empty, &local(), 0).login, "work");
    }

    #[test]
    fn a_stale_window_lets_the_preferred_account_be_used_again() {
        let now = 5_000_000;
        let plans = plans(vec![
            plan("work", Some(window(100.0, 1_000)), Some(window(10.0, 9_000))),
            plan("", Some(window(10.0, 0)), None),
        ]);
        assert_eq!(pick("work", "hit", "", &plans, &local(), now).login, "work");
    }

    #[test]
    fn a_spare_with_known_room_is_preferred_and_a_full_set_stays() {
        let mixed = plans(vec![plan("work", Some(window(100.0, 0)), None), plan("home", Some(window(30.0, 0)), None)]);
        // usual has no plan, home is known and under: home wins.
        assert_eq!(pick("work", "hit", "", &mixed, &local(), 0).login, "home");
        let unknown_only = plans(vec![plan("work", Some(window(100.0, 0)), None)]);
        assert_eq!(pick("work", "hit", "usual", &unknown_only, &local(), 0).login, "");
        let all_full = plans(vec![
            plan("work", Some(window(100.0, 0)), None),
            plan("", Some(window(100.0, 0)), None),
            plan("home", Some(window(99.0, 0)), Some(window(100.0, 0))),
        ]);
        let stuck = pick("work", "hit", "", &all_full, &local(), 0);
        assert_eq!(stuck.login, "work");
        assert!(stuck.blocked && stuck.over);
        let listed = pick("work", "hit", "home", &mixed, &local(), 0);
        assert_eq!(listed.login, "home");
        let missing_spare = pick("work", "hit", "gone", &mixed, &local(), 0);
        assert!(missing_spare.blocked);
    }
}
