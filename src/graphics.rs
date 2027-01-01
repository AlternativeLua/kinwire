//! The graphics cards of this computer and how busy they are. No library knows all of them, so each system is asked its own way.

use crate::wire::Card;
use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Longer than this, nobody waits for an answer. A driver that hangs must not take Kinwire with it.
const WAIT: Duration = Duration::from_millis(1500);
const MOST: usize = 8;

/// What a program says, if it does so in time.
pub(crate) fn said(program: &str, args: &[&str]) -> Option<String> {
    let mut command = Command::new(program);
    let mut child = command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    // Read beside the waiting, as a program that says a lot stops until someone listens.
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        out.read_to_string(&mut text).ok().map(|_| text)
    });
    let until = Instant::now() + WAIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return reader.join().ok().flatten().filter(|_| status.success()),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// The lines of `nvidia-smi`: name, memory and used memory in MiB, and how busy it is.
fn nvidia(text: &str) -> Vec<Card> {
    let card = |line: &str| {
        let mut parts = line.split(", ").map(str::trim);
        let name = parts.next().filter(|n| !n.is_empty())?.to_string();
        let mut number = || parts.next().and_then(|n| n.parse::<f64>().ok());
        let (memory, used, busy) = (number()?, number().unwrap_or(0.0), number().unwrap_or(0.0));
        let bytes = |mib: f64| (mib * 1024.0 * 1024.0) as u64;
        Some(Card { name, memory: bytes(memory), memory_used: bytes(used), busy: busy as f32 })
    };
    text.lines().filter_map(card).take(MOST).collect()
}

/// What the driver of AMD writes down for each card.
fn amd(folder: &Path) -> Vec<Card> {
    let mut places: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
    places.retain(|p| p.file_name().is_some_and(|n| n.to_string_lossy().trim_start_matches("card").parse::<u32>().is_ok()));
    places.sort();
    let card = |place: &Path| {
        let read = |name: &str| std::fs::read_to_string(place.join("device").join(name)).ok().map(|t| t.trim().to_string());
        let number = |name: &str| read(name).and_then(|t| t.parse::<u64>().ok());
        let busy = number("gpu_busy_percent")?;
        let name = read("product_name").filter(|n| !n.is_empty()).unwrap_or_else(|| "AMD graphics".into());
        let (memory, used) = (number("mem_info_vram_total").unwrap_or(0), number("mem_info_vram_used").unwrap_or(0));
        Some(Card { name, memory, memory_used: used, busy: busy as f32 })
    };
    places.iter().filter_map(|p| card(p)).take(MOST).collect()
}

/// What `ioreg` says about the graphics of a Mac. They share the memory of the computer, so they have none of their own.
fn apple(text: &str) -> Vec<Card> {
    let after = |key: &str| text.split_once(key).map(|(_, rest)| rest.trim_start_matches([' ', '=']));
    let number = |key: &str| {
        let digits: String = after(key)?.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u64>().ok()
    };
    let Some(busy) = number("\"Device Utilization %\"") else { return Vec::new() };
    let model = after("\"model\"").and_then(|rest| rest.strip_prefix('"')?.split('"').next()).unwrap_or("Graphics");
    let name = match number("\"gpu-core-count\"") {
        Some(cores) => format!("{model}, {cores} graphics cores"),
        None => model.to_string(),
    };
    vec![Card { name, memory: 0, memory_used: number("\"In use system memory\"").unwrap_or(0), busy: busy as f32 }]
}

pub fn cards() -> Vec<Card> {
    if cfg!(target_os = "macos") {
        return said("/usr/sbin/ioreg", &["-r", "-d", "1", "-c", "IOAccelerator"]).map(|t| apple(&t)).unwrap_or_default();
    }
    let asks = ["--query-gpu=name,memory.total,memory.used,utilization.gpu", "--format=csv,noheader,nounits"];
    // In Windows with WSL it lies where no usual path leads.
    let programs = ["nvidia-smi", "/usr/bin/nvidia-smi", "/usr/lib/wsl/lib/nvidia-smi"];
    let mut found = programs.iter().find_map(|p| said(p, &asks)).map(|t| nvidia(&t)).unwrap_or_default();
    found.extend(amd(Path::new("/sys/class/drm")));
    found.truncate(MOST);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_are_read_from_what_each_system_says() {
        let text = "NVIDIA GeForce RTX 3090, 24576, 1204, 37\nNVIDIA T4, 15360, [N/A], [N/A]\n\n";
        let found = nvidia(text);
        assert_eq!((found.len(), found[0].name.as_str(), found[0].memory), (2, "NVIDIA GeForce RTX 3090", 24 << 30));
        assert_eq!((found[0].memory_used >> 20, found[0].busy, found[1].busy), (1204, 37.0, 0.0));
        assert!(nvidia("NVIDIA-SMI has failed because it couldn't communicate with the NVIDIA driver").is_empty());

        let text = r#"  "model" = "Apple M5 Pro"
  "PerformanceStatistics" = {"In use system memory"=989085696,"Device Utilization %"=9,"Tiler Utilization %"=8}
  "gpu-core-count" = 16"#;
        assert_eq!(
            apple(text)[0],
            Card { name: "Apple M5 Pro, 16 graphics cores".into(), memory: 0, memory_used: 989_085_696, busy: 9.0 }
        );
        assert!(apple("").is_empty());

        let dir = tempfile::tempdir().unwrap();
        for (name, file, text) in [
            ("card1", "gpu_busy_percent", "42\n"),
            ("card1", "mem_info_vram_total", "17163091968\n"),
            ("card1", "mem_info_vram_used", "1000\n"),
            ("card1-DP-1", "gpu_busy_percent", "1"),
            ("card0", "vendor", "0x8086"),
        ] {
            std::fs::create_dir_all(dir.path().join(name).join("device")).unwrap();
            std::fs::write(dir.path().join(name).join("device").join(file), text).unwrap();
        }
        let found = amd(dir.path());
        assert_eq!((found.len(), found[0].busy, found[0].memory), (1, 42.0, 17_163_091_968));
    }

    #[test]
    fn a_program_that_hangs_or_is_missing_is_not_waited_for() {
        let began = Instant::now();
        assert!(said("/bin/sleep", &["20"]).is_none() && said("no-such-program", &[]).is_none());
        assert!(began.elapsed() < Duration::from_secs(5));
        assert_eq!(said("/bin/echo", &["hello"]).as_deref(), Some("hello\n"));
    }
}
