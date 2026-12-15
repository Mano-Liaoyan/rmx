//! What the interface asks the app to do.

use std::fmt;
use std::sync::Arc;

use egui::Pos2;
use zeroize::Zeroize;

use crate::icons;
use crate::widgets::new_connection::ConnectionDraft;
use crate::widgets::settings::{SettingsDraft, SyncDraft};

/// Text the user typed that must not be printed: wiped on drop, redacted in `Debug`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Sensitive(String);

impl Sensitive {
    /// Takes `text`.
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The text. Do not store or log the result.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Hand the text over, leaving this empty.
    pub fn take(&mut self) -> String {
        std::mem::take(&mut self.0)
    }

    /// Whether nothing was typed.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for Sensitive {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for Sensitive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// A tab, in the app's numbering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

/// A node of the connection tree, in the app's numbering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(pub u64);

/// A pane, in the app's numbering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PaneId(pub u64);

/// One of the two columns of a file pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileSide {
    Local,
    Remote,
}

impl FileSide {
    /// Which of the pair this is, as an index.
    pub const fn index(self) -> usize {
        match self {
            FileSide::Local => 0,
            FileSide::Remote => 1,
        }
    }

    /// The column across from this one.
    pub const fn other(self) -> Self {
        match self {
            FileSide::Local => FileSide::Remote,
            FileSide::Remote => FileSide::Local,
        }
    }
}

/// What a file pane asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum FilesAction {
    /// Go into the directory or link `name` of the column.
    Open {
        side: FileSide,
        name: Arc<str>,
    },
    Up {
        side: FileSide,
    },
    /// Go to the directory the user typed.
    Goto {
        side: FileSide,
        path: String,
    },
    Refresh {
        side: FileSide,
    },
    /// Copy `names` of the column to the other one.
    Transfer {
        from: FileSide,
        names: Vec<Arc<str>>,
    },
    Cancel(u64),
    Retry(u64),
    ClearFinished,
    /// Make the folder `name` in the column.
    NewFolder {
        side: FileSide,
        name: String,
    },
    /// Call `from`, in the column, `to`.
    Rename {
        side: FileSide,
        from: Arc<str>,
        to: String,
    },
    /// Remove `names` from the column.
    Delete {
        side: FileSide,
        names: Vec<Arc<str>>,
    },
    /// Pick the policy at this index of [`CONFLICT_POLICIES`](crate::widgets::CONFLICT_POLICIES).
    Policy(usize),
    /// Compare the file `local` of the first column with the file `remote` of the second.
    Compare {
        local: Arc<str>,
        remote: Arc<str>,
    },
    /// Write this over the open file, unless it has changed since it was read.
    Save {
        text: String,
    },
    /// Write what was being saved over the open file, even though it has changed.
    SaveAnyway,
    /// Show how this differs from the open file as it was read.
    DiffEdits {
        text: String,
    },
    /// Go back from what is shown instead of the columns.
    CloseBody,
    /// Color this, what the open file now says.
    Highlight {
        text: String,
    },
}

/// The kinds of connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    Ssh,
    Sftp,
    Ftp,
    Vnc,
    Rdp,
    RustDesk,
    Telnet,
    Serial,
}

impl Protocol {
    /// Every protocol, in the order the new-connection dialog offers them.
    pub const ALL: [Protocol; 8] = [
        Protocol::Ssh,
        Protocol::Sftp,
        Protocol::Ftp,
        Protocol::Vnc,
        Protocol::Rdp,
        Protocol::RustDesk,
        Protocol::Telnet,
        Protocol::Serial,
    ];

