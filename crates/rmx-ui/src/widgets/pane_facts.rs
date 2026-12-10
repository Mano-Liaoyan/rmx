//! What a pane's bar says about its session besides the name, the same way for every kind of
//! session: short facts with an icon each, such as how busy an SSH server is or how large a
//! remote desktop is, and tools that open a menu, such as a desktop's scale.

use std::time::Duration;

use crate::action::ToolMenu;
use crate::icons;

/// What hovering something in a pane's bar explains: a title, then rows of a label and a value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    pub title: String,
    pub rows: Vec<(String, String)>,
}

impl Detail {
    pub fn new(title: impl Into<String>) -> Self {
        Self { title: title.into(), rows: Vec::new() }
    }

    /// With one more row.
    pub fn row(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        self.rows.push((label.into(), value.into()));
        self
    }
}

/// One fact a pane's bar shows: an icon and a few characters, explained on hovering it.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneFact {
    pub glyph: char,
    pub text: String,
    /// What hovering it says.
    pub detail: Detail,
    pub tint: FactTint,
}

/// How a fact is colored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactTint {
    Plain,
    /// Close to full, and worth drawing the eye.
    High,
    /// Coming in, as traffic received.
    Down,
    /// Going out, as traffic sent.
    Up,
}

impl PaneFact {
    fn new(glyph: char, text: String, detail: Detail) -> Self {
        Self { glyph, text, detail, tint: FactTint::Plain }
    }

    fn high_if(mut self, high: bool) -> Self {
        if high {
            self.tint = FactTint::High;
        }
        self
    }

    /// How large a remote desktop is, in its own pixels.
    pub fn resolution(width: u32, height: u32) -> Self {
        let detail = Detail::new("Remote desktop")
            .row("Width", format!("{width} px"))
            .row("Height", format!("{height} px"));
        Self::new(icons::MONITOR, format!("{width}\u{d7}{height}"), detail)
    }
}

/// Whether, and how, a pane's session is protected: the lock at the front of its bar, and what
/// hovering it explains.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneSecurity {
    pub encrypted: bool,
    /// The server is known to be the one meant: its key or certificate was recognised, not only
    /// allowed for once. An encrypted session that is not shows its lock in the warning color.
    pub trusted: bool,
    /// Its title says what it is encrypted with, and its rows what that rests on: how the server
    /// was recognised and what the connection settled on.
    pub detail: Detail,
}

/// A control in a pane's bar that opens a menu, labelled with what is chosen now.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneTool {
    pub glyph: char,
    pub label: String,
    pub tip: &'static str,
    pub menu: ToolMenu,
}

/// How the server behind a pane is doing, as last measured. Whatever could not be measured is
/// `None` and left out of the bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PaneStats {
    /// The share of CPU time spent busy since the measure before, from 0 to 1.
    pub cpu: Option<f32>,
    /// How many CPUs it has.
    pub cores: Option<u32>,
    /// Bytes of memory in use, and in all.
    pub memory: Option<(u64, u64)>,
    /// Bytes in use on the root file system, and what it can hold: used and still free.
    pub disk: Option<(u64, u64)>,
    /// Bytes a second it receives and sends, on all interfaces but loopback.
    pub network: Option<(f64, f64)>,
    /// How long a message takes there and back.
    pub latency: Option<Duration>,
}

/// From this share of CPU, memory or disk on, a figure stands out.
const HIGH: f64 = 0.9;

impl PaneStats {
    /// The facts in the order the bar shows them.
    pub fn facts(&self) -> Vec<PaneFact> {
        let mut out = Vec::new();
        if let Some(cpu) = self.cpu {
            let percent = (f64::from(cpu) * 100.).round().clamp(0., 100.);
            let mut detail = Detail::new("CPU").row("Busy", format!("{percent}%"));
            let text = match self.cores {
                Some(cores) => {
                    detail = detail.row("Cores", cores.to_string());
                    format!("{percent}% ({cores}C)")
                },
                None => format!("{percent}%"),
            };
            detail = detail.row("Over", "the last few seconds, all cores together");
            out.push(PaneFact::new(icons::CPU, text, detail).high_if(f64::from(cpu) >= HIGH));
        }
        if let Some((used, total)) = self.memory {
            let detail = Detail::new("Memory")
                .row("Used", with_share(used, total))
                .row("Available", long_bytes(total.saturating_sub(used)))
                .row("Total", long_bytes(total));
            let fact = PaneFact::new(icons::MEMORY_STICK, used_of(used, total), detail);
            out.push(fact.high_if(share(used, total) >= HIGH));
        }
        if let Some((used, total)) = self.disk {
            let percent = (share(used, total) * 100.).round();
            let text = format!("{} ({percent}%)", used_of(used, total));
            let detail = Detail::new("Disk")
                .row("Mounted on", "/")
                .row("Used", with_share(used, total))
                .row("Free", long_bytes(total.saturating_sub(used)))
                .row("Usable", long_bytes(total));
            out.push(
                PaneFact::new(icons::HARD_DRIVE, text, detail).high_if(share(used, total) >= HIGH),
            );
        }
        if let Some((down, up)) = self.network {
            let detail = Detail::new("Network")
                .row("Received", rate(down))
                .row("Sent", rate(up))
                .row("Counting", "every interface but loopback and container bridges");
            let down = PaneFact::new(icons::ARROW_DOWN, rate(down), detail.clone());
            out.push(PaneFact { tint: FactTint::Down, ..down });
            out.push(PaneFact {
                tint: FactTint::Up,
                ..PaneFact::new(icons::ARROW_UP, rate(up), detail)
            });
        }
        if let Some(latency) = self.latency {
            let detail = Detail::new("Latency")
                .row("Round trip", duration(latency))
                .row("Measured as", "the time the server takes to open a channel");
            out.push(PaneFact::new(icons::ACTIVITY, duration(latency), detail));
        }
        out
    }
}

