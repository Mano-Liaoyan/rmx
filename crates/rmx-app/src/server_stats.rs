//! How the server behind an SSH pane is doing: a read-only script run every few seconds on a
//! channel of its own, and what two of its readings in a row say about CPU, memory, disk and
//! network.
//!
//! The script reads `/proc` and runs `df`, so a Linux server answers all of it. Anything else
//! answers what it can, which may be nothing, and the pane shows what was measured: the latency, at
//! least, which is the time the server takes to open the channel.

use std::time::{Duration, Instant};

use rmx_ui::widgets::PaneStats;

/// How often to measure.
pub const EVERY: Duration = Duration::from_secs(3);
/// How long one measure may take before it is given up.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// More than the script prints on a server with a few hundred network interfaces.
pub const LIMIT: usize = 64 * 1024;

/// Run through `sh`, whatever the login shell is, so it has no single quote of its own. Each part
/// starts with a marker line, so that one that fails leaves the others to be read.
pub const SCRIPT: &str = "sh -c 'export LC_ALL=C
echo @cpu; grep ^cpu /proc/stat 2>/dev/null
echo @mem; grep -E \"^(MemTotal|MemAvailable):\" /proc/meminfo 2>/dev/null
echo @disk; df -kP / 2>/dev/null | tail -n 1
echo @net; tail -n +3 /proc/net/dev 2>/dev/null'";

/// What one run of [`SCRIPT`] read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// CPU time spent busy, and in all, since boot, in ticks.
    pub cpu: Option<(u64, u64)>,
    pub cores: Option<u32>,
    /// KiB in all, and still available.
    pub memory: Option<(u64, u64)>,
    /// KiB used, and still free, on `/`.
    pub disk: Option<(u64, u64)>,
    /// Bytes received and sent since boot.
    pub network: Option<(u64, u64)>,
}

/// Read what [`SCRIPT`] printed. What is not there, or not understood, is `None`.
pub fn parse(text: &str) -> Reading {
    let mut reading = Reading::default();
    let mut section = "";
    let mut cores = 0;
    let mut memory = (None, None);
    let mut network: Option<(u64, u64)> = None;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('@') {
            section = name.trim();
            continue;
        }
        match section {
            "cpu" => {
                let mut fields = line.split_whitespace();
                match fields.next() {
                    Some("cpu") => reading.cpu = cpu_ticks(fields),
                    Some(name)
                        if name.strip_prefix("cpu").is_some_and(|n| n.parse::<u32>().is_ok()) =>
                    {
                        cores += 1;
                    },
                    _ => (),
                }
            },
            "mem" => {
                let mut fields = line.split_whitespace();
                let (key, value) = (fields.next(), fields.next().and_then(|v| v.parse().ok()));
                match key {
                    Some("MemTotal:") => memory.0 = value,
                    Some("MemAvailable:") => memory.1 = value,
                    _ => (),
                }
            },
            "disk" => {
                // From the end, as a file system's name may have spaces in it: used, available,
                // capacity and the mount point.
                let fields: Vec<&str> = line.split_whitespace().collect();
                if let [.., used, available, _, _] = fields[..]
                    && let (Ok(used), Ok(available)) = (used.parse(), available.parse())
                {
                    reading.disk = Some((used, available));
                }
            },
            "net" => {
                let Some((name, counters)) = line.split_once(':') else { continue };
                if virtual_interface(name.trim()) {
                    continue;
                }
                let counters: Vec<u64> =
                    counters.split_whitespace().filter_map(|n| n.parse().ok()).collect();
                if let (Some(&rx), Some(&tx)) = (counters.first(), counters.get(8)) {
                    let (all_rx, all_tx) = network.unwrap_or_default();
                    network = Some((all_rx.saturating_add(rx), all_tx.saturating_add(tx)));
                }
            },
            _ => (),
        }
    }
    reading.cores = (cores > 0).then_some(cores);
    if let (Some(total), Some(available)) = memory {
        reading.memory = Some((total, available));
    }
    reading.network = network;
    reading
}