    /// The display name.
    pub const fn label(self) -> &'static str {
        match self {
            Protocol::Ssh => "SSH",
            Protocol::Sftp => "SFTP",
            Protocol::Ftp => "FTP",
            Protocol::Vnc => "VNC",
            Protocol::Rdp => "RDP",
            Protocol::RustDesk => "RustDesk",
            Protocol::Telnet => "Telnet",
            Protocol::Serial => "Serial",
        }
    }

    /// The icon.
    pub const fn icon(self) -> char {
        match self {
            Protocol::Ssh => icons::SQUARE_TERMINAL,
            Protocol::Sftp => icons::FOLDER_SYNC,
            Protocol::Ftp => icons::HARD_DRIVE_UPLOAD,
            Protocol::Vnc => icons::MONITOR,
            Protocol::Rdp => icons::MONITOR_COG,
            Protocol::RustDesk => icons::RUSTDESK,
            Protocol::Telnet => icons::TERMINAL,
            Protocol::Serial => icons::CABLE,
        }
    }

    /// The usual port, or `None` for a local device.
    pub const fn default_port(self) -> Option<u16> {
        match self {
            Protocol::Ssh | Protocol::Sftp => Some(22),
            Protocol::Ftp => Some(21),
            Protocol::Vnc => Some(5900),
            Protocol::Rdp => Some(3389),
            // Only used to reach a peer by address; an ID goes through the rendezvous server.
            Protocol::RustDesk => Some(21118),
            Protocol::Telnet => Some(23),
            Protocol::Serial => None,
        }
    }
}

/// Something the interface asks the app to do.
/// The tools a pane's bar can have, each opening a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolMenu {
    /// How a remote desktop fills its pane.
    Scale,
    /// Key combinations to send a remote desktop, which this machine would keep for itself.
    SendKeys,
}

/// How a remote desktop fills its pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DesktopScale {
    /// The desktop is asked to take the size of the pane, whenever the pane changes.
    ResizeToPane,
    /// The whole desktop, as large as the pane allows, at whatever size it is.
    Fit,
    /// One remote pixel to one pixel here, scrolling what does not fit.
    Native,
}

impl DesktopScale {
    pub fn label(self) -> &'static str {
        match self {
            Self::ResizeToPane => "Resize to pane",
            Self::Fit => "Fit to pane",
            Self::Native => "1:1 actual size",
        }
    }

    pub fn glyph(self) -> char {
        match self {
            Self::ResizeToPane => icons::MONITOR_COG,
            Self::Fit => icons::MONITOR,
            Self::Native => icons::SQUARE,
        }
    }
}

/// A key combination a remote desktop can be sent from its bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCombo {
    CtrlAltDel,
    CtrlShiftEsc,
    AltTab,
    AltF4,
    /// The Windows key, or Super, on its own.
    Super,
    PrintScreen,
}

