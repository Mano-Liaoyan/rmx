//! Importing `.rdp` files and the exports of other connection managers: asking for them or
//! taking them dropped on a window, reading them off the main thread, and the preview of what
//! they make before anything is saved.

use std::path::PathBuf;

use rmx_ui::widgets::{ImportPreviewState, ImportProblem, ImportRow};

use super::*;
use crate::managers::{self, ReadExport};
use crate::rdp_file::{self, ImportedFile};

/// The folder imported files go in unless the preview says otherwise.
const IMPORT_GROUP: &str = "RDP files";
/// The add menu's row for the exports of other connection managers.
pub(super) const EXPORTS_ROW: &str = "Import from another app\u{2026}";

impl At<'_> {
    /// Ask which files to import: one, a folder of them, or several separated by `;`.
    pub(super) fn ask_rdp_files(&mut self) {
        let home = std::env::home_dir().map_or(String::new(), |home| home.display().to_string());
        let field = PromptField { label: String::new(), secret: false, value: format!("{home}/") };
        let mut state = PromptState::new(
            "Import .rdp files",
            "A file, or a folder of them. Separate several with ;",
            vec![field],
        );
        state.submit = "Read".to_owned();
        self.ask_here(state, Reply::ImportPaths);
    }

    /// Read these files and folders off the main thread; the preview follows.
    pub(super) fn read_rdp_files(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let proxy = self.core.proxy.clone();
        self.core.runtime.spawn_blocking(move || {
            let files = rdp_file::read_paths(&paths);
            let _ = proxy.send_event(AppEvent::RdpFiles(files));
        });
    }

    /// Show what the files read make, adding to the preview if one is up already, as each file
    /// dropped at once arrives on its own.
    pub(super) fn preview_rdp_files(&mut self, files: Vec<ImportedFile>) {
        let mut found = Found::default();
        for file in files {
            match file.result {
                Ok(import) => {
                    found.rows.push(import_row(&import.draft, import.notes, &[]));
                    found.drafts.push(import.draft);
                },
                Err(reason) => found.problems.push(ImportProblem { source: file.source, reason }),
            }
        }
        self.preview("Import .rdp files", IMPORT_GROUP, found);
    }

    /// Ask which exports of other connection managers to import.
    pub(super) fn ask_exports(&mut self) {
        let home = std::env::home_dir().map_or(String::new(), |home| home.display().to_string());
        let field = PromptField { label: String::new(), secret: false, value: format!("{home}/") };
        let mut state = PromptState::new(
            "Import from another app",
            "A MobaXterm .mxtsessions or MobaXterm.ini, a SecureCRT session, Sessions folder or \
             XML export, or a Remote Desktop Manager .rdm or .json export. Separate several \
             with ;",
            vec![field],
        );
        state.submit = "Read".to_owned();
        self.ask_here(state, Reply::ExportPaths);
    }

    /// Read these exports off the main thread; the preview follows.
    pub(super) fn read_exports(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let proxy = self.core.proxy.clone();
        self.core.runtime.spawn_blocking(move || {
            let read = managers::read_paths(&paths);
            let _ = proxy.send_event(AppEvent::Exports(read));
        });
    }

    /// Show what the exports read make, in a folder named for the app they are from.
    pub(super) fn preview_exports(&mut self, read: Vec<ReadExport>) {
        let mut found = Found::default();
        let mut app = None;
        for file in read {
            let export = match file.result {
                Ok(export) => export,
                Err(reason) => {
                    found.problems.push(ImportProblem { source: file.source, reason });
                    continue;
                },
            };
            app.get_or_insert(export.app);
            for session in export.sessions {
                found.rows.push(import_row(&session.draft, session.notes, &export.logins));
                found.drafts.push(session.draft);
            }
            for (name, reason) in export.skipped {
                let source = format!("{}: {name}", file.source);
                found.problems.push(ImportProblem { source, reason });
            }
            found.logins.extend(export.logins);
        }
        let group = app.map_or("Imported", managers::App::name);
        self.preview("Import from another app", group, found);
    }

    /// Show the preview of what an import makes, or add to the one up already.
    fn preview(&mut self, title: &str, group: &str, found: Found) {
        // Locked in the meantime: there is nowhere to save them.
        if self.core.ui.locked() {
            return;
        }
        let Found { rows, drafts, logins, problems } = found;
        if let (Some((Reply::Import(pending, pending_logins), _)), Some(Asking::Import(state))) =
            (&mut self.core.answer, &mut self.core.ui.asking)
        {
            pending.extend(drafts);
            state.rows.extend(rows);
            state.problems.extend(problems);
            state.logins.extend(logins.iter().cloned());
            pending_logins.extend(logins);
            self.core.broadcast = true;
            return;
        }
        if self.core.answer.is_some() {
            let note = "Answer the open question first, then import the files again";
            self.core.ui.status_note = Some((note.to_owned(), true));
            self.core.broadcast = true;
            return;
        }
        let mut state = ImportPreviewState::new(title, group);
        state.rows = rows;
        state.problems = problems;
        state.logins.clone_from(&logins);
        self.core.ui.asking = Some(Asking::Import(state));
        self.core.ui.asking_window = self.win.key;
        self.core.answer = Some((Reply::Import(drafts, logins), None));
        self.core.broadcast = true;
    }

    /// Save what the preview has ticked, in `group`.
    pub(super) fn confirm_import(&mut self, group: &str, include: &[bool]) {
        if !matches!(self.core.answer, Some((Reply::Import(..), _))) {
            return;
        }
        let Some((Reply::Import(drafts, logins), _)) = self.core.answer.take() else { return };
        self.core.ui.asking = None;
        let (drafts, logins) = placed(group, drafts, logins, include);
        if !drafts.is_empty() {
            self.core.vault.send(Request::ImportConnections { drafts, logins });
        }
        self.core.broadcast = true;
        self.next_prompt();
    }

    /// Ask where to write the RDP connection `node` as an `.rdp` file.
    pub(super) fn ask_export_rdp(&mut self, node: u64) {
        let Some(info) = self.core.ui.nodes.get(&node) else { return };
        let home = std::env::home_dir().map_or(String::new(), |home| home.display().to_string());
        let name = info.name.replace(['/', '\\'], "-");
        let value = format!("{home}/{name}.rdp");
        let field = PromptField { label: String::new(), secret: false, value };
        let mut state = PromptState::new(
            "Export as .rdp",
            "Everything but the password, which stays in the vault.",
            vec![field],
        );
        state.submit = "Export".to_owned();
        self.ask_here(state, Reply::ExportRdp(node));
    }
}

