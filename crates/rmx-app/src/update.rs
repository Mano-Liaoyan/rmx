//! Updating rmx from the latest GitHub release of [`REPOSITORY`].
//!
//! A release build carries the tag it was built from, stamped in by the release workflow through
//! `RMX_RELEASE_TAG`. A build without one, as from source, never looks for a release.
//!
//! The updater lives on the runtime. A few seconds after start, then daily while that is turned
//! on, and whenever asked, it reads the latest release and compares its tag with this build's as
//! semantic versions. Asked to update, it downloads the release file for this kind of install,
//! checks that it is the size the release lists, and starts a helper that waits for rmx to quit,
//! installs it and starts rmx again (see [`install`]). The app then quits the way it always does,
//! so that the windows and their session are saved. With no file for this kind of install it
//! opens the release page instead.
//!
//! Everything goes through the system's `curl` (see [`curl`]). `RMX_UPDATE_FEED` points the
//! updater at another feed than GitHub's, which may be a `file://` URL, for testing.

mod curl;
mod install;
mod release;
mod version;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::sync::mpsc;
use tokio::time::Instant;

pub use release::Release;
use version::Version;

/// Where releases come from.
pub const REPOSITORY: &str = "Mano-Liaoyan/rmx";
/// How long after start the first check waits, out of the way of starting up.
const FIRST_CHECK: Duration = Duration::from_secs(5);
/// How long between automatic checks.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// How often the updater wakes to see whether a check is due. The wall clock decides, which
/// goes on while a laptop sleeps.
const TICK: Duration = Duration::from_secs(60 * 60);
/// Download folders older than this are left over from an earlier update, and are removed.
const STALE: Duration = Duration::from_secs(24 * 60 * 60);
/// Points the updater at another release feed, for testing.
const FEED_VARIABLE: &str = "RMX_UPDATE_FEED";

/// The tag this build was stamped with, none for a build from source.
pub fn stamped() -> Option<&'static str> {
    stamp(option_env!("RMX_RELEASE_TAG"))
}

/// A stamp that is a version, as an empty one, from a build run by hand, is not.
fn stamp(tag: Option<&'static str>) -> Option<&'static str> {
    tag.map(str::trim).filter(|tag| Version::parse(tag).is_some())
}

/// This build's version, as the settings show it.
pub fn version_label(stamp: Option<&str>) -> String {
    match stamp {
        Some(tag) => tag.strip_prefix(['v', 'V']).unwrap_or(tag).to_owned(),
        None => format!("{} (built from source)", env!("CARGO_PKG_VERSION")),
    }
}

/// What the updater is doing, or last found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Built from source: there is nothing to compare with.
    Unstamped,
    /// Nothing checked yet.
    Idle,
    /// Reading the latest release. `newer` is a release already found.
    Checking {
        newer: Option<Arc<Release>>,
    },
    UpToDate,
    Available(Arc<Release>),
    CheckFailed {
        reason: String,
        newer: Option<Arc<Release>>,
    },
    Downloading(Arc<Release>),
    UpdateFailed {
        reason: String,
        newer: Arc<Release>,
    },
    /// There is no file for this kind of install, so the release page was opened.
    PageOpened(Arc<Release>),
    /// The helper is waiting for rmx to quit.
    Restarting(Arc<Release>),
}

impl Status {
    /// What the settings say about it.
    pub fn text(&self) -> String {
        match self {
            Self::Unstamped => "Built from source: updates are not checked".to_owned(),
            Self::Idle => "Not checked yet".to_owned(),
            Self::Checking { .. } => "Checking for updates…".to_owned(),
            Self::UpToDate => "Up to date".to_owned(),
            Self::Available(release) => format!("rmx {} is available", release.label()),
            Self::CheckFailed { reason, .. } => format!("Could not check for updates: {reason}"),
            Self::Downloading(release) => format!("Downloading rmx {}…", release.label()),
            Self::UpdateFailed { reason, .. } => format!("Could not update: {reason}"),
            Self::PageOpened(release) => format!(
                "rmx {} has no download for this install: its release page is open",
                release.label()
            ),
            Self::Restarting(release) => format!("Restarting into rmx {}…", release.label()),
        }
    }

    /// Whether [`Status::text`] tells of a failure.
    pub fn failed(&self) -> bool {
        matches!(self, Self::CheckFailed { .. } | Self::UpdateFailed { .. })
    }