/// `user nice system idle iowait irq softirq steal`: guest time is in user time already.
fn cpu_ticks<'a>(fields: impl Iterator<Item = &'a str>) -> Option<(u64, u64)> {
    let ticks: Vec<u64> = fields.take(8).map(str::parse).collect::<Result<_, _>>().ok()?;
    if ticks.len() < 4 {
        return None;
    }
    let total: u64 = ticks.iter().sum();
    let idle = ticks[3] + ticks.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

/// Loopback, and the bridges and pairs containers and VMs talk through, which would count their
/// traffic twice.
fn virtual_interface(name: &str) -> bool {
    name == "lo"
        || ["veth", "docker", "br-", "virbr", "cni", "flannel", "cali"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// Turns readings into what the bar shows. CPU and network are rates, so the first reading only
/// gives what is already a level.
#[derive(Debug, Default)]
pub struct Monitor {
    last: Option<(Instant, Reading)>,
}

impl Monitor {
    pub fn update(&mut self, at: Instant, reading: Reading, latency: Duration) -> PaneStats {
        const KIB: u64 = 1024;
        let mut stats = PaneStats {
            cpu: None,
            cores: reading.cores,
            memory: reading
                .memory
                .map(|(total, available)| (total.saturating_sub(available) * KIB, total * KIB)),
            disk: reading.disk.map(|(used, free)| (used * KIB, (used + free) * KIB)),
            network: None,
            latency: Some(latency),
        };
        if let Some((then, last)) = self.last {
            if let (Some((busy, total)), Some((was_busy, was_total))) = (reading.cpu, last.cpu)
                && let (Some(busy), Some(total)) =
                    (busy.checked_sub(was_busy), total.checked_sub(was_total))
                && total > 0
            {
                stats.cpu = Some((busy as f64 / total as f64) as f32);
            }
            let seconds = at.duration_since(then).as_secs_f64();
            if let (Some((rx, tx)), Some((was_rx, was_tx))) = (reading.network, last.network)
                && let (Some(rx), Some(tx)) = (rx.checked_sub(was_rx), tx.checked_sub(was_tx))
                && seconds > 0.
            {
                stats.network = Some((rx as f64 / seconds, tx as f64 / seconds));
            }
        }
        self.last = Some((at, reading));
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: &str = "@cpu
cpu  100 0 100 700 100 0 0 0 0 0
cpu0 50 0 50 350 50 0 0 0 0 0
cpu1 50 0 50 350 50 0 0 0 0 0
@mem
MemTotal:       16000000 kB
MemAvailable:   11000000 kB
@disk
/dev/mapper/root vg 1000000 250000 750000 25% /
@net
    lo: 999999 10 0 0 0 0 0 0 999999 10 0 0 0 0 0 0
  eth0: 5000 40 0 0 0 0 0 0 2000 20 0 0 0 0 0 0
docker0: 777 1 0 0 0 0 0 0 777 1 0 0 0 0 0 0
  wlan0: 1000 4 0 0 0 0 0 0 500 2 0 0 0 0 0 0
";

    #[test]
    fn a_linux_server_answers_everything() {
        let reading = parse(LINUX);
        assert_eq!(reading.cpu, Some((200, 1000)), "iowait is idle time");
        assert_eq!(reading.cores, Some(2));
        assert_eq!(reading.memory, Some((16_000_000, 11_000_000)));
        assert_eq!(reading.disk, Some((250_000, 750_000)), "a name with a space");
        assert_eq!(reading.network, Some((6000, 2500)), "no loopback, no bridges");
    }

    #[test]
    fn what_a_server_cannot_answer_is_none_and_the_rest_still_counts() {
        // A BSD: no /proc, but df.
        let reading = parse("@cpu\n@mem\n@disk\n/dev/ada0p2 100 40 60 40% /\n@net\n");
        assert_eq!(reading, Reading { disk: Some((40, 60)), ..Reading::default() });
        // A shell that is not sh at all.
        assert_eq!(parse("'sh' is not recognized as a command\r\n"), Reading::default());
        // An old kernel, with no MemAvailable.
        assert_eq!(parse("@mem\nMemTotal: 100 kB\nMemFree: 50 kB\n").memory, None);
    }

    #[test]
    fn rates_come_from_two_readings_in_a_row() {
        let mut monitor = Monitor::default();
        let start = Instant::now();
        let first = monitor.update(start, parse(LINUX), Duration::from_millis(16));
        assert_eq!(first.cpu, None);
        assert_eq!(first.network, None);
        assert_eq!(first.memory, Some((5_000_000 * 1024, 16_000_000 * 1024)));
        assert_eq!(first.disk, Some((250_000 * 1024, 1_000_000 * 1024)));
        assert_eq!(first.latency, Some(Duration::from_millis(16)));

        let mut later = parse(LINUX);
        later.cpu = Some((200 + 300, 1000 + 1000));
        later.network = Some((6000 + 3000, 2500 + 600));
        let second = monitor.update(start + Duration::from_secs(3), later, Duration::ZERO);
        assert_eq!(second.cpu, Some(0.3));
        assert_eq!(second.network, Some((1000., 200.)));
    }

    #[test]
    fn counters_that_went_back_give_no_rate() {
        let mut monitor = Monitor::default();
        let start = Instant::now();
        monitor.update(start, parse(LINUX), Duration::ZERO);
        let reset = Reading { cpu: Some((1, 2)), network: Some((0, 0)), ..parse(LINUX) };
        let stats = monitor.update(start + Duration::from_secs(3), reset, Duration::ZERO);
        assert_eq!((stats.cpu, stats.network), (None, None));
    }

    #[test]
    fn the_script_has_no_quote_that_would_end_it_early() {
        let inner = SCRIPT.strip_prefix("sh -c '").and_then(|s| s.strip_suffix('\'')).unwrap();
        assert!(!inner.contains('\''));
    }
}