/// What files read make, for the preview.
#[derive(Default)]
struct Found {
    rows: Vec<ImportRow>,
    drafts: Vec<ConnectionDraft>,
    logins: Vec<ImportLogin>,
    problems: Vec<ImportProblem>,
}

/// The connections ticked in `include`, and the logins of the folders they are in, put in the
/// folder `group`: the folders of their source go inside it.
fn placed(
    group: &str,
    drafts: Vec<ConnectionDraft>,
    logins: Vec<ImportLogin>,
    include: &[bool],
) -> (Vec<ConnectionDraft>, Vec<ImportLogin>) {
    let inside = |within: &str| {
        let (group, within) = (group.trim(), within.trim());
        match (group.is_empty(), within.is_empty()) {
            (_, true) => group.to_owned(),
            (true, false) => within.to_owned(),
            (false, false) => format!("{group}/{within}"),
        }
    };
    let drafts: Vec<ConnectionDraft> = drafts
        .into_iter()
        .zip(include)
        .filter(|&(_, &include)| include)
        .map(|(mut draft, _)| {
            draft.group = inside(&draft.group);
            draft
        })
        .collect();
    let logins = logins
        .into_iter()
        .map(|mut login| {
            login.group = inside(&login.group);
            login
        })
        // A folder none of the connections ticked are in is not made for its login alone.
        .filter(|login| drafts.iter().any(|draft| managers::within(&draft.group, &login.group)))
        .collect();
    (drafts, logins)
}

/// The paths typed into the question, `;` between them, a leading `~` the home directory.
pub(super) fn typed_paths(text: &str) -> Vec<PathBuf> {
    text.split(';')
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(|path| match path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                let home = std::env::home_dir().unwrap_or_default();
                home.join(rest.trim_start_matches(['/', '\\']))
            },
            _ => PathBuf::from(path),
        })
        .collect()
}