    /// The newer release to offer, unless it is being installed already.
    pub fn newer(&self) -> Option<&Arc<Release>> {
        match self {
            Self::Checking { newer } | Self::CheckFailed { newer, .. } => newer.as_ref(),
            Self::Available(release)
            | Self::Downloading(release)
            | Self::PageOpened(release)
            | Self::UpdateFailed { newer: release, .. } => Some(release),
            Self::Unstamped | Self::Idle | Self::UpToDate | Self::Restarting(_) => None,
        }
    }

    /// Whether a check may start: not while one runs, nor while installing.
    pub fn can_check(&self) -> bool {
        !matches!(
            self,
            Self::Unstamped | Self::Checking { .. } | Self::Downloading(_) | Self::Restarting(_)
        )
    }

    /// Whether the newer release can be installed now.
    pub fn can_update(&self) -> bool {
        self.newer().is_some() && !matches!(self, Self::Downloading(_) | Self::Checking { .. })
    }
}

/// The updater's state as the interface shows it, formatted once per change rather than per
/// frame.
pub struct Shown {
    pub status: Status,
    pub text: String,
    /// What hovering the title bar's button says.
    pub tip: String,
    pub version: String,
}

impl Shown {
    pub fn new(stamp: Option<&str>) -> Self {
        let status = if stamp.is_some() { Status::Idle } else { Status::Unstamped };
        let mut shown = Self {
            status: Status::Idle,
            text: String::new(),
            tip: String::new(),
            version: version_label(stamp),
        };
        shown.set(status);
        shown
    }

    pub fn set(&mut self, status: Status) {
        self.text = status.text();
        self.tip = match (&status, status.newer()) {
            (Status::Downloading(release), _) => format!("Downloading rmx {}…", release.label()),
            (_, Some(release)) if release.file.is_some() => {
                format!("Update to rmx {}", release.label())
            },
            (_, Some(release)) => format!("rmx {} is out: open its release page", release.label()),
            (_, None) => String::new(),
        };
        self.status = status;
    }
}

/// What the app asks of the updater.
#[derive(Debug)]
enum Order {
    Check,
    /// Check by itself, or only when asked.
    Auto(bool),
    Install,
}

/// The way to the updater's task. Does nothing for a build from source.
pub struct Updater {
    orders: Option<mpsc::UnboundedSender<Order>>,
}

/// Where the latest release is read from.
#[derive(Clone, Debug)]
struct Feed {
    url: String,
    /// Which URLs it may send the updater to, as `curl --proto` lists them and as prefixes.
    protocols: &'static str,
    schemes: &'static [&'static str],
}

impl Feed {
    fn github() -> Self {
        Self {
            url: format!("https://api.github.com/repos/{REPOSITORY}/releases/latest"),
            protocols: "=https",
            schemes: &["https://"],
        }
    }

    fn from_env() -> Self {
        match std::env::var(FEED_VARIABLE) {
            Ok(url) if !url.is_empty() => {
                Self { url, protocols: "=https,file", schemes: &["https://", "file://"] }
            },
            _ => Self::github(),
        }
    }
}

impl Updater {
    /// Start the updater, telling `tell` each change of [`Status`]. With `auto`, it checks a few
    /// seconds from now and daily. A build without a stamp gets one that does nothing.
    pub fn start(
        runtime: &tokio::runtime::Handle,
        stamp: Option<&str>,
        auto: bool,
        tell: impl Fn(Status) + Send + Sync + 'static,
    ) -> Self {
        let Some(current) = stamp.and_then(Version::parse) else { return Self { orders: None } };
        let (orders, inbox) = mpsc::unbounded_channel();
        let task = Task {
            inbox,
            tell: Arc::new(tell),
            current,
            feed: Feed::from_env(),
            latest: None,
            checked: None,
        };
        runtime.spawn(task.run(auto));
        Self { orders: Some(orders) }
    }

    pub fn check_now(&self) {
        self.send(Order::Check);
    }

    pub fn set_auto(&self, auto: bool) {
        self.send(Order::Auto(auto));
    }

    /// Install the newer release found, quitting once the helper waits for that.
    pub fn install(&self) {
        self.send(Order::Install);
    }

    fn send(&self, order: Order) {
        if let Some(orders) = &self.orders {
            let _ = orders.send(order);
        }
    }
}

struct Task {
    inbox: mpsc::UnboundedReceiver<Order>,
    tell: Arc<dyn Fn(Status) + Send + Sync>,
    current: Version,
    feed: Feed,
    /// The newer release last found.
    latest: Option<Arc<Release>>,
    /// When the last check was, by the wall clock.
    checked: Option<SystemTime>,
}

