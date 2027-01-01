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

/// Models that may be used when switching, first first. Empty means this order.
pub const MODELS: &str = "fable opus sonnet haiku";

/// Model names as stored: aliases such as `opus`, or a full name the agent knows.
pub fn parse_models(value: &str) -> Result<String> {
    let mut names = Vec::new();
    for name in value.split_whitespace() {
        ensure!(
            name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '[' | ']')),
            "a model name can use letters, digits, -, _, ., :, [ and ], up to 64 characters"
        );
        let name = name.to_ascii_lowercase();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names.join(" "))
}

/// The hierarchy that is used: what was stored, or the usual order.
pub fn models_of(stored: &str) -> Vec<String> {
    let text = if stored.trim().is_empty() { MODELS } else { stored };
    text.split_whitespace().map(String::from).collect()
}

/// Which family a model belongs to, such as `opus` for `claude-opus-5-5`.
pub fn family(model: &str) -> String {
    let name = model.trim().to_ascii_lowercase();
    if name.is_empty() || name == "default" {
        return String::new();
    }
    if name == "best" || name.contains("opus") {
        return "opus".into();
    }
    for known in ["fable", "sonnet", "haiku"] {
        if name == known || name.starts_with(&format!("{known}[")) || name.contains(known) {
            return known.into();
        }
    }
    name
}

fn family_window(plan: &Plan, family: &str) -> Option<Window> {
    match family {
        "opus" => plan.seven_day_opus,
        "sonnet" => plan.seven_day_sonnet,
        "fable" => plan.seven_day_fable,
        _ => None,
    }
}

/// Whether this model is at or over the amount, from its own window. Shared windows are left to the account.
pub fn model_over(plan: Option<&Plan>, model: &str, at: f64, now_ms: i64) -> Option<bool> {
    let family = family(model);
    if family.is_empty() {
        return None;
    }
    plan.and_then(|plan| family_window(plan, &family)).map(|window| window_used(window, now_ms) >= at)
}

/// The first model in the hierarchy that is not known to be over. The current one stays if it still has room.
pub fn pick_model(current: &str, hierarchy: &str, plan: Option<&Plan>, at: f64, now_ms: i64) -> String {
    if model_over(plan, current, at, now_ms) != Some(true) {
        return current.into();
    }
    for name in models_of(hierarchy) {
        if family(&name) != family(current) && model_over(plan, &name, at, now_ms) != Some(true) {
            return name;
        }
    }
    current.into()
}

/// Spare names as stored: `usual` for the usual Claude account, `none` for no spare, otherwise as `providers` writes them.
pub fn parse_spares(value: &str) -> Result<String> {
    if value.trim() == "none" {
        return Ok("none".into());
    }
    let mut names = Vec::new();
    for name in value.split_whitespace() {
        ensure!(name != "none", "none means no spare account, and cannot be named with others");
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

fn spare_name(key: &str) -> String {
    if key.is_empty() { "usual".into() } else { key.into() }
}

/// Whether every message of it costs money. Work only goes there if the person named it, and never because nothing was chosen.
fn is_paid(key: &str) -> bool {
    providers::parse(key).is_ok_and(|login| crate::keys::is_keyed(&login))
}

/// Whether this login may take the work. Empty means every other login here that has a plan.
pub fn spare_on(spares: &str, key: &str) -> bool {
    let spares = spares.trim();
    if spares == "none" {
        return false;
    }
    if spares.is_empty() {
        return !is_paid(key);
    }
    let name = spare_name(key);
    spares.split_whitespace().any(|n| n == name)
}

/// What to store after ticking accounts. All of them that have a plan is empty, none of them is `none`.
pub fn store_spares<'a>(on: impl IntoIterator<Item = &'a str>, all: &[String]) -> String {
    store_with(on, all, is_paid)
}

fn store_with<'a>(on: impl IntoIterator<Item = &'a str>, all: &[String], is_paid: impl Fn(&str) -> bool) -> String {
    let on: Vec<String> = on.into_iter().map(spare_name).collect();
    // One that costs money has to be named, so that is no longer all of them without a name.
    let all: Vec<&String> = all.iter().filter(|key| !is_paid(key)).collect();
    if on.is_empty() {
        return "none".into();
    }
    let all_on = !all.is_empty()
        && all.iter().all(|key| on.iter().any(|name| name == &spare_name(key)))
        && on.iter().all(|name| all.iter().any(|key| name == &spare_name(key)));
    if all_on { String::new() } else { on.join(" ") }
}