/// How a connection about to be made shows in the preview: where it connects to, as whom, and
/// in which of its source's folders. One taking a login of `logins` says whose.
fn import_row(draft: &ConnectionDraft, notes: Vec<String>, logins: &[ImportLogin]) -> ImportRow {
    let who = |domain: &str, user: &str| match (domain, user) {
        (_, "") => String::new(),
        ("", user) => format!(" as {user}"),
        (domain, user) => format!(" as {domain}\\{user}"),
    };
    let inherited = managers::nearest_login(logins, &draft.group)
        .filter(|_| draft.inherit && draft.username.is_empty());
    let user = match inherited {
        Some(login) => {
            format!("{}, the login of {}", who(&draft.domain, &login.username), login.group)
        },
        None => who(&draft.domain, &draft.username),
    };
    let host =
        if draft.host.contains(':') { format!("[{}]", draft.host) } else { draft.host.clone() };
    let group =
        if draft.group.is_empty() { String::new() } else { format!(", in {}", draft.group) };
    ImportRow {
        name: draft.name.clone(),
        protocol: draft.protocol,
        detail: format!("{host}:{}{user}{group}", draft.port),
        notes,
        include: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_paths_split_at_semicolons() {
        let home = std::env::home_dir().unwrap_or_default();
        assert_eq!(
            typed_paths(" /a/b.rdp ; ~/c.rdp;;~"),
            [PathBuf::from("/a/b.rdp"), home.join("c.rdp"), home.join("")]
        );
        assert!(typed_paths("  ").is_empty());
    }

    #[test]
    fn a_row_says_who_connects_where() {
        let mut draft = ConnectionDraft::new(Protocol::Rdp);
        draft.name = "web".into();
        draft.host = "fd00::1".into();
        draft.port = "3390".into();
        draft.username = "alice".into();
        draft.domain = "CORP".into();
        let row = import_row(&draft, vec!["note".into()], &[]);
        assert_eq!(row.detail, "[fd00::1]:3390 as CORP\\alice");
        draft.domain.clear();
        draft.username = "bob@corp.example".into();
        assert_eq!(
            import_row(&draft, Vec::new(), &[]).detail,
            "[fd00::1]:3390 as bob@corp.example"
        );
        draft.username.clear();
        assert_eq!(import_row(&draft, Vec::new(), &[]).detail, "[fd00::1]:3390");
        assert_eq!(row.notes, ["note"]);
        assert!(row.include);
    }

    fn login(group: &str, username: &str) -> ImportLogin {
        ImportLogin { group: group.into(), username: username.into(), domain: String::new() }
    }

    #[test]
    fn a_row_says_its_folder_and_whose_login_it_takes() {
        let mut draft = ConnectionDraft::new(Protocol::Rdp);
        draft.host = "dc01".into();
        draft.port = "3389".into();
        draft.group = "Customers/Contoso".into();
        draft.domain = "CONTOSO".into();
        let logins = [login("Customers", "operator"), login("Customers/Contoso", "admin")];
        assert_eq!(
            import_row(&draft, Vec::new(), &logins).detail,
            "dc01:3389 as CONTOSO\\admin, the login of Customers/Contoso, in Customers/Contoso"
        );
        draft.username = "own".into();
        draft.inherit = false;
        assert_eq!(
            import_row(&draft, Vec::new(), &logins).detail,
            "dc01:3389 as CONTOSO\\own, in Customers/Contoso"
        );
    }

    #[test]
    fn what_is_ticked_goes_inside_the_folder_named_with_its_folders_logins() {
        let draft = |name: &str, group: &str| {
            let mut draft = ConnectionDraft::new(Protocol::Ssh);
            draft.name = name.into();
            draft.group = group.into();
            draft
        };
        let drafts = vec![draft("a", "Lab/Linux"), draft("b", ""), draft("c", "Office")];
        let logins = vec![login("Lab", "labadmin"), login("Office", "clerk")];

        let (placed_drafts, placed_logins) =
            placed(" RDM ", drafts.clone(), logins.clone(), &[true, true, false]);
        let groups: Vec<&str> = placed_drafts.iter().map(|d| d.group.as_str()).collect();
        assert_eq!(groups, ["RDM/Lab/Linux", "RDM"]);
        // Office has nothing ticked in it, so its login makes no folder.
        assert_eq!(placed_logins, [login("RDM/Lab", "labadmin")]);

        let (placed_drafts, placed_logins) = placed("", drafts, logins, &[true, false, true]);
        let groups: Vec<&str> = placed_drafts.iter().map(|d| d.group.as_str()).collect();
        assert_eq!(groups, ["Lab/Linux", "Office"]);
        assert_eq!(placed_logins.len(), 2);
    }
}
