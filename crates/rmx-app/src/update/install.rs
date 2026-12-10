//! What this copy of rmx is, which release file replaces it, and the helper script that does so
//! once rmx has quit.
//!
//! | Installed as | Release file | The helper |
//! |---|---|---|
//! | Windows Installer, in Program Files | `rmx-<v>-x64.msi` | runs the `.msi` with `msiexec` |
//! | A Windows `rmx.exe` anywhere else | `rmx-<v>-x64.exe` | swaps the `.exe` |
//! | A macOS `rmx.app` | `rmx-<v>-universal.dmg` | swaps the `.app` for the one in the image |
//! | A Linux binary outside `/usr` | `rmx-<v>-x86_64-linux` | replaces the binary |
//!
//! Anything else, such as a `.deb` or `.rpm` install whose files belong to the package manager,
//! has nothing here to install, and the release page is opened instead.
//!
//! Each helper waits for rmx's process to end, puts the new version in place, writes what it did
//! to `update.log` beside itself, and starts rmx again: the new version, or the old one if
//! anything failed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::release::Asset;

/// The system, for telling the kinds of install apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    Mac,
    Linux,
}

impl Os {
    /// The system this is built for, if releases are built for it.
    pub fn here() -> Option<Self> {
        if cfg!(all(windows, target_arch = "x86_64")) {
            Some(Self::Windows)
        } else if cfg!(target_os = "macos") {
            Some(Self::Mac)
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Self::Linux)
        } else {
            None
        }
    }
}

/// This copy of rmx, as what replaces it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Installed by the `.msi`, which a newer `.msi` upgrades in place.
    Msi { exe: PathBuf },
    /// An `rmx.exe` on its own.
    PortableExe { exe: PathBuf },
    /// The `rmx.app` bundle the binary is in.
    MacApp { bundle: PathBuf },
    /// A binary on its own.
    LinuxBinary { exe: PathBuf },
}

impl Target {
    /// What the running binary `exe` is. `program_files` is where the `.msi` installs to on
    /// Windows, `%ProgramFiles%`.
    pub fn classify(exe: &Path, os: Os, program_files: Option<&Path>) -> Option<Self> {
        match os {
            Os::Windows => {
                let installed = program_files
                    .is_some_and(|program_files| in_windows_folder(exe, program_files, "rmx"));
                let exe = exe.to_owned();
                Some(if installed { Self::Msi { exe } } else { Self::PortableExe { exe } })
            },
            Os::Mac => {
                // rmx.app/Contents/MacOS/rmx
                let macos = exe.parent()?;
                let contents = macos.parent()?;
                let bundle = contents.parent()?;
                let is_bundle = macos.file_name()? == "MacOS"
                    && contents.file_name()? == "Contents"
                    && bundle.extension().is_some_and(|extension| extension == "app");
                is_bundle.then(|| Self::MacApp { bundle: bundle.to_owned() })
            },
            // What is under /usr belongs to the package manager, which updates it.
            Os::Linux => {
                (!exe.starts_with("/usr")).then(|| Self::LinuxBinary { exe: exe.to_owned() })
            },
        }
    }

    /// The running copy of rmx.
    pub fn here() -> Result<Option<Self>, String> {
        let Some(os) = Os::here() else { return Ok(None) };
        let exe =
            std::env::current_exe().map_err(|err| format!("Could not tell where rmx is: {err}"))?;
        // Windows gives the path the program was started from; elsewhere it may be a link.
        // Windows would also make a mapped drive a `\\?\UNC\...` path, which batch files read
        // poorly.
        let exe = if cfg!(windows) { exe } else { std::fs::canonicalize(&exe).unwrap_or(exe) };
        let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
        Ok(Self::classify(&exe, os, program_files.as_deref()))
    }

