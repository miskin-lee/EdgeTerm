//! File browser state and operations shared by the Filer panel and the
//! dual-pane SFTP/FTP workspace.

use std::path::Path;

use gpui::{Context, MouseButton, MouseDownEvent};

use edgeterm_core::app::AppService;
use edgeterm_core::model::{DirListing, FileEntry, SessionKind};
use edgeterm_core::transfer_access::TransferKind;

use crate::file_selection::{
    batch_collisions, batch_item_name, click_mode, replace_prompt, select_entry, select_for_menu,
};
use crate::i18n;
use crate::state::{
    BrowserState, ConnState, Dialog, EdgeTermApp, FileItem, FileWorkspace, FocusKind, InputAction,
    InputDialog, InputField, SideRef, SortKey, TransferUi, join_path, join_remote, local_parent,
    local_path_from_url_path, remote_parent,
};

fn tmux_request_cwd(
    session: &crate::state::SessionUi,
    pane: &str,
) -> Option<tokio::sync::oneshot::Receiver<Option<String>>> {
    session.tmux.as_ref()?.request_pane_cwd(pane)
}

/// Last path segment, used to name items dropped in from the desktop.
fn local_entry_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn file_item_entry(item: &FileItem) -> FileEntry {
    FileEntry {
        name: item.name.clone(),
        path: item.path.clone(),
        is_dir: item.is_dir,
        is_symlink: false,
        size: 0,
        modified: None,
        permissions: None,
        owner: None,
        group: None,
    }
}

/// Why a new file or folder name cannot be used, or `None` when it can.
impl EdgeTermApp {
    fn new_entry_problem(&self, side: &SideRef, name: &str) -> Option<String> {
        if name.is_empty() {
            return Some(self.tr("Enter a name").to_string());
        }
        if name == "." || name == ".." {
            return Some(self.tr("That name is reserved").to_string());
        }
        if name.contains('/') || name.contains('\\') {
            return Some(self.tr("A name cannot contain slashes").to_string());
        }
        let taken = self
            .browser(side)
            .and_then(|browser| browser.listing.as_ref())
            .map(|listing| {
                listing
                    .entries
                    .iter()
                    .any(|entry| entry.name.eq_ignore_ascii_case(name))
            })
            .unwrap_or(false);
        if taken {
            return Some(self.tr("An item with that name already exists").to_string());
        }
        None
    }
}

impl EdgeTermApp {
    /// Turns the raw FTP parse error for legacy listings into the sentence
    /// the baseline shows.
    pub(crate) fn friendly_remote_error(&self, message: String) -> String {
        if message.contains("Response contains an invalid syntax") {
            self.tr(
                "The FTP server returned a legacy or non-UTF-8 directory listing. Reconnect after updating EdgeTerm and try again.",
            )
            .to_string()
        } else {
            message
        }
    }

    pub fn browser_ref(&self, side: &SideRef) -> Option<&BrowserState> {
        self.browser(side)
    }

    pub(crate) fn browser(&self, side: &SideRef) -> Option<&BrowserState> {
        match side {
            SideRef::FilerLocal => Some(&self.filer.local),
            SideRef::FilerRemote => Some(&self.filer.remote),
            SideRef::SessionLocal(id) => self.file_browsers.get(id).map(|w| &w.local),
            SideRef::SessionRemote(id) => self.file_browsers.get(id).map(|w| &w.remote),
        }
    }

    pub(crate) fn browser_mut(&mut self, side: &SideRef) -> Option<&mut BrowserState> {
        match side {
            SideRef::FilerLocal => Some(&mut self.filer.local),
            SideRef::FilerRemote => Some(&mut self.filer.remote),
            SideRef::SessionLocal(id) => self.file_browsers.get_mut(id).map(|w| &mut w.local),
            SideRef::SessionRemote(id) => self.file_browsers.get_mut(id).map(|w| &mut w.remote),
        }
    }

    pub fn remote_session_for(&self, side: &SideRef) -> Option<String> {
        match side {
            SideRef::FilerRemote => self.filer.remote_session.clone(),
            SideRef::SessionRemote(id) => Some(id.clone()),
            _ => None,
        }
    }

