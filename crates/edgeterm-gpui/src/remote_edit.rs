//! Remote files opened in a local application: the copy lives in a per-path
//! temp folder and every later save is uploaded back to the server.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_channel::Sender;
use edgeterm_core::app::AppService;

#[derive(Debug, Clone)]
pub enum RemoteEditStatus {
    Uploading,
    Synced,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct RemoteEditEvent {
    pub remote_path: String,
    pub name: String,
    pub status: RemoteEditStatus,
}

struct Watch {
    session_id: String,
    remote: String,
    local: PathBuf,
    stamp: Option<(SystemTime, u64)>,
}

struct Upload {
    session_id: String,
    remote: String,
    local: PathBuf,
    name: String,
    previous_stamp: Option<(SystemTime, u64)>,
    uploaded_stamp: (SystemTime, u64),
}

struct State {
    watches: Vec<Watch>,
}

/// Keeps the local copies of remote files in sync with their server paths.
#[derive(Clone)]
pub struct RemoteEdits {
    service: Arc<AppService>,
    events: Sender<RemoteEditEvent>,
    state: Arc<Mutex<State>>,
    started: Arc<Mutex<bool>>,
}

fn stamp_of(path: &std::path::Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl RemoteEdits {
    pub fn new(service: Arc<AppService>, events: Sender<RemoteEditEvent>) -> Self {
        Self {
            service,
            events,
            state: Arc::new(Mutex::new(State {
                watches: Vec::new(),
            })),
            started: Arc::new(Mutex::new(false)),
        }
    }

    /// Where a remote file opened in a local app is downloaded to. While the
    /// file is being watched this is the same path again, so reopening it
    /// refreshes the copy the editor already has.
    pub fn local_path(
        &self,
        lang: &str,
        session_id: &str,
        remote: &str,
        name: &str,
    ) -> Result<PathBuf, String> {
        let mut safe: String = name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | ' ' | '+') {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        while safe.contains("..") {
            safe = safe.replace("..", "_");
        }
        let dir = std::env::temp_dir()
            .join("EdgeTerm")
            .join("remote-edit")
            .join(format!(
                "{}-{:x}",
                short_session(session_id),
                path_hash(remote)
            ));
        std::fs::create_dir_all(&dir).map_err(|error| {
            crate::i18n::translate(
                lang,
                "Cannot create {dir}: {error}",
                &[
                    ("dir", &dir.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        })?;
        Ok(dir.join(safe))
    }

    /// Starts uploading `local` back to `remote` on every change.
    pub fn watch(&self, session_id: &str, remote: &str, local: PathBuf) {
        let stamp = stamp_of(&local);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.watches.retain(|watch| watch.local != local);
        state.watches.push(Watch {
            session_id: session_id.to_string(),
            remote: remote.to_string(),
            local,
            stamp,
        });
        // Keep the state lock while claiming the poller so it cannot observe
        // an empty list and exit just as a new watch is added.
        let should_spawn = {
            let mut started = self.started.lock().unwrap_or_else(|e| e.into_inner());
            if *started {
                false
            } else {
                *started = true;
                true
            }
        };
        drop(state);
        if should_spawn {
            self.spawn_poller();
        }
    }

    /// Stops watching every file opened from a session.
    pub fn stop_session(&self, session_id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.watches.retain(|watch| watch.session_id != session_id);
    }

    fn spawn_poller(&self) {
        let service = self.service.clone();
        let events = self.events.clone();
        let state = self.state.clone();
        let started = self.started.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(600));
                let has_changes = {
                    let state = state.lock().unwrap_or_else(|e| e.into_inner());
                    if state.watches.is_empty() {
                        let mut started = started.lock().unwrap_or_else(|e| e.into_inner());
                        *started = false;
                        return;
                    }
                    state.watches.iter().any(|watch| {
                        stamp_of(&watch.local).is_some_and(|current| Some(current) != watch.stamp)
                    })
                };
                if !has_changes {
                    continue;
                }
                // Slightly delayed writes settle before the upload; wait without
                // holding the state lock so watch/stop_session stay responsive.
                std::thread::sleep(Duration::from_millis(120));
                let uploads: Vec<_> = {
                    let state = state.lock().unwrap_or_else(|e| e.into_inner());
                    state
                        .watches
                        .iter()
                        .filter_map(|watch| {
                            let current = stamp_of(&watch.local)?;
                            if Some(current) == watch.stamp {
                                return None;
                            }
                            Some(Upload {
                                session_id: watch.session_id.clone(),
                                remote: watch.remote.clone(),
                                local: watch.local.clone(),
                                name: watch
                                    .local
                                    .file_name()
                                    .map(|name| name.to_string_lossy().to_string())
                                    .unwrap_or_default(),
                                previous_stamp: watch.stamp,
                                uploaded_stamp: current,
                            })
                        })
                        .collect()
                };
                for upload in uploads {
                    let _ = events.try_send(RemoteEditEvent {
                        remote_path: upload.remote.clone(),
                        name: upload.name.clone(),
                        status: RemoteEditStatus::Uploading,
                    });
                    let result = edgeterm_core::app::runtime().block_on(service.sftp_upload(
                        &upload.session_id,
                        upload.local.to_string_lossy().to_string(),
                        upload.remote.clone(),
                        Some("remote-edit".to_string()),
                    ));
                    let status = match result {
                        Ok(()) => {
                            // Only mark the uploaded revision as seen once the
                            // upload succeeded, so a failure is retried on the
                            // next poll. A write that landed during the upload
                            // stays newer than `uploaded_stamp`.
                            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(watch) = state.watches.iter_mut().find(|watch| {
                                watch.session_id == upload.session_id
                                    && watch.remote == upload.remote
                                    && watch.local == upload.local
                            }) && (watch.stamp == upload.previous_stamp
                                || watch.stamp == Some(upload.uploaded_stamp))
                            {
                                watch.stamp = Some(upload.uploaded_stamp);
                            }
                            RemoteEditStatus::Synced
                        }
                        Err(error) => RemoteEditStatus::Error(error.to_string()),
                    };
                    let _ = events.try_send(RemoteEditEvent {
                        remote_path: upload.remote,
                        name: upload.name,
                        status,
                    });
                }
            }
        });
    }
}

fn short_session(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(24)
        .collect();
    if cleaned.is_empty() {
        "session".into()
    } else {
        cleaned
    }
}

fn path_hash(path: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in path.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_path_stays_inside_the_session_folder() {
        let edits = RemoteEdits::new(AppService::new().0, async_channel::unbounded().0);
        let a = edits.local_path("en", "s1", "/etc/hosts", "hosts").unwrap();
        let b = edits.local_path("en", "s1", "/etc/hosts", "hosts").unwrap();
        assert_eq!(a, b);
        let other = edits.local_path("en", "s1", "/var/hosts", "hosts").unwrap();
        assert_ne!(a, other);
        let hostile = edits.local_path("en", "s1", "/tmp", "../escape").unwrap();
        assert!(hostile.starts_with(std::env::temp_dir().join("EdgeTerm")));
        assert!(!hostile.to_string_lossy().contains(".."));
    }
}