impl KeyCombo {
    /// Every combination, in the order the menu lists them.
    pub const ALL: [Self; 6] = [
        Self::CtrlAltDel,
        Self::CtrlShiftEsc,
        Self::AltTab,
        Self::AltF4,
        Self::Super,
        Self::PrintScreen,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CtrlAltDel => "Ctrl+Alt+Del",
            Self::CtrlShiftEsc => "Ctrl+Shift+Esc",
            Self::AltTab => "Alt+Tab",
            Self::AltF4 => "Alt+F4",
            Self::Super => "Windows key",
            Self::PrintScreen => "Print Screen",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiAction {
    WindowMinimize,
    WindowToggleMaximize,
    WindowClose,
    /// Start an interactive window move. After handing it to the compositor call
    /// [`Chrome::cancel_pointer`](crate::Chrome::cancel_pointer): egui never sees the release.
    WindowDrag,
    ToggleSidebar,
    TabActivate(TabId),
    TabClose(TabId),
    TabNew,
    /// Tab `id` was dropped so that it now belongs at index `to`.
    TabReorder {
        id: TabId,
        to: usize,
    },
    TabContextMenu {
        id: TabId,
        pos: Pos2,
    },
    /// Edit the name of tab `id` where it is shown.
    TabStartRename(TabId),
    /// Call tab `id` this, or again what its focused pane is called.
    TabRename {
        id: TabId,
        name: Option<String>,
    },
    /// Make each pane of tab `id` a tab of its own.
    TabUngroup(TabId),
    /// Tab `id` was dragged off the strip: follow it until the button is up.
    TabDragOut(TabId),
    /// Give tab `id` a window of its own.
    TabDetach(TabId),
    /// Move tab `id` to this other window.
    TabToWindow(TabId, u64),
    TreeSelect(NodeId),
    TreeOpen(NodeId),
    /// Connect to this node in a new pane beside the focused one, stacked when `down`.
    TreeOpenSplit {
        id: NodeId,
        down: bool,
    },
    /// Browse the files of this node.
    TreeOpenFiles(NodeId),
    /// Connect to every connection inside this folder, each in a tab of its own.
    TreeConnectAll(NodeId),
    /// Show a session to this node.
    TreeShow(NodeId),
    TreeReconnect(NodeId),
    TreeDisconnect(NodeId),
    TreeFolderToggled {
        id: NodeId,
        expanded: bool,
    },
    TreeContextMenu {
        id: NodeId,
        pos: Pos2,
    },
    /// Put this text on the clipboard.
    CopyText(String),
    /// Connect to what was typed, as `user@host:port`, without saving it.
    QuickConnect(String),
    /// The sidebar is being dragged to this width, in points.
    SidebarResize(f32),
    /// A panel was let go at a new size: remember it.
    PanelsChanged,
    /// Show the new-connection dialog.
    NewConnection,
    ConnectionCancel,
    ConnectionSubmit(Box<ConnectionDraft>),
    QuickOpenPick(u64),
    QuickOpenDismiss,
    /// Unlock with this password and optional key file, off the UI thread.
    VaultUnlock {
        password: Sensitive,
        key_file: String,
    },
    /// Create the first vault, off the UI thread.
    VaultCreate {
        password: Sensitive,
        key_file: String,
        /// The user has read that without a password nothing is encrypted, and agreed.
        plain_ok: bool,
    },
    /// Make a working copy of a vault that another device has synced.
    VaultJoin {
        password: Sensitive,
        key_file: String,
        sync: Box<SyncDraft>,
        /// As for [`VaultCreate`](Self::VaultCreate).
        plain_ok: bool,
    },
    /// Lock now.
    VaultLock,
    /// Show the vaults there are to switch to.
    VaultMenu(Pos2),
    /// Close this vault and go to the one at this path.
    VaultSwitch(String),
    /// Ask for the path of a vault: an existing one, or else one to make.
    VaultAskPath {
        create: bool,
    },
    /// Ask where this vault's file should go.
    VaultAskMove,
    /// Ask for the current master password and a new one.
    VaultAskPassword,
    HostKeyReject,
    HostKeyAcceptOnce,
    HostKeyAcceptAlways,
    /// Connect to, or edit, or copy, or forget a node of the tree.
    TreeEdit(NodeId),
    TreeDuplicate(NodeId),
    TreeDelete(NodeId),
    /// Add a folder, inside this one if any.
    TreeNewFolder(Option<NodeId>),
    TreeRenameFolder(NodeId),
    /// Set the login a folder hands down to the connections in it, or stop it doing so.
    TreeFolderLogin(NodeId),
    TreeClearFolderLogin(NodeId),
    /// The fields of the prompt dialog as answered.
    PromptSubmit(Vec<Sensitive>),
    PromptCancel,
    /// Give up on connecting this pane.
    PaneCancel(PaneId),
    /// End this pane's session, keeping the pane.
    PaneDisconnect(PaneId),
    PaneReconnect(PaneId),
    PaneClose(PaneId),
    /// Stop showing that output was lost.
    PaneDismissNotice(PaneId),
    OpenSettings,
    /// Switch between the light and the dark theme.
    ToggleTheme,
    SettingsSave(Box<SettingsDraft>),
    SettingsCancel,
    SyncNow,
    /// Look for a newer release now.
    UpdateCheck,
    /// Download the newer release, install it and restart.
    UpdateInstall,
    /// Save a snippet, as new when it has no number yet.
    SnippetSave {
        id: Option<u64>,
        name: String,
        body: String,
    },
    SnippetDelete(u64),
    /// Find out which serial ports this machine has, for the connection form.
    ListSerialPorts,
    /// Send a saved snippet to the focused terminal.
    SnippetSend(u64),
    /// Read the user's `~/.ssh/config` into the vault.
    ImportSshConfig,
    /// Ask for `.rdp` files to import.
    ImportRdpAsk,
    /// Ask for exports of MobaXterm, SecureCRT or Remote Desktop Manager to import.
    ImportExportsAsk,
    /// Create what the import preview lists, the rows ticked in `include`, in this group.
    ImportConfirm {
        group: String,
        include: Vec<bool>,
    },
    /// Ask where to write this RDP connection as an `.rdp` file.
    TreeExportRdp(NodeId),
    /// Show what the sidebar's add button offers, under this point.
    SidebarAddMenu(Pos2),
    PaneSplitRight(PaneId),
    PaneSplitDown(PaneId),
    /// The user took hold of a pane by its bar: follow the primary button until it is up.
    PaneDragStart(PaneId),
    PaneZoom(PaneId),
    /// Open the same session again, in a new tab.
    PaneDuplicate(PaneId),
    /// Open the connection form filled in from the unsaved connection of this pane, to save it.
    PaneSaveConnection(PaneId),
    /// Make this pane a tab of its own.
    PaneToTab(PaneId),
    /// Give this pane a window of its own.
    PaneToWindow(PaneId),
    PaneCopy(PaneId),
    PanePaste(PaneId),
    /// Start writing the pane's terminal output to a log file, or stop.
    PaneLog(PaneId),
    PaneMenu {
        id: PaneId,
        pos: Pos2,
    },
    /// A click in a pane that keeps its pointer for itself.
    PaneFocus(PaneId),
    /// Send Ctrl+Alt+Del to this pane's remote desktop.
    PaneCtrlAltDel(PaneId),
    /// Switch this pane between fitting its desktop and showing it 1:1.
    PaneToggleScale(PaneId),
    /// Open the menu of one of the tools in this pane's bar, under this point.
    PaneToolMenu {
        id: PaneId,
        menu: ToolMenu,
        pos: Pos2,
    },
    /// Show this pane's remote desktop this way.
    PaneScaleTo(PaneId, DesktopScale),
    /// Press and release these keys on this pane's remote desktop.
    PaneSendKeys(PaneId, KeyCombo),
    /// Browse the files of this SSH pane at its working directory.
    PaneOpenFiles(PaneId),
    /// Put this pane in the broadcast group, or take it out.
    PaneBroadcast(PaneId),
    Files(PaneId, FilesAction),
    /// The menu of a column of a file pane, of the row `name` or else its empty space.
    FilesMenu {
        pane: PaneId,
        side: FileSide,
        name: Option<Arc<str>>,
        pos: Pos2,
    },
    /// The menu of what to do about a file already at the destination.
    FilesPolicyMenu {
        pane: PaneId,
        pos: Pos2,
    },
    /// Ask what to call a new folder.
    FilesAskNewFolder(PaneId, FileSide),
    /// Ask what to call a file instead.
    FilesAskRename(PaneId, FileSide, Arc<str>),
    /// Ask whether to remove these.
    FilesAskDelete(PaneId, FileSide, Vec<Arc<str>>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::settings::SyncDraft;

    #[test]
    fn typed_secrets_do_not_appear_in_debug_output() {
        let action =
            UiAction::VaultUnlock { password: Sensitive::new("hunter2"), key_file: String::new() };
        assert!(!format!("{action:?}").contains("hunter2"));

        let mut draft = ConnectionDraft::new(Protocol::Ssh);
        draft.password = "hunter2".to_owned();
        assert!(!format!("{:?}", UiAction::ConnectionSubmit(Box::new(draft))).contains("hunter2"));

        let sync = SyncDraft { secret: "hunter2".to_owned(), ..SyncDraft::default() };
        assert!(!format!("{sync:?}").contains("hunter2"));
    }

    #[test]
    fn taking_a_secret_leaves_it_empty() {
        let mut secret = Sensitive::new("text");
        assert_eq!(secret.take(), "text");
        assert!(secret.is_empty());
    }
}
