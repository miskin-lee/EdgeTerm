//! The front-end boundary for the session core.
//!
//! `session` reports output, state changes and authentication challenges
//! through [`session::EventSink`] and transfer progress through
//! [`session::ProgressSink`]. The pure-Rust GPUI build sends plain values over
//! a channel that the window's event loop drains and applies to its state.

use async_channel::{Sender, TrySendError};

use crate::model::AuthPrompt;
use crate::session::{EventSink, ProgressSink, TransferProgress};

/// Everything a background session or transfer wants the UI to observe.
#[derive(Debug, Clone)]
pub enum CoreEvent {
    /// Raw bytes read from a session (never empty), in arrival order.
    Output { id: String, data: Vec<u8> },
    /// A session came up or ended on its own.
    State {
        id: String,
        state: String,
        message: Option<String>,
    },
    /// A keyboard-interactive authentication round waiting for answers.
    AuthPrompt(AuthPrompt),
    /// Progress for a named transfer (or an unnamed background one).
    Progress {
        transfer: Option<String>,
        progress: TransferProgress,
    },
}

/// Delivers session events to the UI's event loop.
#[derive(Clone)]
pub struct ChannelHost {
    tx: Sender<CoreEvent>,
}

impl ChannelHost {
    pub fn new(tx: Sender<CoreEvent>) -> Self {
        Self { tx }
    }

    fn send(&self, event: CoreEvent) -> bool {
        if self.tx.is_closed() {
            return false;
        }
        match self.tx.try_send(event) {
            Ok(()) => true,
            // The UI is behind: wait for room instead of growing memory without
            // bound or dropping output on the floor. This is the backpressure
            // the session read loops and transfer progress rely on.
            Err(TrySendError::Full(event)) => self.tx.send_blocking(event).is_ok(),
            Err(TrySendError::Closed(_)) => false,
        }
    }
}

impl EventSink for ChannelHost {
    fn output(&self, id: &str, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.send(CoreEvent::Output {
            id: id.to_string(),
            data: bytes.to_vec(),
        });
    }

    fn state(&self, id: &str, state: &str, message: Option<String>) {
        self.send(CoreEvent::State {
            id: id.to_string(),
            state: state.to_string(),
            message,
        });
    }

    fn auth_prompt(&self, prompt: &AuthPrompt) -> bool {
        self.send(CoreEvent::AuthPrompt(prompt.clone()))
    }
}

/// A progress sink that forwards to a callback; used by the local file
/// operations and by transfers started from the UI.
pub struct CallbackProgress<F>(pub F);

impl<F: Fn(TransferProgress) + Send + Sync> ProgressSink for CallbackProgress<F> {
    fn send(&self, progress: TransferProgress) {
        (self.0)(progress);
    }
}

/// Sends progress as [`CoreEvent::Progress`], tagged with an optional
/// transfer id so the Filer can attribute it to a row.
pub struct EventProgress {
    host: ChannelHost,
    transfer: Option<String>,
}

impl EventProgress {
    pub fn new(host: ChannelHost, transfer: Option<String>) -> Self {
        Self { host, transfer }
    }
}

impl ProgressSink for EventProgress {
    fn send(&self, progress: TransferProgress) {
        self.host.send(CoreEvent::Progress {
            transfer: self.transfer.clone(),
            progress,
        });
    }
}