    pub fn side_path(&self, side: &SideRef) -> String {
        self.browser(side)
            .map(|b| b.path.clone())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| {
                if self.remote_session_for(side).is_some() {
                    "/".into()
                } else {
                    self.service.local_home()
                }
            })
    }

    pub fn side_is_remote(&self, side: &SideRef) -> bool {
        self.remote_session_for(side).is_some()
    }

    pub fn side_title(&self, side: &SideRef) -> String {
        match side {
            SideRef::FilerLocal | SideRef::SessionLocal(_) => "Local Computer".into(),
            SideRef::FilerRemote => self
                .filer
                .remote_session
                .as_ref()
                .and_then(|id| self.sessions.get(id))
                .map(|s| {
                    format!(
                        "{} Server — {}",
                        s.profile.protocol().to_uppercase(),
                        s.profile.name
                    )
                })
                .unwrap_or_else(|| "Remote".into()),
            SideRef::SessionRemote(id) => self
                .sessions
                .get(id)
                .map(|s| {
                    format!(
                        "{} Server — {}",
                        s.profile.protocol().to_uppercase(),
                        s.profile.name
                    )
                })
                .unwrap_or_else(|| "Remote".into()),
        }
    }

    /// Whether an OSC 7 host belongs to this machine. Empty hosts and the
    /// local short/FQDN hostname count; a host reported by `ssh`ing onward
    /// from a local shell does not, so its remote path is not loaded locally.
    fn reported_host_is_local(&self, host: &str) -> bool {
        let host = host.trim();
        if host.is_empty() {
            return true;
        }
        let local = self.service.local_hostname();
        if host.eq_ignore_ascii_case(&local) {
            return true;
        }
        match (host.split('.').next(), local.split('.').next()) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        }
    }

    /// Makes the Filer follow the active session window: its host, its
    /// local/remote side and the shell's working directory.
    pub fn follow_active_session(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.active_session() else {
            return;
        };
        let session_id = session.id.clone();
        let kind = session.profile.kind;
        let connected = session.state == ConnState::Connected;
        let remote = kind == SessionKind::Ssh
            && connected
            && session.profile.auto_sftp_enabled()
            && session.supports_remote_files();
        if kind != SessionKind::Local && !remote {
            if self.filer.remote_session.take().is_some() {
                self.filer.remote = BrowserState::default();
            }
            self.filer.show_local = true;
            self.filer.followed_session = Some(session_id);
            return;
        }
        if kind == SessionKind::Local && !connected {
            return;
        }
        let reported = session.reported_cwd.as_ref().and_then(|cwd| {
            if remote {
                Some(cwd.path.clone())
            } else if self.reported_host_is_local(&cwd.host) {
                Some(local_path_from_url_path(&cwd.path))
            } else {
                None
            }
        });
        let tmux_cwd = if remote {
            session
                .tmux
                .as_ref()
                .filter(|tmux| tmux.visible && tmux.connected)
                .and_then(|tmux| tmux.active_pane.as_deref())
                .and_then(|pane| tmux_request_cwd(session, pane))
        } else {
            None
        };
        let fallback = session
            .last_cwd
            .clone()
            .or_else(|| (!remote).then(|| self.service.local_home()));

        if remote {
            if self.filer.remote_session.as_deref() != Some(session_id.as_str()) {
                self.filer.remote_session = Some(session_id.clone());
                self.filer.remote = BrowserState::default();
            }
            self.filer.show_local = false;
        } else {
            if self.filer.remote_session.take().is_some() {
                self.filer.remote = BrowserState::default();
            }
            self.filer.show_local = true;
        }
        self.filer.followed_session = Some(session_id.clone());
        self.filer.follow_token = self.filer.follow_token.wrapping_add(1);
        let token = self.filer.follow_token;

        if let Some(path) = reported {
            self.apply_follow_cwd(&session_id, path, remote, token, true, cx);
            return;
        }
        if let Some(rx) = tmux_cwd {
            let sid = session_id.clone();
            cx.spawn(async move |this, cx| {
                let path = rx.await.ok().flatten();
                let _ = this.update(cx, |app, cx| {
                    if let Some(path) = path {
                        app.apply_follow_cwd(&sid, path, true, token, true, cx);
                    }
                });
            })
            .detach();
            return;
        }
        let service = self.service.clone();
        let sid_for_query = session_id.clone();
        let sid = session_id.clone();
        let handle =
            crate::state::runtime().spawn(async move { service.session_cwd(&sid_for_query).await });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                let path = match result {
                    Ok(Ok(path)) => Some(path),
                    _ => fallback,
                };
                let Some(path) = path else {
                    if app.filer.follow_token == token
                        && app.active_session_id_ref() == Some(sid.as_str())
                        && remote
                    {
                        app.load_remote_browser(SideRef::FilerRemote, None, cx);
                    }
                    return;
                };
                let path = if remote {
                    path
                } else {
                    local_path_from_url_path(&path)
                };
                app.apply_follow_cwd(&sid, path, remote, token, true, cx);
            });
        })
        .detach();
    }

    /// Reacts to a fresh OSC 7 / 1337 / 9 directory report from the active
    /// shell. Repeated reports of the same directory do not pull a user who
    /// browsed elsewhere back; an actual `cd` does.
    pub fn note_active_cwd_report(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if self.active_session_id_ref() != Some(session_id) {
            return;
        }
        let Some(session) = self.sessions.get(session_id) else {
            return;
        };
        let kind = session.profile.kind;
        let remote = kind == SessionKind::Ssh
            && session.profile.auto_sftp_enabled()
            && session.supports_remote_files();
        if kind != SessionKind::Local && !remote {
            return;
        }
        let Some(reported) = session.reported_cwd.as_ref() else {
            return;
        };
        let path = if remote {
            reported.path.clone()
        } else if self.reported_host_is_local(&reported.host) {
            local_path_from_url_path(&reported.path)
        } else {
            return;
        };
        if session.last_cwd.as_deref() == Some(path.as_str()) {
            return;
        }
        self.filer.follow_token = self.filer.follow_token.wrapping_add(1);
        let token = self.filer.follow_token;
        self.apply_follow_cwd(session_id, path, remote, token, true, cx);
    }

    /// Applies a resolved working directory to the Filer when the request is
    /// still current and still belongs to the active session.
    pub(crate) fn apply_follow_cwd(
        &mut self,
        session_id: &str,
        path: String,
        remote: bool,
        token: u64,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        if self.filer.follow_token != token || path.is_empty() {
            return;
        }
        if self.active_session_id_ref() != Some(session_id) {
            return;
        }
        let kind_matches = self.sessions.get(session_id).is_some_and(|session| {
            if remote {
                session.profile.kind == SessionKind::Ssh
                    && session.profile.auto_sftp_enabled()
                    && session.supports_remote_files()
            } else {
                session.profile.kind == SessionKind::Local
            }
        });
        if !kind_matches {
            return;
        }
        let previous = self
            .sessions
            .get(session_id)
            .and_then(|session| session.last_cwd.clone());
        if !force && previous.as_deref() == Some(path.as_str()) {
            return;
        }
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.last_cwd = Some(path.clone());
        }
        if remote {
            if self.filer.remote_session.as_deref() != Some(session_id) {
                self.filer.remote_session = Some(session_id.to_string());
                self.filer.remote = BrowserState::default();
            }
            if force || self.filer.remote.path != path {
                self.load_remote_browser(SideRef::FilerRemote, Some(path), cx);
            }
        } else {
            if self.filer.remote_session.take().is_some() {
                self.filer.remote = BrowserState::default();
            }
            if force || self.filer.local.path != path {
                self.load_local_browser(SideRef::FilerLocal, path, cx);
            }
        }
    }

    /// Polls the active shell's working directory for shells without OSC
    /// integration, so a `cd` is still followed automatically.
    pub fn start_follow_loop(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(2500))
                    .await;
                let work = match this.update(cx, |app, _| {
                    if !app
                        .settings
                        .panel_visible(crate::panel_dock::PanelName::Filer)
                    {
                        return None;
                    }
                    let session = app.active_session()?;
                    if session.state != ConnState::Connected || session.reported_cwd.is_some() {
                        return None;
                    }
                    if session
                        .tmux
                        .as_ref()
                        .is_some_and(|tmux| tmux.visible && tmux.connected)
                    {
                        return None;
                    }
                    let kind = session.profile.kind;
                    let remote = kind == SessionKind::Ssh
                        && session.profile.auto_sftp_enabled()
                        && session.supports_remote_files();
                    if kind != SessionKind::Local && !remote {
                        return None;
                    }
                    Some((session.id.clone(), remote, app.service.clone()))
                }) {
                    Ok(work) => work,
                    Err(_) => break,
                };
                let Some((sid, remote, service)) = work else {
                    continue;
                };
                let sid_for_query = sid.clone();
                let handle = crate::state::runtime()
                    .spawn(async move { service.session_cwd(&sid_for_query).await });
                let Ok(Ok(path)) = handle.await else {
                    continue;
                };
                let ok = this.update(cx, |app, cx| {
                    if app.active_session_id_ref() != Some(sid.as_str()) {
                        return;
                    }
                    let path = if remote {
                        path
                    } else {
                        local_path_from_url_path(&path)
                    };
                    let previous = app
                        .sessions
                        .get(&sid)
                        .and_then(|session| session.last_cwd.clone());
                    if previous.as_deref() == Some(path.as_str()) {
                        return;
                    }
                    app.filer.follow_token = app.filer.follow_token.wrapping_add(1);
                    let token = app.filer.follow_token;
                    app.apply_follow_cwd(&sid, path, remote, token, true, cx);
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn ensure_file_workspace(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if self.file_browsers.contains_key(session_id) {
            return;
        }
        let local = BrowserState {
            path: self.service.local_home(),
            ..Default::default()
        };
        let remote = BrowserState {
            path: "/".into(),
            ..Default::default()
        };
        self.file_browsers
            .insert(session_id.to_string(), FileWorkspace { local, remote });
        let home = self.service.local_home();
        self.load_local_browser(SideRef::SessionLocal(session_id.to_string()), home, cx);
    }

    pub fn load_file_workspace_remote(
        &mut self,
        session_id: &str,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.file_browsers.contains_key(session_id) {
            self.ensure_file_workspace(session_id, cx);
        }
        self.load_remote_browser(SideRef::SessionRemote(session_id.to_string()), path, cx);
    }

    pub fn load_local_browser(&mut self, side: SideRef, path: String, cx: &mut Context<Self>) {
        let path = if path.trim().is_empty() {
            self.service.local_home()
        } else {
            path
        };
        let token = if let Some(browser) = self.browser_mut(&side) {
            browser.loading = true;
            browser.error = None;
            browser.load_token = browser.load_token.wrapping_add(1);
            browser.load_token
        } else {
            return;
        };
        let service = self.service.clone();
        let path_for_task = path;
        // Directory listing stats and reads the disk; keep it off the UI thread.
        let handle = crate::state::runtime().spawn_blocking(move || {
            service
                .local_list(&path_for_task)
                .map_err(|e| e.to_string())
        });
        let side_for_update = side.clone();
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                let join_message = match &result {
                    Err(error) => Some(app.tr_args(
                        "file task failed: {error}",
                        &[("error", &error.to_string())],
                    )),
                    _ => None,
                };
                if let Some(browser) = app.browser_mut(&side_for_update)
                    && browser.load_token == token
                {
                    browser.loading = false;
                    match result {
                        Ok(Ok(listing)) => browser.set_listing(listing),
                        Ok(Err(error)) => browser.error = Some(error),
                        Err(_) => browser.error = join_message,
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Runs a local filesystem mutation off the UI thread, then refreshes the
    /// side and reports failures as a toast.
    fn run_local_side_op<F>(&mut self, side: SideRef, cx: &mut Context<Self>, task: F)
    where
        F: FnOnce(&AppService) -> Result<(), String> + Send + 'static,
    {
        let service = self.service.clone();
        let handle = crate::state::runtime().spawn_blocking(move || task(service.as_ref()));
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(Ok(())) => app.refresh_side(side.clone(), cx),
                    Ok(Err(error)) => app.toast(error),
                    Err(error) => app.toast(app.tr_args(
                        "file task failed: {error}",
                        &[("error", &error.to_string())],
                    )),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs a remote filesystem mutation off the UI thread, then refreshes the
    /// side and reports failures as a toast.
    fn run_remote_side_op(
        &mut self,
        side: SideRef,
        cx: &mut Context<Self>,
        handle: tokio::task::JoinHandle<Result<(), String>>,
        failure_key: &'static str,
    ) {
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(Ok(())) => app.refresh_side(side.clone(), cx),
                    Ok(Err(error)) => app.toast(error),
                    Err(error) => {
                        app.toast(app.tr_args(failure_key, &[("error", &error.to_string())]))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn load_remote_browser(
        &mut self,
        side: SideRef,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.remote_session_for(&side) else {
            if let Some(browser) = self.browser_mut(&side) {
                browser.error = Some("No remote session is connected".into());
                browser.loading = false;
            }
            cx.notify();
            return;
        };
        let connected = self
            .sessions
            .get(&session_id)
            .map(|s| s.state == crate::state::ConnState::Connected)
            .unwrap_or(false);
        if !connected {
            if let Some(browser) = self.browser_mut(&side) {
                browser.error = Some("Session disconnected — reconnect to browse files".into());
                browser.loading = false;
            }
            cx.notify();
            return;
        }
        let token = if let Some(browser) = self.browser_mut(&side) {
            browser.loading = true;
            browser.error = None;
            browser.load_token = browser.load_token.wrapping_add(1);
            browser.load_token
        } else {
            return;
        };
        let service = self.service.clone();
        let sid = session_id.clone();
        let target = path.filter(|p| !p.trim().is_empty());
        let handle = crate::state::runtime().spawn(async move {
            let path = match target {
                Some(path) => path,
                None => service.sftp_home(&sid).await.map_err(|e| e.to_string())?,
            };
            let listing = service
                .sftp_list(&sid, path)
                .await
                .map_err(|e| e.to_string())?;
            Ok::<DirListing, String>(listing)
        });
        let side_for_update = side.clone();
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                let same_session =
                    app.remote_session_for(&side_for_update) == Some(session_id.clone());
                let error = match result {
                    Ok(Ok(listing)) if same_session => {
                        if let Some(browser) = app.browser_mut(&side_for_update)
                            && browser.load_token == token
                        {
                            browser.loading = false;
                            browser.set_listing(listing);
                        }
                        None
                    }
                    Ok(Err(error)) if same_session => Some(app.friendly_remote_error(error)),
                    Err(error) if same_session => Some(app.tr_args(
                        "file task failed: {error}",
                        &[("error", &error.to_string())],
                    )),
                    _ => None,
                };
                if let Some(browser) = app.browser_mut(&side_for_update)
                    && browser.load_token == token
                {
                    browser.loading = false;
                    if let Some(error) = error {
                        browser.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn refresh_side(&mut self, side: SideRef, cx: &mut Context<Self>) {
        let path = self.side_path(&side);
        if self.side_is_remote(&side) {
            self.load_remote_browser(side, Some(path), cx);
        } else {
            self.load_local_browser(side, path, cx);
        }
    }

    pub fn side_parent(&self, side: &SideRef) -> String {
        let path = self.side_path(side);
        if self.side_is_remote(side) {
            remote_parent(&path)
        } else {
            local_parent(&path)
        }
    }

    pub fn navigate_side_up(&mut self, side: SideRef, cx: &mut Context<Self>) {
        let parent = self.side_parent(&side);
        if self.side_is_remote(&side) {
            self.load_remote_browser(side, Some(parent), cx);
        } else {
            self.load_local_browser(side, parent, cx);
        }
    }

    pub fn navigate_side_home(&mut self, side: SideRef, cx: &mut Context<Self>) {
        if self.side_is_remote(&side) {
            self.load_remote_browser(side, None, cx);
        } else {
            let home = self.service.local_home();
            self.load_local_browser(side, home, cx);
        }
    }

    pub fn begin_filer_path_edit(&mut self, side: SideRef, cx: &mut Context<Self>) {
        let path = self.side_path(&side);
        self.filer_path_edit = Some((side.clone(), crate::state::EditableText::new(path)));
        self.focus_kind = FocusKind::FilerPath(side);
        cx.notify();
    }

    pub fn submit_filer_path_edit(&mut self, side: SideRef, cx: &mut Context<Self>) {
        let Some((edit_side, edit)) = self.filer_path_edit.take() else {
            return;
        };
        if edit_side != side {
            return;
        }
        let path = edit.value.trim().to_string();
        self.focus_kind = FocusKind::FileList(side.clone());
        if !path.is_empty() {
            if self.side_is_remote(&side) {
                self.load_remote_browser(side, Some(path), cx);
            } else {
                self.load_local_browser(side, path, cx);
            }
        }
        cx.notify();
    }

    pub fn create_folder_prompt(&mut self, side: SideRef, cx: &mut Context<Self>) {
        self.open_input_dialog(
            self.tr("New Folder").to_string(),
            vec![InputField {
                key: "name".into(),
                label: self.tr("Name").to_string(),
                secret: false,
            }],
            InputAction::FilerMkdir(side),
            Vec::new(),
            cx,
        );
    }

    pub fn create_file_prompt(&mut self, side: SideRef, cx: &mut Context<Self>) {
        self.open_input_dialog(
            self.tr("New File").to_string(),
            vec![InputField {
                key: "name".into(),
                label: self.tr("Name").to_string(),
                secret: false,
            }],
            InputAction::FilerNewFile(side),
            Vec::new(),
            cx,
        );
    }

    pub fn rename_entry_prompt(&mut self, side: SideRef, cx: &mut Context<Self>) {
        let Some(item) = self
            .browser(&side)
            .and_then(|browser| browser.selected_items().into_iter().next())
        else {
            self.toast("Select one item to rename");
            return;
        };
        self.open_input_dialog(
            self.tr("Rename").to_string(),
            vec![InputField {
                key: "name".into(),
                label: self.tr("Name").to_string(),
                secret: false,
            }],
            InputAction::FilerRename {
                side,
                from: item.path.clone(),
            },
            vec![("name".to_string(), item.name)],
            cx,
        );
    }

    pub fn delete_entry_prompt(&mut self, side: SideRef, cx: &mut Context<Self>) {
        let entries = self
            .browser(&side)
            .map(|browser| browser.selected_items())
            .unwrap_or_default();
        if entries.is_empty() {
            self.toast("Select items to delete");
            return;
        }
        self.dialog = Some(Dialog::ConfirmDeleteFiles { side, entries });
        self.focus_kind = crate::state::FocusKind::Dialog;
        cx.notify();
    }

    /// Drops paths dragged in from the desktop onto a browser: uploaded when
    /// the browser shows a remote directory, copied when it shows a local one.
    pub fn drop_local_paths(&mut self, side: SideRef, paths: Vec<String>, cx: &mut Context<Self>) {
        let paths: Vec<String> = paths
            .into_iter()
            .filter(|path| !path.trim().is_empty())
            .collect();
        if paths.is_empty() {
            return;
        }
        if self.side_is_remote(&side) {
            if self.remote_session_for(&side).is_none() {
                self.toast("No remote session is connected");
                return;
            }
            let items: Vec<FileItem> = paths
                .into_iter()
                .map(|path| FileItem {
                    name: local_entry_name(&path),
                    is_dir: self.service.local_is_directory(&path),
                    is_symlink: false,
                    path,
                })
                .collect();
            self.upload_items_now(SideRef::FilerLocal, side, items, cx);
            return;
        }
        let destination = self.side_path(&side);
        let service = self.service.clone();
        let lang = self.lang().to_string();
        let transfer_id = self.begin_transfer(
            None,
            crate::state::TransferKindUi::Copy,
            self.tr("Copying").to_string(),
        );
        let transfer_for_task = transfer_id.clone();
        let dest_for_task = destination.clone();
        let handle = crate::state::runtime().spawn_blocking(move || {
            let mut copied = 0u32;
            let mut skipped = 0u32;
            for path in paths {
                match service.local_copy_into(
                    &path,
                    &dest_for_task,
                    Some(transfer_for_task.clone()),
                ) {
                    Ok(summary) => {
                        copied += summary.files;
                        skipped += summary.skipped;
                    }
                    Err(error) => {
                        let detail = i18n::localize_diagnostic_text(&lang, &error.to_string());
                        return Err(i18n::translate(
                            &lang,
                            "Copy failed: {message}",
                            &[("message", &detail)],
                        ));
                    }
                }
            }
            Ok::<(u32, u32), String>((copied, skipped))
        });
        let side_for_update = side.clone();
        let lang_for_update = self.lang().to_string();
        cx.spawn(async move |this, cx| {
            let result = handle
                .await
                .map_err(|error| {
                    i18n::translate(
                        &lang_for_update,
                        "copy task failed: {error}",
                        &[("error", &error.to_string())],
                    )
                })
                .and_then(|inner| inner);
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok((copied, skipped)) => {
                        app.finish_transfer(&transfer_id, Ok(Ok(())));
                        app.refresh_side(side_for_update, cx);
                        if copied == 0 && skipped > 0 {
                            app.toast("Already in this folder");
                        } else if skipped > 0 {
                            app.toast(app.tr_args(
                                "{skipped} of {total} items were already in this folder",
                                &[
                                    ("skipped", &skipped.to_string()),
                                    ("total", &(copied + skipped).to_string()),
                                ],
                            ));
                        } else {
                            app.toast(app.tr_args(
                                "Copied {copied} file(s)",
                                &[("copied", &copied.to_string())],
                            ));
                        }
                    }
                    Err(error) => app.finish_transfer(&transfer_id, Ok(Err(error))),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn file_entry_clicked(
        &mut self,
        side: SideRef,
        item: FileItem,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let mac = cfg!(target_os = "macos");
        let mode = click_mode(
            event.button == MouseButton::Left,
            mac,
            event.modifiers.control,
            event.modifiers.platform,
            event.modifiers.shift,
        );
        let Some(mode) = mode else {
            return;
        };
        let order: Vec<String> = self
            .browser(&side)
            .map(|browser| {
                browser
                    .sorted_entries()
                    .into_iter()
                    .map(|entry| entry.path.clone())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(browser) = self.browser_mut(&side) {
            select_entry(
                &mut browser.selected,
                &mut browser.anchor,
                &order,
                &item.path,
                mode,
            );
        }
        self.focus_kind = FocusKind::FileList(side.clone());
        self.file_type_run = None;
        if event.button == MouseButton::Left && event.click_count >= 2 {
            self.activate_file_entry(side, item, cx);
        }
        cx.notify();
    }

    /// A right click acts on the whole selection when the entry is part of
    /// it, otherwise on that entry alone.
    pub fn file_entry_menu_clicked(
        &mut self,
        side: &SideRef,
        item: &FileItem,
        cx: &mut Context<Self>,
    ) {
        if let Some(browser) = self.browser_mut(side) {
            select_for_menu(&mut browser.selected, &mut browser.anchor, &item.path);
        }
        cx.notify();
    }

    pub fn open_local_with_app(&mut self, item: &FileItem, app: &str, cx: &mut Context<Self>) {
        match self.service.open_local_with_app(&item.path, app) {
            Ok(()) => self.remember_open_with_app(app),
            Err(error) => self.toast(self.tr_args(
                "Cannot open file: {error}",
                &[("error", &error.to_string())],
            )),
        }
        cx.notify();
    }

    pub fn open_local_with_dialog(&mut self, item: &FileItem, cx: &mut Context<Self>) {
        if let Err(error) = self.service.open_with_dialog(&item.path) {
            self.toast(self.tr_args(
                "Cannot open file: {error}",
                &[("error", &error.to_string())],
            ));
        }
        cx.notify();
    }

    /// Downloads a remote file to a local staging copy, then hands it to the
    /// system handler or the chosen application.
    pub fn open_remote_with_app(
        &mut self,
        side: &SideRef,
        item: &FileItem,
        app: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.remote_session_for(side) else {
            self.toast("No remote session is connected");
            cx.notify();
            return;
        };
        let name = if item.name.is_empty() {
            std::path::Path::new(&item.path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into())
        } else {
            item.name.clone()
        };
        let local = match self
            .remote_edits
            .local_path(self.lang(), &session_id, &item.path, &name)
        {
            Ok(local) => local,
            Err(error) => {
                self.toast(error);
                cx.notify();
                return;
            }
        };
        let transfer_id = self.begin_transfer(
            Some(session_id.clone()),
            crate::state::TransferKindUi::Download,
            name.clone(),
        );
        let transfer_for_task = transfer_id.clone();
        let chosen_app = app;
        let service = self.service.clone();
        let remote_path = item.path.clone();
        let remote_edit_path = item.path.clone();
        let local_clone = local.clone();
        let local_str = local.to_string_lossy().to_string();
        let session = session_id.clone();
        let handle = crate::state::runtime().spawn_blocking(move || {
            crate::state::runtime()
                .block_on(service.sftp_download(
                    &session,
                    remote_path,
                    local_str,
                    Some(transfer_for_task),
                ))
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = handle.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(()) => {
                        app.settle_transfer(&transfer_id, Ok(Ok(())), false);
                        let local_str = local.to_string_lossy().to_string();
                        let opened = match chosen_app.as_deref() {
                            Some(app_name) => app.service.open_local_with_app(&local_str, app_name),
                            None => app.service.open_with_dialog(&local_str),
                        };
                        match opened {
                            Ok(()) => {
                                if let Some(app_name) = chosen_app.as_deref() {
                                    app.remember_open_with_app(app_name);
                                }
                                app.remote_edits
                                    .watch(&session_id, &remote_edit_path, local_clone);
                                let message = app.tr_args(
                                    "Editing {name} from {path} — saves upload back",
                                    &[("name", &name), ("path", &remote_edit_path)],
                                );
                                app.toast(message);
                            }
                            Err(error) => app.toast(app.tr_args(
                                "Cannot open file: {error}",
                                &[("error", &error.to_string())],
                            )),
                        }
                    }
                    Err(error) => {
                        app.settle_transfer(&transfer_id, Ok(Err(error.clone())), false);
                        app.toast(app.tr_args(
                            "Cannot download {path}: {error}",
                            &[("path", &remote_edit_path), ("error", &error)],
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remember_open_with_app(&mut self, app: &str) {
        let mut apps = self.settings.open_with_apps.clone();
        apps.retain(|known| known != app);
        apps.insert(0, app.to_string());
        apps.truncate(6);
        self.settings.open_with_apps = apps;
        self.save_settings();
    }

    pub fn activate_file_entry(&mut self, side: SideRef, item: FileItem, cx: &mut Context<Self>) {
        if item.is_dir {
            if self.side_is_remote(&side) {
                self.load_remote_browser(side, Some(item.path), cx);
            } else {
                self.load_local_browser(side, item.path, cx);
            }
            return;
        }
        if self.side_is_remote(&side) {
            self.open_remote_file(side, item, cx);
        } else if let Err(error) = self.service.open_local_path(&item.path) {
            self.toast(self.tr_args(
                "Cannot open file: {error}",
                &[("error", &error.to_string())],
            ));
        }
        cx.notify();
    }

    /// Downloads a remote file into the staging folder a system drag hands
    /// out; the pointer's press starts it so a drag can pick it up.
    pub fn prepare_remote_drag(&mut self, side: SideRef, item: FileItem) {
        if item.is_dir {
            return;
        }
        let Some(session_id) = self.remote_session_for(&side) else {
            return;
        };
        if let Some(existing) = self.remote_drag_staging.lock().get(&item.path).cloned() {
            match existing.state() {
                crate::state::RemoteDragState::Downloading
                | crate::state::RemoteDragState::Ready => return,
                crate::state::RemoteDragState::Failed => {
                    self.remote_drag_staging.lock().remove(&item.path);
                }
            }
        }
        let name = if item.name.is_empty() {
            "file".to_string()
        } else {
            item.name.clone()
        };
        let Ok(local) = edgeterm_core::fs_local::drag_staging_path(&name) else {
            return;
        };
        let transfer_id = format!("drag-stage-{}", uuid::Uuid::new_v4());
        let entry = std::sync::Arc::new(crate::state::RemoteDragStaging::new(
            local.clone(),
            transfer_id.clone(),
        ));
        self.remote_drag_staging
            .lock()
            .insert(item.path.clone(), entry.clone());
        let service = self.service.clone();
        let remote_path = item.path.clone();
        let key = item.path.clone();
        let staged = self.remote_drag_staging.clone();
        let local_str = local.to_string_lossy().to_string();
        crate::state::runtime().spawn_blocking(move || {
            let result = crate::state::runtime().block_on(service.sftp_download(
                &session_id,
                remote_path,
                local_str,
                Some(transfer_id),
            ));
            entry.finish(result.is_ok());
            if result.is_err() {
                if let Err(error) = std::fs::remove_file(&entry.path) {
                    edgeterm_core::log_error!(
                        "EdgeTerm: could not remove staged drag file {}: {error}",
                        entry.path.display()
                    );
                }
                let mut map = staged.lock();
                if map
                    .get(&key)
                    .is_some_and(|current| std::sync::Arc::ptr_eq(current, &entry))
                {
                    map.remove(&key);
                }
            }
        });
    }

    /// Cancels a staging download whose drag ended before the system picked
    /// the payload up, matching the baseline release-to-cancel behavior.
    pub fn release_remote_drag(&mut self, key: &str) {
        let entry = self.remote_drag_staging.lock().get(key).cloned();
        let Some(entry) = entry else {
            return;
        };
        if entry.handed.load(std::sync::atomic::Ordering::Relaxed)
            || entry.state() != crate::state::RemoteDragState::Downloading
        {
            return;
        }
        self.service.cancel_transfer(&entry.transfer_id);
        entry.finish(false);
        self.remote_drag_staging.lock().remove(key);
    }

    /// Downloads a remote file into its temp copy, opens it with the default
    /// app and uploads it back whenever the editor saves.
    pub fn open_remote_file(&mut self, side: SideRef, item: FileItem, cx: &mut Context<Self>) {
        let Some(session_id) = self.remote_session_for(&side) else {
            return;
        };
        let name = if item.name.is_empty() {
            std::path::Path::new(&item.path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into())
        } else {
            item.name.clone()
        };
        let local = match self
            .remote_edits
            .local_path(self.lang(), &session_id, &item.path, &name)
        {
            Ok(local) => local,
            Err(error) => {
                self.toast(error);
                cx.notify();
                return;
            }
        };
        let service = self.service.clone();
        let remote_path = item.path.clone();
        let remote_edit_path = item.path.clone();
        let local_str = local.to_string_lossy().to_string();
        let session = session_id.clone();
        let handle = crate::state::runtime().spawn_blocking(move || {
            crate::state::runtime()
                .block_on(service.sftp_download(
                    &session,
                    remote_path,
                    local_str,
                    Some("remote-edit".into()),
                ))
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = handle.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(()) => {
                        let local_str = local.to_string_lossy().to_string();
                        if let Err(error) = app.service.open_local_path(&local_str) {
                            app.toast(app.tr_args(
                                "Cannot open file: {error}",
                                &[("error", &error.to_string())],
                            ));
                        } else {
                            app.remote_edits
                                .watch(&session_id, &remote_edit_path, local);
                            let message = app.tr_args(
                                "Editing {name} from {path} — saves upload back",
                                &[("name", &name), ("path", &remote_edit_path)],
                            );
                            app.toast(message);
                        }
                    }
                    Err(error) => {
                        app.toast(app.tr_args(
                            "Cannot download {path}: {error}",
                            &[("path", &remote_edit_path), ("error", &error.to_string())],
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn cycle_sort(&mut self, side: SideRef, cx: &mut Context<Self>) {
        if let Some(browser) = self.browser_mut(&side) {
            if browser.ascending {
                browser.ascending = false;
            } else {
                browser.sort_key = match browser.sort_key {
                    SortKey::Name => SortKey::Size,
                    SortKey::Size => SortKey::Modified,
                    SortKey::Modified => SortKey::Name,
                };
                browser.ascending = crate::file_selection::default_direction(browser.sort_key);
            }
        }
        cx.notify();
    }

    pub fn download_selected(&mut self, remote: SideRef, cx: &mut Context<Self>) {
        let items = self
            .browser(&remote)
            .map(|browser| browser.selected_items())
            .unwrap_or_default();
        if items.is_empty() {
            self.toast("Select remote items to download");
            return;
        }
        self.pick_download_dir(remote, items, cx);
    }

    /// Asks for a destination folder, then downloads into it after checking
    /// that folder's real contents for name collisions.
    pub fn pick_download_dir(
        &mut self,
        remote: SideRef,
        items: Vec<FileItem>,
        cx: &mut Context<Self>,
    ) {
        if self.remote_session_for(&remote).is_none() {
            self.toast("No remote session");
            return;
        }
        let service = self.service.clone();
        let language = self.lang().to_string();
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.tr("Choose a folder to download into").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            // Read the chosen folder off the UI thread before checking for
            // name collisions.
            let mut preloaded: Option<Result<(String, Vec<FileEntry>), String>> = None;
            if let Ok(Ok(Some(paths))) = &result
                && let Some(dir) = paths.first()
            {
                let dir = dir.to_string_lossy().into_owned();
                let list_dir = dir.clone();
                let service = service.clone();
                let listing = crate::state::runtime()
                    .spawn_blocking(move || service.local_list(&list_dir))
                    .await;
                preloaded = Some(match listing {
                    Ok(Ok(listing)) => Ok((dir, listing.entries)),
                    Ok(Err(error)) => Err(i18n::localize_diagnostic_text(
                        &language,
                        &error.to_string(),
                    )),
                    Err(error) => Err(error.to_string()),
                });
            }
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(Ok(Some(_))) => match preloaded {
                        Some(Ok((dir, present))) => {
                            let dest_side = match &remote {
                                SideRef::FilerRemote => SideRef::FilerLocal,
                                SideRef::SessionRemote(id) => SideRef::SessionLocal(id.clone()),
                                _ => {
                                    cx.notify();
                                    return;
                                }
                            };
                            app.download_items_checked(
                                remote.clone(),
                                items,
                                dest_side,
                                Some(dir),
                                present,
                                cx,
                            );
                        }
                        Some(Err(error)) => app.toast(app.tr_args(
                            "Could not open folder picker: {error}",
                            &[("error", &error)],
                        )),
                        None => {}
                    },
                    Ok(Err(error)) => app.toast(app.tr_args(
                        "Could not open folder picker: {error}",
                        &[("error", &error.to_string())],
                    )),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn download_items_checked(
        &mut self,
        remote: SideRef,
        items: Vec<FileItem>,
        dest_side: SideRef,
        dest_dir: Option<String>,
        present: Vec<FileEntry>,
        cx: &mut Context<Self>,
    ) {
        let entries: Vec<FileEntry> = items.iter().map(file_item_entry).collect();
        let fold_case = cfg!(any(target_os = "macos", windows));
        let collisions = batch_collisions(self.lang(), &entries, &present, true, fold_case);
        if let Some(blocked) = collisions.blocked {
            self.toast(blocked);
            return;
        }
        if !collisions.existing.is_empty() {
            let (message, ok_label) = replace_prompt(self.lang(), &collisions.existing, true);
            self.dialog = Some(Dialog::ConfirmReplaceBatch {
                local: dest_side,
                remote,
                items,
                upload: false,
                message,
                ok_label,
                dest_dir: dest_dir.clone(),
            });
            self.focus_kind = FocusKind::Dialog;
            cx.notify();
            return;
        }
        self.download_items_now(remote, items, dest_dir, cx);
    }

    pub fn download_items_now(
        &mut self,
        remote: SideRef,
        items: Vec<FileItem>,
        dest_dir: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.remote_session_for(&remote) else {
            self.toast("No remote session");
            return;
        };
        let dest_side = match &remote {
            SideRef::FilerRemote => SideRef::FilerLocal,
            SideRef::SessionRemote(id) => SideRef::SessionLocal(id.clone()),
            _ => return,
        };
        let dest_dir = dest_dir.unwrap_or_else(|| self.side_path(&dest_side));
        if dest_dir.is_empty() {
            self.toast("Choose a local destination folder first");
            return;
        }
        let transfer_id = self.begin_transfer(
            Some(session_id.clone()),
            crate::state::TransferKindUi::Download,
            if items.len() == 1 {
                batch_item_name(&items[0].name, 0, 1)
            } else {
                self.tr_args("{count} items", &[("count", &items.len().to_string())])
            },
        );
        let service = self.service.clone();
        let dest_for_task = dest_dir.clone();
        let items_for_task = items.clone();
        let transfer_for_task = transfer_id.clone();
        let handle = crate::state::runtime().spawn(async move {
            for item in items_for_task {
                let local = join_path(&dest_for_task, &item.name);
                service.grant_transfer_path(&local, TransferKind::Write);
                let result = if item.is_dir {
                    service
                        .sftp_download_directory(
                            &session_id,
                            item.path.clone(),
                            local,
                            Some(transfer_for_task.clone()),
                        )
                        .await
                } else {
                    service
                        .sftp_download(
                            &session_id,
                            item.path.clone(),
                            local,
                            Some(transfer_for_task.clone()),
                        )
                        .await
                };
                result.map_err(|e| e.to_string())?;
            }
            Ok::<(), String>(())
        });
        let remote_for_update = remote.clone();
        let dest_for_update = dest_side.clone();
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.finish_transfer(&transfer_id, result);
                app.refresh_side(remote_for_update, cx);
                app.refresh_side(dest_for_update, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn upload_selected(&mut self, local: SideRef, remote: SideRef, cx: &mut Context<Self>) {
        let items = self
            .browser(&local)
            .map(|browser| browser.selected_items())
            .unwrap_or_default();
        if items.is_empty() {
            self.toast("Select local items to upload");
            return;
        }
        self.upload_items(local, remote, items, cx);
    }

    /// Asks the system picker for local files and uploads them.
    pub fn pick_upload_paths(&mut self, remote: SideRef, cx: &mut Context<Self>) {
        self.pick_upload_paths_for(remote, true, false, "Upload Files…", cx);
    }

    /// Asks the system picker for local folders and uploads them.
    pub fn pick_upload_folder(&mut self, remote: SideRef, cx: &mut Context<Self>) {
        self.pick_upload_paths_for(remote, false, true, "Upload Folder…", cx);
    }

    fn pick_upload_paths_for(
        &mut self,
        remote: SideRef,
        files: bool,
        directories: bool,
        prompt_key: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.remote_session_for(&remote).is_none() {
            self.toast("No remote session is connected");
            return;
        }
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files,
            directories,
            multiple: true,
            prompt: Some(self.tr(prompt_key).into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        let paths: Vec<String> = paths
                            .into_iter()
                            .map(|path| path.to_string_lossy().into_owned())
                            .collect();
                        app.drop_local_paths(remote.clone(), paths, cx);
                    }
                    Ok(Err(error)) => app.toast(app.tr_args(
                        "Could not open file picker: {error}",
                        &[("error", &error.to_string())],
                    )),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn upload_items(
        &mut self,
        local: SideRef,
        remote: SideRef,
        items: Vec<FileItem>,
        cx: &mut Context<Self>,
    ) {
        let present: Vec<FileEntry> = self
            .browser(&remote)
            .and_then(|browser| browser.listing.as_ref())
            .map(|listing| listing.entries.clone())
            .unwrap_or_default();
        let entries: Vec<FileEntry> = items.iter().map(file_item_entry).collect();
        // Remote servers are often case-insensitive (Windows, macOS); treat
        // names that way when this machine would.
        let fold_case = cfg!(any(target_os = "macos", windows));
        let collisions = batch_collisions(self.lang(), &entries, &present, false, fold_case);
        if let Some(blocked) = collisions.blocked {
            self.toast(blocked);
            return;
        }
        if !collisions.existing.is_empty() {
            let (message, ok_label) = replace_prompt(self.lang(), &collisions.existing, false);
            self.dialog = Some(Dialog::ConfirmReplaceBatch {
                local,
                remote,
                items,
                upload: true,
                message,
                ok_label,
                dest_dir: None,
            });
            self.focus_kind = FocusKind::Dialog;
            cx.notify();
            return;
        }
        self.upload_items_now(local, remote, items, cx);
    }

    pub fn upload_items_now(
        &mut self,
        local: SideRef,
        remote: SideRef,
        items: Vec<FileItem>,
        cx: &mut Context<Self>,
    ) {
        let remote_dir = self.side_path(&remote);
        let Some(session_id) = self.remote_session_for(&remote) else {
            self.toast("No remote session");
            return;
        };
        let transfer_id = self.begin_transfer(
            Some(session_id.clone()),
            crate::state::TransferKindUi::Upload,
            if items.len() == 1 {
                batch_item_name(&items[0].name, 0, 1)
            } else {
                self.tr_args("{count} items", &[("count", &items.len().to_string())])
            },
        );
        let service = self.service.clone();
        let remote_for_task = remote_dir.clone();
        let items_for_task = items.clone();
        let transfer_for_task = transfer_id.clone();
        let handle = crate::state::runtime().spawn(async move {
            for item in items_for_task {
                let target = join_remote(&remote_for_task, &item.name);
                service.grant_transfer_path(&item.path, TransferKind::Read);
                let result = if item.is_dir {
                    service
                        .sftp_upload_directory(
                            &session_id,
                            item.path.clone(),
                            target,
                            Some(transfer_for_task.clone()),
                        )
                        .await
                } else {
                    service
                        .sftp_upload(
                            &session_id,
                            item.path.clone(),
                            target,
                            Some(transfer_for_task.clone()),
                        )
                        .await
                };
                result.map_err(|e| e.to_string())?;
            }
            Ok::<(), String>(())
        });
        let local_for_update = local.clone();
        let remote_for_update = remote.clone();
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.finish_transfer(&transfer_id, result);
                app.refresh_side(local_for_update, cx);
                app.refresh_side(remote_for_update, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn perform_batch_confirm(
        &mut self,
        local: SideRef,
        remote: SideRef,
        items: Vec<FileItem>,
        upload: bool,
        dest_dir: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if upload {
            self.upload_items_now(local, remote, items, cx);
        } else {
            self.download_items_now(remote, items, dest_dir, cx);
        }
    }

    pub fn begin_transfer(
        &mut self,
        session_id: Option<String>,
        kind: crate::state::TransferKindUi,
        label: String,
    ) -> String {
        if let Some(session_id) = &session_id {
            self.transfers.retain(|_, transfer| {
                transfer.session_id.as_deref() != Some(session_id.as_str()) || !transfer.done
            });
        }
        let order = self.transfer_counter;
        let id = format!("transfer-{order}");
        self.transfer_counter += 1;
        self.transfers.insert(
            id.clone(),
            TransferUi {
                label,
                session_id,
                kind,
                order,
                transferred: 0,
                total: 0,
                done: false,
                cancelling: false,
                error: None,
            },
        );
        id
    }

    pub fn latest_transfer_for_session(&self, session_id: &str) -> Option<(String, TransferUi)> {
        self.transfers
            .iter()
            .filter(|(_, transfer)| transfer.session_id.as_deref() == Some(session_id))
            .max_by_key(|(_, transfer)| transfer.order)
            .map(|(id, transfer)| (id.clone(), transfer.clone()))
    }

    pub fn cancel_transfer(&mut self, id: &str, cx: &mut Context<Self>) {
        self.service.cancel_transfer(id);
        if let Some(transfer) = self.transfers.get_mut(id) {
            transfer.cancelling = true;
        }
        cx.notify();
    }

    pub fn finish_transfer(
        &mut self,
        id: &str,
        result: Result<Result<(), String>, tokio::task::JoinError>,
    ) {
        self.settle_transfer(id, result, true);
    }

    /// Records the finished transfer; when `announce` is false the caller
    /// shows its own follow-up message instead of the generic completion toast.
    pub fn settle_transfer(
        &mut self,
        id: &str,
        result: Result<Result<(), String>, tokio::task::JoinError>,
        announce: bool,
    ) {
        let error = match result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(error),
            Err(error) => Some(self.tr_args(
                "transfer task failed: {error}",
                &[("error", &error.to_string())],
            )),
        };
        if let Some(transfer) = self.transfers.get_mut(id) {
            transfer.done = true;
            transfer.cancelling = false;
            transfer.error = error.clone();
        }
        if !announce {
            return;
        }
        if let Some(error) = error {
            self.toast(error);
        } else {
            self.toast("Transfer complete");
        }
    }

    pub fn delete_entries_now(
        &mut self,
        side: SideRef,
        entries: Vec<FileItem>,
        cx: &mut Context<Self>,
    ) {
        if entries.is_empty() {
            return;
        }
        let Some(remote_session) = self.remote_session_for(&side) else {
            // Local deletion.
            let service = self.service.clone();
            let lang = self.lang().to_string();
            let transfer_id = self.begin_transfer(
                None,
                crate::state::TransferKindUi::Delete,
                self.tr_args("{count} items", &[("count", &entries.len().to_string())]),
            );
            let transfer_for_task = transfer_id.clone();
            let items = entries.clone();
            let handle = crate::state::runtime().spawn_blocking(move || {
                // One failure must not strand the rest of the batch, so the
                // failures are collected and reported together.
                let mut failed: Vec<String> = Vec::new();
                for item in items {
                    if let Err(error) = service.local_remove(
                        &item.path,
                        item.is_dir,
                        true,
                        Some(transfer_for_task.clone()),
                    ) {
                        let detail = i18n::localize_diagnostic_text(&lang, &error.to_string());
                        failed.push(format!("{}: {detail}", item.name));
                    }
                }
                if failed.is_empty() {
                    Ok(())
                } else {
                    Err(i18n::t(&lang, "Failed to delete {}").replace("{}", &failed.join(", ")))
                }
            });
            let side_for_update = side.clone();
            cx.spawn(async move |this, cx| {
                let result = handle.await;
                let _ = this.update(cx, |app, cx| {
                    app.finish_transfer(&transfer_id, result);
                    app.refresh_side(side_for_update, cx);
                    cx.notify();
                });
            })
            .detach();
            return;
        };
        let service = self.service.clone();
        let lang = self.lang().to_string();
        let transfer_id = self.begin_transfer(
            Some(remote_session.clone()),
            crate::state::TransferKindUi::Delete,
            self.tr_args("{count} items", &[("count", &entries.len().to_string())]),
        );
        let transfer_for_task = transfer_id.clone();
        let items = entries.clone();
        let handle = crate::state::runtime().spawn(async move {
            let mut failed: Vec<String> = Vec::new();
            for item in items {
                if let Err(error) = service
                    .sftp_remove(
                        &remote_session,
                        item.path,
                        item.is_dir,
                        true,
                        Some(transfer_for_task.clone()),
                    )
                    .await
                {
                    let detail = i18n::localize_diagnostic_text(&lang, &error.to_string());
                    failed.push(format!("{}: {detail}", item.name));
                }
            }
            if failed.is_empty() {
                Ok(())
            } else {
                Err(i18n::t(&lang, "Failed to delete {}").replace("{}", &failed.join(", ")))
            }
        });
        let side_for_update = side.clone();
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.finish_transfer(&transfer_id, result);
                app.refresh_side(side_for_update, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn submit_file_input(
        &mut self,
        action: &InputAction,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match action {
            InputAction::FilerMkdir(side) => {
                let name = self.form.get("name").trim().to_string();
                if let Some(problem) = self.new_entry_problem(side, &name) {
                    return Err(problem);
                }
                let base = self.side_path(side);
                let target = if self.side_is_remote(side) {
                    join_remote(&base, &name)
                } else {
                    join_path(&base, &name)
                };
                if let Some(session_id) = self.remote_session_for(side) {
                    let service = self.service.clone();
                    let target_for_task = target;
                    let handle = crate::state::runtime().spawn(async move {
                        service
                            .sftp_mkdir(&session_id, target_for_task)
                            .await
                            .map_err(|e| e.to_string())
                    });
                    self.run_remote_side_op(side.clone(), cx, handle, "mkdir failed: {error}");
                } else {
                    let target_for_task = target;
                    self.run_local_side_op(side.clone(), cx, move |service| {
                        service
                            .local_mkdir(&target_for_task)
                            .map_err(|e| e.to_string())
                    });
                }
                Ok(())
            }
            InputAction::FilerNewFile(side) => {
                let name = self.form.get("name").trim().to_string();
                if let Some(problem) = self.new_entry_problem(side, &name) {
                    return Err(problem);
                }
                let base = self.side_path(side);
                let target = if self.side_is_remote(side) {
                    join_remote(&base, &name)
                } else {
                    join_path(&base, &name)
                };
                if let Some(session_id) = self.remote_session_for(side) {
                    let service = self.service.clone();
                    let target_for_task = target;
                    let handle = crate::state::runtime().spawn(async move {
                        service
                            .sftp_create_file(&session_id, target_for_task)
                            .await
                            .map_err(|e| e.to_string())
                    });
                    self.run_remote_side_op(side.clone(), cx, handle, "create failed: {error}");
                } else {
                    let target_for_task = target;
                    self.run_local_side_op(side.clone(), cx, move |service| {
                        service
                            .local_create_file(&target_for_task)
                            .map_err(|e| e.to_string())
                    });
                }
                Ok(())
            }
            InputAction::FilerRename { side, from } => {
                let name = self.form.get("name").trim().to_string();
                if name.is_empty() {
                    return Err("Enter a new name".into());
                }
                let parent = if self.side_is_remote(side) {
                    remote_parent(from)
                } else {
                    local_parent(from)
                };
                let target = if self.side_is_remote(side) {
                    join_remote(&parent, &name)
                } else {
                    join_path(&parent, &name)
                };
                if let Some(session_id) = self.remote_session_for(side) {
                    let service = self.service.clone();
                    let from = from.clone();
                    let target_for_task = target;
                    let handle = crate::state::runtime().spawn(async move {
                        service
                            .sftp_rename(&session_id, from, target_for_task)
                            .await
                            .map_err(|e| e.to_string())
                    });
                    self.run_remote_side_op(side.clone(), cx, handle, "rename failed: {error}");
                } else {
                    let from_for_task = from.clone();
                    let target_for_task = target;
                    self.run_local_side_op(side.clone(), cx, move |service| {
                        service
                            .local_rename(&from_for_task, &target_for_task)
                            .map_err(|e| e.to_string())
                    });
                }
                Ok(())
            }
            _ => Err("Unsupported input action".into()),
        }
    }

    /// Debug-friendly payload used by settings export.
    pub fn settings_json(&self) -> serde_json::Value {
        self.settings.export_value()
    }

    pub fn open_input_dialog(
        &mut self,
        title: String,
        fields: Vec<InputField>,
        action: InputAction,
        defaults: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.form.clear();
        for field in &fields {
            self.form.set(&field.key, String::new());
        }
        for (key, value) in defaults {
            self.form.set(&key, value);
        }
        self.form.active = fields.first().map(|f| f.key.clone());
        self.dialog = Some(Dialog::Input(InputDialog {
            title,
            fields,
            action,
            error: None,
        }));
        self.focus_kind = crate::state::FocusKind::Dialog;
        cx.notify();
    }
}
