//! What a computer is made of and how busy it is. Only the other computers of the same person are told.

use crate::guard;
use crate::net::ask_for;
use crate::node::{Node, lock};
use crate::wire::{Answer, Frame, MAX_FRAME, Machine};
use anyhow::Result;
use std::time::{Duration, Instant};
use sysinfo::{CpuRefreshKind, Disks, MINIMUM_CPU_UPDATE_INTERVAL, MemoryRefreshKind, RefreshKind, System};

/// How often it is measured at most, however many ask.
const FRESH: Duration = Duration::from_secs(1);
/// Busier than this, nobody would call a computer idle.
const BUSY: f32 = 50.0;

#[derive(Default)]
pub(crate) struct Gauge {
    system: Option<System>,
    last: Option<(Instant, Machine)>,
}

impl Gauge {
    /// Takes a moment the first time, as how busy it is can only be told from two looks at it.
    pub fn read(&mut self) -> Machine {
        if let Some((_, known)) = self.last.as_ref().filter(|(at, _)| at.elapsed() < FRESH) {
            return known.clone();
        }
        let what = RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::nothing().with_cpu_usage())
            .with_memory(MemoryRefreshKind::nothing().with_ram());
        let first = self.system.is_none();
        let system = self.system.get_or_insert_with(|| System::new_with_specifics(what));
        if first {
            std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
        }
        system.refresh_specifics(what);
        let chip = system.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
        let (disk, free) = disk();
        let machine = Machine {
            system: System::long_os_version().unwrap_or_default(),
            chip,
            cores: System::physical_core_count().unwrap_or(system.cpus().len()) as u32,
            memory: system.total_memory(),
            disk,
            busy: system.global_cpu_usage(),
            memory_used: system.used_memory(),
            disk_free: free,
            up_seconds: System::uptime(),
        };
        self.last = Some((Instant::now(), machine.clone()));
        machine
    }
}

/// The size of the disk that the person's own files are on, and what is free of it.
fn disk() -> (u64, u64) {
    let home = std::env::home_dir().unwrap_or_else(|| "/".into());
    let disks = Disks::new_with_refreshed_list();
    let here = disks.iter().filter(|d| home.starts_with(d.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len());
    here.map_or((0, 0), |d| (d.total_space(), d.available_space()))
}

/// 16 GB, or 1.8 TB.
pub fn size(bytes: u64, binary: bool) -> String {
    let step = if binary { 1024.0 } else { 1000.0 };
    let gb = bytes as f64 / step / step / step;
    match gb {
        _ if gb >= 1000.0 => format!("{:.1} TB", gb / step),
        _ if gb >= 10.0 => format!("{gb:.0} GB"),
        _ => format!("{gb:.1} GB"),
    }
}

impl Machine {
    /// In one line: the chip, its cores and the memory.
    pub fn specs(&self) -> String {
        let cores = (self.cores > 0).then(|| format!("{} cores", self.cores));
        let memory = (self.memory > 0).then(|| size(self.memory, true));
        let chip = Some(self.chip.clone()).filter(|c| !c.is_empty());
        chip.into_iter().chain(cores).chain(memory).collect::<Vec<_>>().join(", ")
    }

    /// From another computer, whose words and numbers may be anything.
    fn checked(self) -> Self {
        let part = |used: u64, all: u64| used.min(all);
        Self {
            system: guard::one_line(&self.system, 64),
            chip: guard::one_line(&self.chip, 64),
            cores: self.cores.min(4096),
            busy: if self.busy.is_finite() { self.busy.clamp(0.0, 100.0) } else { 0.0 },
            memory_used: part(self.memory_used, self.memory),
            disk_free: part(self.disk_free, self.disk),
            ..self
        }
    }
}

impl Node {
    /// Reads from the system, so not where nothing may wait.
    pub(crate) fn machine_here(&self) -> Machine {
        lock(&self.0.gauge).read()
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.machine_here().busy > BUSY
    }

    /// This computer and the others of the same person that are connected.
    pub async fn machines(&self) -> Result<Vec<(String, Machine)>> {
        let node = self.clone();
        let mut asking = tokio::task::JoinSet::new();
        for peer in lock(&self.0.store).peers()?.into_iter().filter(|p| p.mine && !p.paused) {
            let Some(link) = self.link(peer.id).filter(|l| l.speaks() >= 7) else { continue };
            let Some(conn) = link.live() else { continue };
            asking.spawn(async move {
                let answer = tokio::time::timeout(Duration::from_secs(3), ask_for(&conn, &Frame::Machine, MAX_FRAME)).await;
                match answer {
                    Ok(Ok(Answer::Machine(machine))) => Some((peer.name, machine.checked())),
                    _ => None,
                }
            });
        }
        let mut all = vec![(self.device()?, tokio::task::spawn_blocking(move || node.machine_here()).await?)];
        let mut others: Vec<_> = asking.join_all().await.into_iter().flatten().collect();
        others.sort_by(|a, b| a.0.cmp(&b.0));
        all.extend(others);
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_can_be_measured() {
        let mut gauge = Gauge::default();
        let found = gauge.read();
        assert!(found.cores > 0 && found.memory > 1 << 28 && found.memory_used > 0 && found.memory_used <= found.memory);
        assert!(found.disk >= found.disk_free && found.disk > 0 && (0.0..=100.0).contains(&found.busy));
        // Whoever asks at once gets the same again.
        assert_eq!(gauge.read(), found);
        assert!(found.specs().contains("cores"), "{}", found.specs());
    }

    #[test]
    fn numbers_of_others_are_kept_in_their_bounds() {
        let odd =
            Machine { busy: f32::NAN, memory: 10, memory_used: 99, disk: 5, disk_free: 7, cores: u32::MAX, ..Machine::default() };
        let odd = Machine { chip: format!("Chip\n{}", "x".repeat(200)), ..odd }.checked();
        assert_eq!((odd.busy, odd.memory_used, odd.disk_free, odd.cores), (0.0, 10, 5, 4096));
        assert!(!odd.chip.contains('\n') && odd.chip.chars().count() <= 65);
        assert_eq!((size(16 << 30, true).as_str(), size(1_000_000_000_000, false).as_str()), ("16 GB", "1.0 TB"));
        assert_eq!(size(8_500_000_000, false), "8.5 GB");
    }
}