    /// How the release file for this kind of install ends: `rmx-<version>` and this.
    pub fn suffix(&self) -> &'static str {
        match self {
            Self::Msi { .. } => "-x64.msi",
            Self::PortableExe { .. } => "-x64.exe",
            Self::MacApp { .. } => "-universal.dmg",
            Self::LinuxBinary { .. } => "-x86_64-linux",
        }
    }

    /// The release file that installs over this.
    pub fn pick<'a>(&self, assets: &'a [Asset]) -> Option<&'a Asset> {
        let suffix = self.suffix();
        assets.iter().find(|asset| asset.name.starts_with("rmx-") && asset.name.ends_with(suffix))
    }

    /// What is replaced and started again: the `.exe`, the binary, or the `.app`.
    pub fn path(&self) -> &Path {
        match self {
            Self::Msi { exe } | Self::PortableExe { exe } | Self::LinuxBinary { exe } => exe,
            Self::MacApp { bundle } => bundle,
        }
    }

    /// The directory the helper writes in, which rmx must be able to write in too. None for
    /// the `.msi`, which Windows Installer elevates for.
    pub fn swapped_in(&self) -> Option<&Path> {
        match self {
            Self::Msi { .. } => None,
            _ => self.path().parent(),
        }
    }

    /// The helper's file name and contents.
    pub fn helper(&self) -> (&'static str, &'static str) {
        match self {
            Self::Msi { .. } => ("update.cmd", MSI_HELPER),
            Self::PortableExe { .. } => ("update.cmd", EXE_HELPER),
            Self::MacApp { .. } => ("update.sh", MAC_HELPER),
            Self::LinuxBinary { .. } => ("update.sh", LINUX_HELPER),
        }
    }

    /// Start the helper at `script`, which waits for process `pid` to end before it puts
    /// `download` in place. It outlives rmx.
    pub fn start_helper(&self, script: &Path, pid: u32, download: &Path) -> Result<(), String> {
        let mut command = self.helper_command(script, pid, download);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        detach(&mut command);
        command.spawn().map(drop).map_err(|err| format!("Could not start the installer: {err}"))
    }

    /// How the helper is run: as a batch file on Windows, through `sh` elsewhere.
    pub fn helper_command(&self, script: &Path, pid: u32, download: &Path) -> Command {
        let mut command = match self {
            // The standard library runs a `.cmd` through `cmd.exe`, quoting the arguments for it.
            Self::Msi { .. } | Self::PortableExe { .. } => Command::new(script),
            Self::MacApp { .. } | Self::LinuxBinary { .. } => {
                let mut command = Command::new("/bin/sh");
                command.arg(script);
                command
            },
        };
        command.arg(pid.to_string()).arg(self.path()).arg(download);
        command
    }
}

/// Whether two Windows paths name the same directory, which they do whatever their case.
/// Whether the Windows path `exe` is a file in the folder `name` of `parent`, whatever the case
/// of either. Read as text, so that it reads the same on any system.
fn in_windows_folder(exe: &Path, parent: &Path, name: &str) -> bool {
    let spell = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    let exe = spell(exe);
    let folder = format!("{}\\{}", spell(parent).trim_end_matches('\\'), name.to_lowercase());
    exe.rsplit_once('\\').is_some_and(|(dir, file)| dir == folder && !file.is_empty())
}

/// No console window for the helper on Windows, and on Unix a process group of its own, so that
/// what ends rmx's does not end it.
#[cfg(windows)]
pub fn detach(command: &mut Command) {
    no_window(command);
}

#[cfg(unix)]
pub fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(not(any(windows, unix)))]
pub fn detach(_command: &mut Command) {}

/// Run a console program without opening a console window: rmx has none of its own to lend it.
#[cfg(windows)]
pub fn no_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn no_window(_command: &mut Command) {}

/// Whether rmx can write in `dir`, found by writing there.
pub fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".rmx-update-{}", std::process::id()));
    let made = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).is_ok();
    if made {
        let _ = std::fs::remove_file(&probe);
    }
    made
}

/// Waiting for rmx, in steps of a second: how many steps before the helper gives up, leaving
/// rmx as it is. The helpers count in batch and shell arithmetic, so it is written out in them.
#[cfg(test)]
const WAIT_STEPS: u32 = 120;

// Batch files are read in the console's code page, so these stay ASCII, and every path comes as
// an argument, which Windows passes as Unicode. Blocks in parentheses are avoided: a path with a
// parenthesis in it, such as "Program Files (x86)", would end one early.