/// `5.9 GiB (38%)`.
fn with_share(used: u64, total: u64) -> String {
    format!("{} ({:.0}%)", long_bytes(used), share(used, total) * 100.)
}

fn share(used: u64, total: u64) -> f64 {
    if total == 0 { 0. } else { used as f64 / total as f64 }
}

const KIB: f64 = 1024.;

/// The unit for figures up to `total` bytes, and its letter.
fn unit(total: u64) -> (f64, &'static str) {
    let total = total as f64;
    if total >= KIB.powi(4) {
        (KIB.powi(4), "T")
    } else if total >= KIB.powi(3) {
        (KIB.powi(3), "G")
    } else {
        (KIB.powi(2), "M")
    }
}

/// A figure with one decimal while it is short, and none once that would only be noise.
fn short(value: f64) -> String {
    if value < 100. { format!("{value:.1}") } else { format!("{value:.0}") }
}

/// `5.0/15.6G`: both in the unit of the total.
fn used_of(used: u64, total: u64) -> String {
    let (size, letter) = unit(total);
    format!("{}/{}{letter}", short(used as f64 / size), short(total as f64 / size))
}

fn long_bytes(bytes: u64) -> String {
    let (size, letter) = unit(bytes);
    format!("{} {letter}iB", short(bytes as f64 / size))
}

/// `9.4K/s`.
fn rate(bytes: f64) -> String {
    let bytes = bytes.max(0.);
    if bytes < KIB {
        format!("{bytes:.0}B/s")
    } else if bytes < KIB.powi(2) {
        format!("{}K/s", short(bytes / KIB))
    } else if bytes < KIB.powi(3) {
        format!("{}M/s", short(bytes / KIB.powi(2)))
    } else {
        format!("{}G/s", short(bytes / KIB.powi(3)))
    }
}

/// `16ms`, or `1.2s` once it is that slow.
fn duration(time: Duration) -> String {
    let ms = time.as_secs_f64() * 1000.;
    if ms < 1000. { format!("{ms:.0}ms") } else { format!("{:.1}s", ms / 1000.) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn texts(stats: &PaneStats) -> Vec<String> {
        stats.facts().into_iter().map(|fact| fact.text).collect()
    }

    #[test]
    fn every_figure_reads_as_short_as_it_can() {
        let stats = PaneStats {
            cpu: Some(0.031),
            cores: Some(8),
            memory: Some((5 * GIB, GIB * 156 / 10)),
            disk: Some((262 * GIB, 1008 * GIB)),
            network: Some((9.4 * 1024., 3686.)),
            latency: Some(Duration::from_millis(16)),
        };
        assert_eq!(
            texts(&stats),
            ["3% (8C)", "5.0/15.6G", "262/1008G (26%)", "9.4K/s", "3.6K/s", "16ms"]
        );
    }

    #[test]
    fn what_was_not_measured_is_left_out() {
        assert!(texts(&PaneStats::default()).is_empty());
        let stats =
            PaneStats { latency: Some(Duration::from_millis(1500)), ..PaneStats::default() };
        assert_eq!(texts(&stats), ["1.5s"]);
        let stats = PaneStats { cpu: Some(1.), ..PaneStats::default() };
        assert_eq!(texts(&stats), ["100%"]);
    }

    #[test]
    fn units_follow_the_size() {
        assert_eq!(used_of(300 << 20, 900 << 20), "300/900M");
        assert_eq!(used_of(GIB << 10, (2 * GIB) << 10), "1.0/2.0T");
        assert_eq!(rate(512.), "512B/s");
        assert_eq!(rate(5. * 1024. * 1024.), "5.0M/s");
        assert_eq!(rate(-1.), "0B/s");
        assert_eq!(long_bytes(15 * GIB), "15.0 GiB");
    }

    #[test]
    fn a_nearly_full_resource_stands_out() {
        let stats = PaneStats {
            cpu: Some(0.95),
            memory: Some((GIB, 2 * GIB)),
            disk: Some((99 * GIB, 100 * GIB)),
            ..PaneStats::default()
        };
        let tints: Vec<FactTint> = stats.facts().into_iter().map(|fact| fact.tint).collect();
        assert_eq!(tints, [FactTint::High, FactTint::Plain, FactTint::High]);
    }

    #[test]
    fn a_desktop_says_its_size() {
        assert_eq!(PaneFact::resolution(1920, 1128).text, "1920\u{d7}1128");
    }
}