/// Every login that can take work on this computer. Claude accounts first, then the other agents.
pub fn logins_here() -> Vec<String> {
    let mut names = claude::logins();
    for provider in providers::ALL.iter().filter(|p| !p.is_claude()) {
        for login in provider.logins() {
            if login.ready() {
                let key = login.key();
                if !names.contains(&key) {
                    names.push(key);
                }
            }
        }
    }
    names
}

/// Whether two logins belong to different agents, so a model of one is of no use to the other.
pub fn other_provider(from: &str, to: &str) -> bool {
    match (providers::parse(from), providers::parse(to)) {
        (Ok(from), Ok(to)) => from.provider.id != to.provider.id,
        _ => from != to,
    }
}

fn is_claude(login: &str) -> bool {
    providers::parse(login).is_ok_and(|l| l.provider.is_claude())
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
    /// The model to use instead, when the one that was chosen has reached its own limit.
    pub model: String,
}

fn why_of(mode: &str) -> String {
    match mode {
        "hit" | "near" => mode.into(),
        other => other.into(),
    }
}

fn candidates(preferred: &str, spares: &str, local: &[String]) -> Vec<String> {
    if spares.trim() == "none" {
        return Vec::new();
    }
    let listed: Vec<String> = if spares.split_whitespace().next().is_none() {
        local.iter().filter(|login| *login != preferred).cloned().collect()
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
    pick_with(preferred, "", mode, spares, "", plans, local, now_ms)
}

/// The same choice, and then a model from the hierarchy when the current one has reached its own limit.
#[allow(clippy::too_many_arguments)]
pub fn pick_with(
    preferred: &str,
    model: &str,
    mode: &str,
    spares: &str,
    hierarchy: &str,
    plans: &HashMap<String, Plan>,
    local: &[String],
    now_ms: i64,
) -> Pick {
    let stay = Pick { login: preferred.into(), model: model.into(), ..Pick::default() };
    let Ok(Some(at)) = threshold(mode) else { return stay };
    let missing = !preferred.is_empty() && !local.iter().any(|login| login == preferred);
    let used = over(plans.get(preferred), at, now_ms);
    // Without a usable plan, stay, unless the preferred folder itself is gone.
    let mut chosen = if !missing && used != Some(true) {
        stay.clone()
    } else {
        match spare(&candidates(preferred, spares, local), plans, at, now_ms) {
            Some(login) => Pick {
                login,
                why: Some(if missing && used != Some(true) { "missing".into() } else { why_of(mode) }),
                blocked: false,
                over: used == Some(true),
                model: model.into(),
            },
            None if missing => stay.clone(),
            None => Pick { login: preferred.into(), why: None, blocked: true, over: true, model: model.into() },
        }
    };
    if chosen.blocked {
        chosen.model = model.into();
    } else if !is_claude(&chosen.login) {
        // Another agent does not take a Claude model.
        chosen.model.clear();
    } else {
        let next = pick_model(model, hierarchy, plans.get(&chosen.login), at, now_ms);
        if next != model {
            chosen.why = chosen.why.or_else(|| Some(why_of(mode)));
            chosen.model = next;
        } else {
            chosen.model = model.into();
        }
    }
    chosen
}

/// The same choice, from the folders and plans on this computer.
pub fn pick_here(preferred: &str, mode: &str, spares: &str, plans: &HashMap<String, Plan>) -> Pick {
    pick_here_with(preferred, "", mode, spares, "", plans)
}

/// The same choice, for a session that already has a model.
pub fn pick_here_with(
    preferred: &str,
    model: &str,
    mode: &str,
    spares: &str,
    hierarchy: &str,
    plans: &HashMap<String, Plan>,
) -> Pick {
    let mut local = logins_here();
    if spares.trim().is_empty() {
        local.retain(|key| !is_paid(key));
    }
    // Whether the chosen agent can be opened is found out, and said, when it is.
    if let Ok(login) = providers::parse(preferred) {
        let key = login.key();
        if !local.iter().any(|here| here == &key) {
            local.push(key);
        }
    }
    pick_with(preferred, model, mode, spares, hierarchy, plans, &local, now())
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
        Plan { login: login.into(), five_hour: five, seven_day: seven, seen_at: 0, ..Plan::default() }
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
        assert_eq!(parse_spares("none").unwrap(), "none");
        assert!(parse_spares("none work").is_err());
        assert!(parse_spares("../x").is_err());
        assert!(spare_on("", "codex") && spare_on("", ""));
        assert!(!spare_on("none", "codex") && !spare_on("home", "codex"));
        assert!(spare_on("usual codex", "") && spare_on("usual codex", "codex"));
        assert_eq!(store_spares(["", "home"], &[String::new(), "home".into()]), "");
        assert_eq!(store_spares(std::iter::empty(), &[String::new()]), "none");
        assert_eq!(store_spares(["codex"], &[String::new(), "codex".into()]), "codex");
        // An account that costs money is only used once it is named.
        let (all, paid) = ([String::new(), "home".into(), "api".into()], |key: &str| key == "api");
        assert_eq!(store_with(["", "home"], &all, paid), "");
        assert_eq!(store_with(["", "home", "api"], &all, paid), "usual home api");
        assert_eq!(store_with(["api"], &all, paid), "api");
        assert_eq!(parse_models("Opus  sonnet opus").unwrap(), "opus sonnet");
        assert!(parse_models("../x").is_err());
        assert_eq!(family("claude-opus-5-5"), "opus");
        assert_eq!(family("best"), "opus");
        assert_eq!(models_of(""), ["fable", "opus", "sonnet", "haiku"]);
    }

    #[test]
    fn a_model_limit_moves_down_the_hierarchy_and_a_shared_one_does_not() {
        let mut full = plan("work", Some(window(10.0, 0)), Some(window(10.0, 0)));
        full.seven_day_opus = Some(window(100.0, 0));
        let plans = plans(vec![full, plan("home", Some(window(10.0, 0)), None)]);
        let stay = pick_with("work", "opus", "hit", "", "", &plans, &local(), 0);
        assert_eq!((stay.login.as_str(), stay.model.as_str()), ("work", "fable"));
        let named = pick_with("work", "opus", "hit", "", "sonnet haiku", &plans, &local(), 0);
        assert_eq!(named.model, "sonnet");
        let shared = plans_of_full_account();
        let switched = pick_with("work", "opus", "hit", "", "", &shared, &local(), 0);
        assert_eq!((switched.login.as_str(), switched.model.as_str()), ("home", "opus"));
        let under = pick_with("work", "sonnet", "hit", "", "", &plans, &local(), 0);
        assert_eq!((under.login.as_str(), under.model.as_str()), ("work", "sonnet"));
    }

    fn plans_of_full_account() -> HashMap<String, Plan> {
        plans(vec![plan("work", Some(window(100.0, 0)), None), plan("home", Some(window(10.0, 0)), None)])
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
    fn another_agent_takes_over_when_every_claude_account_is_full() {
        let mut local = local();
        local.push("codex".into());
        let full = plans(vec![
            plan("work", Some(window(100.0, 0)), None),
            plan("", Some(window(100.0, 0)), None),
            plan("home", Some(window(100.0, 0)), None),
        ]);
        let chosen = pick_with("work", "opus", "hit", "", "", &full, &local, 0);
        assert_eq!((chosen.login.as_str(), chosen.model.as_str()), ("codex", ""));
        assert!(pick("work", "hit", "none", &full, &local, 0).blocked);
        let only_home = pick("work", "hit", "home", &full, &local, 0);
        assert_eq!(only_home.login, "work");
        assert!(only_home.blocked);
        assert_eq!(pick("work", "hit", "home codex", &full, &local, 0).login, "codex");
        assert_eq!(pick("codex", "hit", "", &full, &local, 0), Pick { login: "codex".into(), ..Pick::default() });
        assert_eq!(parse_spares("usual claude codex/usual ollama/qwen3:8b").unwrap(), "usual codex ollama/qwen3:8b");
        assert!(other_provider("work", "codex") && !other_provider("work", "home"));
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
