//! The updater's news, and asking before restarting into an update. See [`crate::update`].

use super::*;
use crate::closing;
use crate::update::Status;

impl Running {
    /// The updater has moved on.
    pub(super) fn update_status(&mut self, status: Status) {
        if matches!(status, Status::Restarting(_)) {
            self.core.restart = true;
        }
        self.core.ui.update.set(status);
        self.core.broadcast = true;
    }
}

impl At<'_> {
    /// Install the newer release. Restarting into it closes every window, so first ask, as
    /// closing them would, if that loses edits or ends live sessions. With no file to install,
    /// only the release page opens, and nothing is asked.
    pub(super) fn update_asking(&mut self) {
        let status = &self.core.ui.update.status;
        if !status.can_update() {
            return;
        }
        if status.newer().is_some_and(|release| release.file.is_none()) {
            self.core.updater.install();
            return;
        }
        let panes: Vec<PaneId> = self.core.panes.iter().map(|pane| pane.id).collect();
        if self.ask_before_losing_edits(panes.clone(), UiAction::UpdateInstall) {
            return;
        }
        if self.core.confirm_close {
            let hidden = self.core.ui.locked();
            let names = closing::live_sessions(&self.core.panes, &panes);
            if let Some(state) = closing::update_question(&names, hidden) {
                self.ask_here(state, Reply::EndSessions(UiAction::UpdateInstall));
                return;
            }
        }
        self.core.updater.install();
    }

    /// Whether the updater looks for releases by itself, on this device from now on.
    pub(super) fn set_check_updates(&mut self, check: bool) {
        if self.core.check_updates != check {
            self.core.check_updates = check;
            self.core.updater.set_auto(check);
            self.core.vault.send(Request::SaveLayout(self.layout()));
        }
    }
}
