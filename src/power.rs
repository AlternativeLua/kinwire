//! The battery of a laptop: how full it is, and whether it is plugged in. Each system is asked its own way.

use crate::graphics::said;
use crate::wire::Battery;
use std::path::Path;

/// The answer of `pmset -g batt` on a Mac.
fn pmset(text: &str) -> Option<Battery> {
    let plugged = text.lines().next()?.contains("AC Power");
    // A mouse or a keyboard has one as well, which is not what the computer runs on.
    let line = text.lines().find(|l| l.contains("InternalBattery"))?;
    let mut parts = line.split('\t').nth(1)?.split(';').map(str::trim);
    let percent = parts.next()?.trim_end_matches('%').parse().ok()?;
    let charging = parts.next().is_some_and(|word| matches!(word, "charging" | "finishing charge"));
    let left = parts.next().and_then(|rest| rest.split_whitespace().next()).and_then(|time| {
        let (hours, minutes) = time.split_once(':')?;
        Some(hours.parse::<u32>().ok()? * 60 + minutes.parse::<u32>().ok()?)
    });
    Some(Battery { percent, plugged, charging, minutes: left.filter(|m| *m > 0) })
}

/// What Linux writes down for each source of power.
fn linux(folder: &Path) -> Option<Battery> {
    let places: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
    let read = |place: &Path, name: &str| std::fs::read_to_string(place.join(name)).ok().map(|t| t.trim().to_string());
    let number = |place: &Path, name: &str| read(place, name).and_then(|t| t.parse::<f64>().ok());
    let plugged =
        places.iter().any(|p| matches!(read(p, "type").as_deref(), Some("Mains" | "USB")) && number(p, "online") == Some(1.0));
    // One that belongs to a mouse says that it is for a device.
    let own =
        |p: &&std::path::PathBuf| read(p, "type").as_deref() == Some("Battery") && read(p, "scope").as_deref() != Some("Device");
    let mut own: Vec<_> = places.iter().filter(own).collect();
    own.sort();
    let all: Vec<f64> = own.iter().filter_map(|p| number(p, "capacity")).collect();
    // Some laptops have two.
    let percent = all.iter().sum::<f64>() / all.len().max(1) as f64;
    let states: Vec<String> = own.iter().filter_map(|p| read(p, "status")).collect();
    let has = |word: &str| states.iter().any(|s| s == word);
    let (charging, plugged) = (has("Charging"), plugged || has("Charging") || has("Full") || has("Not charging"));
    // In energy or in charge, whichever this one counts in.
    let time = |p: &Path| {
        let of = |kind: &str, rate: &str| {
            Some((number(p, &format!("{kind}_now"))?, number(p, &format!("{kind}_full"))?, number(p, rate)?))
        };
        let (now, full, rate) = of("energy", "power_now").or_else(|| of("charge", "current_now"))?;
        let left = if charging { full - now } else { now };
        (rate > 0.0 && left > 0.0).then_some((left / rate * 60.0) as u32)
    };
    let minutes = own.first().filter(|_| own.len() == 1 && (charging || !plugged)).and_then(|p| time(p));
    (!all.is_empty()).then(|| Battery { percent: percent.round().clamp(0.0, 100.0) as u8, plugged, charging, minutes })
}

/// Nothing for a computer without one.
pub fn battery() -> Option<Battery> {
    match cfg!(target_os = "macos") {
        true => pmset(&said("/usr/bin/pmset", &["-g", "batt"])?),
        false => linux(Path::new("/sys/class/power_supply")),
    }
}

impl Battery {
    /// Charging, 1 h 5 min until it is full.
    pub fn words(&self) -> String {
        let time = self.minutes.map(|m| if m < 60 { format!("{m} min") } else { format!("{} h {} min", m / 60, m % 60) });
        match (self.plugged, self.charging, time) {
            (_, true, Some(time)) => format!("Charging, {time} until it is full"),
            (_, true, None) => "Charging".into(),
            (true, ..) if self.percent >= 95 => "Plugged in and full".into(),
            (true, ..) => "Plugged in, not charging".into(),
            (_, _, Some(time)) => format!("On battery, {time} left"),
            _ => "On battery".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_says_how_full_it_is() {
        let say = |source: &str, rest: &str| {
            format!(
                "Now drawing from '{source}'\n -Mouse-1 (id=1)\t12%; discharging\n -InternalBattery-0 (id=2)\t{rest} present: true\n"
            )
        };
        let get = |source: &str, rest: &str| pmset(&say(source, rest)).unwrap();
        let on = get("Battery Power", "64%; discharging; 3:10 remaining");
        assert_eq!(on, Battery { percent: 64, plugged: false, charging: false, minutes: Some(190) });
        assert_eq!(on.words(), "On battery, 3 h 10 min left");
        assert_eq!(get("AC Power", "80%; charging; 0:45 remaining").words(), "Charging, 45 min until it is full");
        assert_eq!(get("AC Power", "100%; charged; 0:00 remaining").words(), "Plugged in and full");
        assert_eq!(get("AC Power", "80%; AC attached; not charging").words(), "Plugged in, not charging");
        assert_eq!(get("Battery Power", "9%; discharging; (no estimate)").words(), "On battery");
        // A desktop has none.
        assert!(pmset("Now drawing from 'AC Power'\n").is_none());
    }

    #[test]
    fn linux_says_how_full_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let put = |place: &str, files: &[(&str, &str)]| {
            let place = dir.path().join(place);
            std::fs::create_dir_all(&place).unwrap();
            files.iter().for_each(|(name, text)| std::fs::write(place.join(name), format!("{text}\n")).unwrap());
        };
        assert!(linux(dir.path()).is_none());
        put("AC", &[("type", "Mains"), ("online", "0")]);
        put("hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("capacity", "5"), ("status", "Discharging")]);
        assert!(linux(dir.path()).is_none(), "a mouse is no laptop");
        let energy = [("energy_now", "30000000"), ("energy_full", "60000000"), ("power_now", "10000000")];
        put("BAT0", &[("type", "Battery"), ("capacity", "50"), ("status", "Discharging")]);
        put("BAT0", &energy);
        assert_eq!(linux(dir.path()).unwrap(), Battery { percent: 50, plugged: false, charging: false, minutes: Some(180) });
        put("AC", &[("online", "1")]);
        put("BAT0", &[("status", "Charging")]);
        assert_eq!(linux(dir.path()).unwrap(), Battery { percent: 50, plugged: true, charging: true, minutes: Some(180) });
    }
}