/// Runs the new `.msi`, which upgrades the installed rmx and asks for elevation as it does.
const MSI_HELPER: &str = r#"@echo off
rem Written by rmx to install an update once rmx has quit.
rem Arguments: the process to wait for, the rmx.exe to start again, and the .msi.
setlocal
set "PID=%~1"
set "EXE=%~2"
set "NEW=%~3"
set "LOG=%~dp0update.log"
echo waiting for process %PID% > "%LOG%"
set /a tries=0
:wait
tasklist /fi "PID eq %PID%" /nh 2>nul | find " %PID% " >nul
if errorlevel 1 goto gone
set /a tries+=1
if %tries% geq 120 goto stuck
ping -n 2 127.0.0.1 >nul
goto wait
:gone
echo installing %NEW% >> "%LOG%"
start "" /wait msiexec.exe /i "%NEW%" /passive /norestart
echo msiexec finished with %errorlevel% >> "%LOG%"
del /f /q "%NEW%" >nul 2>&1
:launch
echo starting %EXE% >> "%LOG%"
start "" "%EXE%"
exit /b 0
:stuck
echo process %PID% did not end >> "%LOG%"
exit /b 1
"#;

/// Swaps the new `rmx.exe` in. Windows keeps the old one locked for a few seconds after its
/// process ends, so deleting it is tried until it goes.
const EXE_HELPER: &str = r#"@echo off
rem Written by rmx to install an update once rmx has quit.
rem Arguments: the process to wait for, the rmx.exe to replace, and the new one.
setlocal
set "PID=%~1"
set "OLD=%~2"
set "NEW=%~3"
set "LOG=%~dp0update.log"
echo waiting for process %PID% > "%LOG%"
set /a tries=0
:wait
tasklist /fi "PID eq %PID%" /nh 2>nul | find " %PID% " >nul
if errorlevel 1 goto gone
set /a tries+=1
if %tries% geq 120 goto stuck
ping -n 2 127.0.0.1 >nul
goto wait
:gone
rem Beside the old one first, so that what follows is a rename on the same disk.
copy /y "%NEW%" "%OLD%.new" >nul
if errorlevel 1 goto failed
set /a tries=0
:delete
del /f /q "%OLD%" >nul 2>&1
if not exist "%OLD%" goto swap
set /a tries+=1
if %tries% geq 60 goto locked
ping -n 2 127.0.0.1 >nul
goto delete
:swap
move /y "%OLD%.new" "%OLD%" >nul
if errorlevel 1 goto failed
del /f /q "%NEW%" >nul 2>&1
echo installed after %tries% tries >> "%LOG%"
goto launch
:locked
del /f /q "%OLD%.new" >nul 2>&1
echo %OLD% stayed locked >> "%LOG%"
goto launch
:failed
echo could not put %NEW% in place of %OLD% >> "%LOG%"
:launch
echo starting %OLD% >> "%LOG%"
start "" "%OLD%"
exit /b 0
:stuck
echo process %PID% did not end >> "%LOG%"
exit /b 1
"#;

/// Swaps the `rmx.app` from the new disk image in, keeping the old one until the new one is in
/// place.
const MAC_HELPER: &str = r#"#!/bin/sh
# Written by rmx to install an update once rmx has quit.
# Arguments: the process to wait for, the rmx.app to replace, and the .dmg.
pid=$1 app=$2 new=$3
log="$(dirname "$0")/update.log"
echo "waiting for process $pid" > "$log"
tries=0
while kill -0 "$pid" 2>/dev/null && [ "$tries" -lt 120 ]; do
    tries=$((tries + 1))
    sleep 1
done
if kill -0 "$pid" 2>/dev/null; then
    echo "process $pid did not end" >> "$log"
    exit 1
fi
mount=$(mktemp -d "${TMPDIR:-/tmp}/rmx-update.XXXXXX")
if hdiutil attach -nobrowse -readonly -noautoopen -mountpoint "$mount" "$new" >> "$log" 2>&1; then
    rm -rf "$app.new" "$app.old"
    if ditto "$mount/rmx.app" "$app.new" && mv "$app" "$app.old"; then
        if mv "$app.new" "$app"; then
            rm -rf "$app.old"
            rm -f "$new"
            echo installed >> "$log"
        else
            mv "$app.old" "$app"
            echo "could not put the new rmx.app in place" >> "$log"
        fi
    else
        rm -rf "$app.new"
        echo "could not copy rmx.app out of $new" >> "$log"
    fi
    hdiutil detach "$mount" -quiet
else
    echo "could not open $new" >> "$log"
fi
rmdir "$mount" 2>/dev/null
echo "starting $app" >> "$log"
open "$app"
"#;

/// Replaces the binary. A rename on the same file system, so it is never half written.
const LINUX_HELPER: &str = r#"#!/bin/sh
# Written by rmx to install an update once rmx has quit.
# Arguments: the process to wait for, the binary to replace, and the new one.
pid=$1 old=$2 new=$3
log="$(dirname "$0")/update.log"
echo "waiting for process $pid" > "$log"
tries=0
while kill -0 "$pid" 2>/dev/null && [ "$tries" -lt 120 ]; do
    tries=$((tries + 1))
    sleep 1