impl Task {
    async fn run(mut self, mut auto: bool) {
        let mut due = auto.then(|| Instant::now() + FIRST_CHECK);
        loop {
            let order = match due {
                Some(at) => tokio::select! {
                    order = self.inbox.recv() => order,
                    () = tokio::time::sleep_until(at) => {
                        if self.checked.is_none_or(|at| elapsed(at) >= EVERY) {
                            self.check().await;
                        }
                        due = Some(Instant::now() + TICK);
                        continue;
                    },
                },
                None => self.inbox.recv().await,
            };
            match order {
                // The app has gone.
                None => return,
                Some(Order::Check) => self.check().await,
                Some(Order::Auto(on)) => {
                    // Turned on, it looks a few seconds later whether a check is due.
                    if on && !auto {
                        due = Some(Instant::now() + FIRST_CHECK);
                    } else if !on {
                        due = None;
                    }
                    auto = on;
                },
                Some(Order::Install) => {
                    // Asked twice, it goes on with the first.
                    while let Ok(Order::Install) = self.inbox.try_recv() {}
                    self.install().await;
                },
            }
        }
    }

    async fn check(&mut self) {
        (self.tell)(Status::Checking { newer: self.latest.clone() });
        let feed = self.feed.clone();
        let read = tokio::task::spawn_blocking(move || {
            crate::background::off_main("update check");
            let body = curl::fetch(&feed.url, feed.protocols)?;
            let mut release = Release::parse(&body, feed.schemes)?;
            release.file = installable(&release).map(|(_, asset)| asset);
            Ok(release)
        })
        .await
        .unwrap_or_else(|err| Err(format!("The check stopped: {err}")));
        self.checked = Some(SystemTime::now());
        let status = match read {
            Ok(release) if release.version > self.current => {
                let release = Arc::new(release);
                self.latest = Some(release.clone());
                Status::Available(release)
            },
            Ok(_) => {
                self.latest = None;
                Status::UpToDate
            },
            Err(reason) => Status::CheckFailed { reason, newer: self.latest.clone() },
        };
        (self.tell)(status);
    }

    async fn install(&mut self) {
        let Some(release) = self.latest.clone() else {
            (self.tell)(Status::CheckFailed {
                reason: "There is no newer release to install".to_owned(),
                newer: None,
            });
            return;
        };
        (self.tell)(Status::Downloading(release.clone()));
        let feed = self.feed.clone();
        let wanted = release.clone();
        let done = tokio::task::spawn_blocking(move || {
            crate::background::off_main("update download");
            install(&wanted, &feed)
        })
        .await
        .unwrap_or_else(|err| Err(format!("The update stopped: {err}")));
        (self.tell)(match done {
            Ok(Installed::Restart) => Status::Restarting(release),
            Ok(Installed::PageOpened) => Status::PageOpened(release),
            Err(reason) => Status::UpdateFailed { reason, newer: release },
        });
    }
}

/// How long ago `at` was, a clock set back counting as long ago.
fn elapsed(at: SystemTime) -> Duration {
    SystemTime::now().duration_since(at).unwrap_or(Duration::MAX)
}

/// What came of installing.
#[derive(Debug, PartialEq, Eq)]
enum Installed {
    /// The helper is waiting for rmx to quit.
    Restart,
    PageOpened,
}

/// Download the file for this kind of install and start the helper; or, with no such file, or no
/// way to put it in place, open the release page.
fn install(release: &Release, feed: &Feed) -> Result<Installed, String> {
    let Some((target, asset)) = installable(release) else {
        curl::open_page(&release.page)?;
        return Ok(Installed::PageOpened);
    };

    let temp = std::env::temp_dir();
    remove_stale(&temp);
    let dir = fresh_dir(&temp)?;
    let file = dir.join(&asset.name);
    let bytes = curl::download(&asset.url, &file, feed.protocols)
        .map_err(|err| format!("Could not download {}: {err}", asset.name))?;
    if bytes != asset.size {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!(
            "{} came to {bytes} bytes, not the {} the release lists",
            asset.name, asset.size
        ));
    }
    let (name, text) = target.helper();
    let script = dir.join(name);
    std::fs::write(&script, text)
        .map_err(|err| format!("Could not write {}: {err}", script.display()))?;
    target.start_helper(&script, std::process::id(), &file)?;
    Ok(Installed::Restart)
}

