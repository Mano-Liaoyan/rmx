//! The network, through the system's `curl`: Windows 10 and later, macOS and every Linux desktop
//! have one, and it brings the system's certificates and proxy settings with it.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::install::no_window;

/// How long a check may take, in seconds.
const CHECK_TIMEOUT: &str = "60";
/// A download slower than this many bytes a second for [`STALLED`] seconds is given up on.
const MIN_SPEED: &str = "1024";
const STALLED: &str = "60";

/// The `curl` to run: on Windows the one Windows ships, which nothing on the `PATH` can stand in
/// for.
pub(super) fn program() -> PathBuf {
    if cfg!(windows)
        && let Some(root) = std::env::var_os("SystemRoot")
    {
        let system = Path::new(&root).join("System32").join("curl.exe");
        if system.is_file() {
            return system;
        }
    }
    PathBuf::from("curl")
}

/// `curl` with what every request shares. `protocols` is the list `--proto` takes.
fn curl(protocols: &str) -> Command {
    let mut command = Command::new(program());
    command
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--proto", protocols, "--proto-redir", "=https"])
        .args(["--connect-timeout", "20", "--user-agent", "rmx-updater"])
        .stdin(Stdio::null());
    no_window(&mut command);
    command
}

/// What `curl` said went wrong, or how it ended.
fn failure(stderr: &[u8], status: std::process::ExitStatus) -> String {
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim().trim_start_matches("curl: ");
    if text.is_empty() { format!("curl ended with {status}") } else { text.to_owned() }
}

/// The body at `url`.
pub fn fetch(url: &str, protocols: &str) -> Result<String, String> {
    let output = curl(protocols)
        .args(["--max-time", CHECK_TIMEOUT])
        .args(["--header", "Accept: application/vnd.github+json"])
        .args(["--header", "X-GitHub-Api-Version: 2022-11-28"])
        .arg(url)
        .output()
        .map_err(|err| format!("Could not run curl: {err}"))?;
    if !output.status.success() {
        return Err(failure(&output.stderr, output.status));
    }
    String::from_utf8(output.stdout).map_err(|_| "The release feed is not UTF-8".to_owned())
}

/// Download `url` to `to`, which it creates. The file comes through `curl`'s output rather than
/// a path handed to it, which an older `curl` on Windows reads in the wrong code page.
pub fn download(url: &str, to: &Path, protocols: &str) -> Result<u64, String> {
    let mut child = curl(protocols)
        .args(["--speed-limit", MIN_SPEED, "--speed-time", STALLED])
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Could not run curl: {err}"))?;
    let mut file = std::fs::File::create_new(to)
        .map_err(|err| format!("Could not write {}: {err}", to.display()))?;
    let copied = child.stdout.take().map(|mut out| std::io::copy(&mut out, &mut file));
    let mut stderr = Vec::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_end(&mut stderr);
    }
    let status = child.wait().map_err(|err| format!("curl: {err}"))?;
    if !status.success() {
        return Err(failure(&stderr, status));
    }
    let bytes = match copied {
        Some(Ok(bytes)) => bytes,
        Some(Err(err)) => return Err(format!("Could not write {}: {err}", to.display())),
        None => 0,
    };
    file.sync_all().map_err(|err| format!("Could not write {}: {err}", to.display()))?;
    Ok(bytes)
}

/// Open `url`, an `https://` page, in the user's browser.
pub fn open_page(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("The release has no page to open".to_owned());
    }
    let mut command = if cfg!(windows) {
        let mut command = Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else {
        Command::new("xdg-open")
    };
    command.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    no_window(&mut command);
    // Reaped on a thread of its own: `xdg-open` waits for nothing, but may take a moment.
    let mut child = command.spawn().map_err(|err| format!("Could not open {url}: {err}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