done
if kill -0 "$pid" 2>/dev/null; then
    echo "process $pid did not end" >> "$log"
    exit 1
fi
if cp "$new" "$old.new" && chmod 755 "$old.new" && mv -f "$old.new" "$old"; then
    rm -f "$new"
    echo installed >> "$log"
else
    rm -f "$old.new"
    echo "could not put $new in place of $old" >> "$log"
fi
echo "starting $old" >> "$log"
nohup "$old" > /dev/null 2>&1 &
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> Asset {
        Asset { name: name.to_owned(), url: format!("https://h/{name}"), size: 1 }
    }

    fn release_files() -> Vec<Asset> {
        [
            "SHA256SUMS",
            "rmx-0.2.0-1.x86_64.rpm",
            "rmx_0.2.0-1_amd64.deb",
            "rmx-0.2.0-universal.dmg",
            "rmx-0.2.0-x64.msi",
            "rmx-0.2.0-x64.exe",
            "rmx-0.2.0-x86_64-linux",
        ]
        .into_iter()
        .map(asset)
        .collect()
    }

    #[test]
    fn an_exe_in_program_files_came_from_the_msi_and_any_other_stands_alone() {
        let program_files = Path::new(r"C:\Program Files");
        let classify =
            |exe: &str| Target::classify(Path::new(exe), Os::Windows, Some(program_files));
        assert!(matches!(classify(r"C:\Program Files\rmx\rmx.exe"), Some(Target::Msi { .. })));
        assert!(
            matches!(classify(r"c:\PROGRAM FILES\RMX\rmx.exe"), Some(Target::Msi { .. })),
            "Windows paths are the same whatever their case"
        );
        assert!(matches!(classify(r"C:\tools\rmx\rmx.exe"), Some(Target::PortableExe { .. })));
        assert!(matches!(
            classify(r"C:\Program Files\rmx\old\rmx.exe"),
            Some(Target::PortableExe { .. })
        ));
        let unknown = Target::classify(Path::new(r"C:\rmx\rmx.exe"), Os::Windows, None);
        assert!(matches!(unknown, Some(Target::PortableExe { .. })));
    }

    #[test]
    fn a_mac_binary_is_replaced_with_its_whole_app() {
        let target =
            Target::classify(Path::new("/Applications/rmx.app/Contents/MacOS/rmx"), Os::Mac, None);
        assert_eq!(target, Some(Target::MacApp { bundle: PathBuf::from("/Applications/rmx.app") }));
        let loose = Target::classify(Path::new("/Users/me/rmx/target/release/rmx"), Os::Mac, None);
        assert_eq!(loose, None, "outside an app there is nothing the .dmg replaces");
    }

    #[test]
    fn a_linux_binary_from_a_package_is_left_to_the_package_manager() {
        assert_eq!(Target::classify(Path::new("/usr/bin/rmx"), Os::Linux, None), None);
        assert_eq!(
            Target::classify(Path::new("/home/me/.local/bin/rmx"), Os::Linux, None),
            Some(Target::LinuxBinary { exe: PathBuf::from("/home/me/.local/bin/rmx") })
        );
    }

    #[test]
    fn each_kind_of_install_takes_its_own_release_file() {
        let files = release_files();
        let exe = PathBuf::from("x");
        let cases = [
            (Target::Msi { exe: exe.clone() }, "rmx-0.2.0-x64.msi"),
            (Target::PortableExe { exe: exe.clone() }, "rmx-0.2.0-x64.exe"),
            (Target::MacApp { bundle: exe.clone() }, "rmx-0.2.0-universal.dmg"),
            (Target::LinuxBinary { exe }, "rmx-0.2.0-x86_64-linux"),
        ];
        for (target, name) in cases {
            assert_eq!(target.pick(&files).map(|asset| asset.name.as_str()), Some(name));
        }
    }

    #[test]
    fn a_release_without_the_file_has_nothing_to_install() {
        // As releases before the portable files were added.
        let files: Vec<Asset> =
            release_files().into_iter().filter(|asset| !asset.name.ends_with(".exe")).collect();
        assert_eq!(Target::PortableExe { exe: PathBuf::from("x") }.pick(&files), None);
        assert_eq!(Target::LinuxBinary { exe: PathBuf::from("x") }.pick(&[asset("rmx.tar")]), None);
    }

    #[test]
    fn the_msi_needs_no_writable_directory_and_the_swaps_do() {
        let exe = PathBuf::from(r"C:\Program Files\rmx\rmx.exe");
        assert_eq!(Target::Msi { exe: exe.clone() }.swapped_in(), None);
        let tools = PathBuf::from("/opt/tools/rmx");
        assert_eq!(
            Target::LinuxBinary { exe: tools.clone() }.swapped_in(),
            Some(Path::new("/opt/tools"))
        );
        assert_eq!(
            Target::MacApp { bundle: PathBuf::from("/Applications/rmx.app") }.swapped_in(),
            Some(Path::new("/Applications"))
        );
    }

    #[test]
    fn the_helper_is_told_the_process_what_to_replace_and_with_what() {
        let target = Target::LinuxBinary { exe: PathBuf::from("/opt/rmx") };
        let command =
            target.helper_command(Path::new("/tmp/u/update.sh"), 42, Path::new("/tmp/u/new"));
        assert_eq!(command.get_program(), "/bin/sh");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["/tmp/u/update.sh", "42", "/opt/rmx", "/tmp/u/new"]);

        let target = Target::PortableExe { exe: PathBuf::from(r"C:\rmx\rmx.exe") };
        let command =
            target.helper_command(Path::new(r"C:\t\update.cmd"), 7, Path::new(r"C:\t\new.exe"));
        assert_eq!(command.get_program(), r"C:\t\update.cmd");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["7", r"C:\rmx\rmx.exe", r"C:\t\new.exe"]);
    }

    #[test]
    fn the_batch_helpers_are_ascii_and_never_open_a_block() {
        for (name, text) in [("msi", MSI_HELPER), ("exe", EXE_HELPER)] {
            assert!(text.is_ascii(), "{name}: the console code page reads it");
            for line in text.lines() {
                assert!(!line.trim_end().ends_with('('), "{name}: {line}");
            }
            // `timeout` needs a console to read from, and the helper runs without one.
            assert!(!text.contains("timeout"), "{name}");
            assert!(text.contains(&format!("geq {WAIT_STEPS}")), "{name}");
            assert!(text.contains(r#"start "" "%"#), "{name} starts rmx again");
        }
        assert!(EXE_HELPER.contains(":delete") && EXE_HELPER.contains("goto delete"));
    }

    #[test]
    fn the_shell_helpers_wait_then_start_rmx_again() {
        for (name, text) in [("mac", MAC_HELPER), ("linux", LINUX_HELPER)] {
            assert!(text.starts_with("#!/bin/sh\n"), "{name}");
            assert!(text.contains("kill -0 \"$pid\""), "{name}");
            assert!(text.contains(&format!("-lt {WAIT_STEPS}")), "{name}");
        }
        assert!(MAC_HELPER.trim_end().ends_with("open \"$app\""));
        assert!(LINUX_HELPER.contains("nohup \"$old\""));
    }

    #[test]
    fn a_directory_is_writable_when_a_file_can_be_made_in_it() {
        let dir = tempfile::tempdir().unwrap();
        assert!(writable(dir.path()));
        assert!(!writable(&dir.path().join("missing")));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "the probe is cleaned up");
    }

    /// The Linux helper, run for real against a process that has already ended.
    #[cfg(unix)]
    #[test]
    fn the_linux_helper_replaces_the_binary_and_starts_it() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("rmx");
        let marker = dir.path().join("started");
        std::fs::write(&old, "#!/bin/sh\necho old > started\n").unwrap();
        let new = dir.path().join("download");
        std::fs::write(&new, format!("#!/bin/sh\necho new > '{}'\n", marker.display())).unwrap();
        let script = dir.path().join("update.sh");
        std::fs::write(&script, LINUX_HELPER).unwrap();
        let target = Target::LinuxBinary { exe: old.clone() };
        // A process that is already over, so there is nothing to wait for.
        let mut gone = Command::new("true").spawn().unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        let status = target.helper_command(&script, pid, &new).status().unwrap();
        assert!(status.success());
        for _ in 0..50 {
            if marker.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "new");
        assert!(!new.exists(), "the download is used up");
        let log = std::fs::read_to_string(dir.path().join("update.log")).unwrap();
        assert!(log.contains("installed"), "{log}");
    }
}