/// What this copy of rmx is, and the file of `release` that replaces it, if there is one and it
/// can be put in place.
fn installable(release: &Release) -> Option<(install::Target, release::Asset)> {
    let target = install::Target::here().ok()??;
    let asset = target.pick(&release.assets)?.clone();
    let placeable = target.swapped_in().is_none_or(install::writable);
    placeable.then_some((target, asset))
}

/// The prefix of the folders downloads go in.
const DIR_PREFIX: &str = "rmx-update-";

/// A new, empty folder in `temp` for one update: only rmx's user can look in it.
fn fresh_dir(temp: &Path) -> Result<PathBuf, String> {
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let dir = temp.join(format!("{DIR_PREFIX}{}-{}", std::process::id(), nanos.as_nanos()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir).map_err(|err| format!("Could not make {}: {err}", dir.display()))?;
    Ok(dir)
}

/// Remove what earlier updates left in `temp`: their helper's script and log.
fn remove_stale(temp: &Path) {
    let Ok(entries) = std::fs::read_dir(temp) else { return };
    for entry in entries.flatten() {
        let ours = entry.file_name().to_str().is_some_and(|name| name.starts_with(DIR_PREFIX));
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|modified| elapsed(modified) >= STALE);
        if ours && old && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn release(tag: &str) -> Arc<Release> {
        Arc::new(Release {
            tag: tag.to_owned(),
            version: Version::parse(tag).unwrap(),
            page: format!("https://github.com/{REPOSITORY}/releases/tag/{tag}"),
            assets: Vec::new(),
            file: None,
        })
    }

    #[test]
    fn only_a_stamp_that_is_a_version_turns_checking_on() {
        assert_eq!(stamp(Some("v0.1.17")), Some("v0.1.17"));
        assert_eq!(stamp(Some(" v0.1.17\n")), Some("v0.1.17"));
        assert_eq!(stamp(Some("")), None, "a release build run by hand, without a tag");
        assert_eq!(stamp(Some("main")), None);
        assert_eq!(stamp(None), None);
        if option_env!("RMX_RELEASE_TAG").is_none() {
            assert_eq!(stamped(), None, "tests are built from source");
        }
    }

    #[test]
    fn the_version_shown_is_the_tag_or_says_it_is_from_source() {
        assert_eq!(version_label(Some("v0.2.0")), "0.2.0");
        assert_eq!(
            version_label(None),
            format!("{} (built from source)", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn a_newer_release_is_offered_until_it_is_being_installed() {
        let newer = release("v0.2.0");
        assert_eq!(Status::Available(newer.clone()).newer(), Some(&newer));
        assert!(Status::Available(newer.clone()).can_update());
        let failed = Status::CheckFailed { reason: "offline".into(), newer: Some(newer.clone()) };
        assert_eq!(failed.newer(), Some(&newer), "a failed recheck keeps what it found");
        assert!(failed.failed());
        let downloading = Status::Downloading(newer.clone());
        assert!(downloading.newer().is_some() && !downloading.can_update());
        assert!(!downloading.can_check());
        assert_eq!(Status::Restarting(newer).newer(), None);
        assert_eq!(Status::UpToDate.newer(), None);
        assert!(!Status::Unstamped.can_check());
    }

    #[test]
    fn what_is_shown_is_formatted_when_it_changes() {
        let mut shown = Shown::new(Some("v0.1.17"));
        assert_eq!((shown.version.as_str(), shown.text.as_str()), ("0.1.17", "Not checked yet"));
        assert_eq!(shown.tip, "");
        shown.set(Status::Available(release("v0.2.0")));
        assert_eq!(shown.text, "rmx 0.2.0 is available");
        assert_eq!(shown.tip, "rmx 0.2.0 is out: open its release page");
        let mut installable = (*release("v0.2.0")).clone();
        installable.file = Some(release::Asset {
            name: "rmx-0.2.0-x64.exe".into(),
            url: "https://h/x".into(),
            size: 1,
        });
        shown.set(Status::Available(Arc::new(installable)));
        assert_eq!(shown.tip, "Update to rmx 0.2.0");
        shown.set(Status::Downloading(release("v0.2.0")));
        assert_eq!(shown.tip, "Downloading rmx 0.2.0…");
        let source = Shown::new(None);
        assert_eq!(source.status, Status::Unstamped);
        assert!(source.text.contains("not checked"));
    }

    /// The task against a feed in a file: told to check, it reads the feed and compares.
    fn checked_against(current: &str, latest: &str) -> Vec<Status> {
        let dir = tempfile::tempdir().unwrap();
        let feed = dir.path().join("latest.json");
        std::fs::write(&feed, format!(r#"{{"tag_name": "{latest}", "html_url": "https://x/y"}}"#))
            .unwrap();
        let url = file_url(&feed);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let heard = seen.clone();
        runtime.block_on(async move {
            let (orders, inbox) = mpsc::unbounded_channel();
            let task = Task {
                inbox,
                tell: Arc::new(move |status| heard.lock().unwrap().push(status)),
                current: Version::parse(current).unwrap(),
                feed: Feed { url, protocols: "=file", schemes: &["https://"] },
                latest: None,
                checked: None,
            };
            orders.send(Order::Check).unwrap();
            drop(orders);
            task.run(false).await;
        });
        std::mem::take(&mut *seen.lock().unwrap())
    }

    #[test]
    fn a_check_finds_a_newer_tag_and_only_a_newer_one() {
        if curl_missing() {
            eprintln!("no curl here: skipped");
            return;
        }
        let newer = checked_against("v0.1.16", "v0.1.17");
        assert!(matches!(newer[0], Status::Checking { newer: None }), "{newer:?}");
        assert!(matches!(&newer[1], Status::Available(release) if release.tag == "v0.1.17"));
        let same = checked_against("v0.1.17", "v0.1.17");
        assert_eq!(same[1], Status::UpToDate);
        let older = checked_against("v0.2.0-rc.1", "v0.1.17");
        assert_eq!(older[1], Status::UpToDate, "{older:?}");
        let pre = checked_against("v0.2.0-rc.1", "v0.2.0");
        assert!(matches!(pre[1], Status::Available(_)), "a release follows its pre-release");
    }

    fn curl_program() -> PathBuf {
        curl::program()
    }

    fn curl_missing() -> bool {
        std::process::Command::new(curl_program()).arg("--version").output().is_err()
    }

    /// `path` as a `file://` URL, which `curl` reads.
    fn file_url(path: &Path) -> String {
        format!("file:///{}", path.display().to_string().replace('\\', "/").trim_start_matches('/'))
    }

    #[test]
    fn a_download_of_the_wrong_size_is_refused_before_anything_runs() {
        // The test binary, wherever it is, is what the release would install over.
        let Some(target) = install::Target::here().ok().flatten() else { return };
        if curl_missing() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let name = format!("rmx-9.9.9{}", target.suffix());
        let served = dir.path().join(&name);
        std::fs::write(&served, b"not rmx").unwrap();
        let release = Release {
            tag: "v9.9.9".to_owned(),
            version: Version::parse("v9.9.9").unwrap(),
            // No page: whatever happens, no browser opens.
            page: String::new(),
            assets: vec![release::Asset { name, url: file_url(&served), size: 1000 }],
            file: None,
        };
        if installable(&release).is_none() {
            return;
        }
        let feed = Feed { url: String::new(), protocols: "=file", schemes: &["file://"] };
        let err = install(&release, &feed).unwrap_err();
        assert!(err.contains("came to 7 bytes, not the 1000"), "{err}");
    }

    #[test]
    fn a_check_of_a_feed_that_is_not_there_fails_and_says_why() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let heard = seen.clone();
        runtime.block_on(async move {
            let (orders, inbox) = mpsc::unbounded_channel();
            let task = Task {
                inbox,
                tell: Arc::new(move |status| heard.lock().unwrap().push(status)),
                current: Version::parse("v0.1.0").unwrap(),
                feed: Feed {
                    url: "file:///no/such/feed.json".to_owned(),
                    protocols: "=file",
                    schemes: &["https://"],
                },
                latest: None,
                checked: None,
            };
            orders.send(Order::Check).unwrap();
            drop(orders);
            task.run(false).await;
        });
        let seen = seen.lock().unwrap();
        assert!(matches!(&seen[1], Status::CheckFailed { newer: None, .. }), "{seen:?}");
    }

    #[test]
    fn a_fresh_folder_is_made_for_each_update_and_old_ones_go() {
        let temp = tempfile::tempdir().unwrap();
        let one = fresh_dir(temp.path()).unwrap();
        let two = fresh_dir(temp.path()).unwrap();
        assert_ne!(one, two);
        assert!(one.file_name().unwrap().to_str().unwrap().starts_with(DIR_PREFIX));
        let other = temp.path().join("not-ours");
        std::fs::create_dir(&other).unwrap();
        remove_stale(temp.path());
        assert!(one.exists() && two.exists(), "today's are kept");
        assert!(other.exists());
    }
}
