//! XMODEM, XMODEM-CRC and XMODEM-1K over a terminal session.
//!
//! Unlike ZMODEM there is no handshake a sentry could detect: the receiver
//! opens by asking for the first block, and until then the byte stream is
//! ordinary terminal output. The user therefore starts a transfer explicitly
//! (Session → File Transfer), after starting the other side (`rx` / `sx`, a
//! bootloader's `loadx`, …) in the terminal. XmodemTransfer is the protocol
//! itself over an abstract link, exercised by tests with two ends in memory;
//! XmodemController adds the file dialogs' follow-up, local file I/O and the
//! notices, and is what the terminal drives.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use edgeterm_core::app::{AppService, runtime};

use crate::transfer::{
    BufferedFileWriter, ChunkedFileReader, TransferEvent, TransferNoticeKind, format_bytes,
    format_progress,
};

const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const EOT: u8 = 0x04;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;
/// `C`: the receiver asks for CRC-16 blocks (XMODEM-CRC / -1K).
const CRC_REQUEST: u8 = 0x43;
/// `G`: the receiver asks for YMODEM-G streaming, which has no ACKs.
const STREAMING_REQUEST: u8 = 0x47;
/// ^Z, the traditional padding of a short last block.
const PAD: u8 = 0x1a;
const BACKSPACE: u8 = 0x08;

/// Retry budget for a single block, and for the handshake, before giving up.
const MAX_ERRORS: u32 = 10;
/// `sx -k` sends the tail of a file in 128-byte blocks once no more than this
/// many bytes remain: 1K blocks would mostly be padding by then.
const SHORT_TAIL_BYTES: u64 = 896;

fn cancel_sequence() -> Vec<u8> {
    let mut bytes = vec![CAN; 8];
    bytes.extend(std::iter::repeat_n(BACKSPACE, 8));
    bytes
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XmodemBlockSize {
    B128,
    B1024,
}

impl XmodemBlockSize {
    pub fn bytes(self) -> usize {
        match self {
            XmodemBlockSize::B128 => 128,
            XmodemBlockSize::B1024 => 1024,
        }
    }

    pub fn from_bytes(bytes: usize) -> Self {
        if bytes == 1024 {
            XmodemBlockSize::B1024
        } else {
            XmodemBlockSize::B128
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckMode {
    Crc,
    Checksum,
}

#[derive(Clone, Debug)]
pub struct XmodemTiming {
    pub crc_request_ms: u64,
    pub crc_requests: u32,
    pub block_ms: u64,
    pub inter_byte_ms: u64,
    pub purge_quiet_ms: u64,
    pub crc_probe_ms: u64,
    pub handshake_ms: u64,
}

impl Default for XmodemTiming {
    fn default() -> Self {
        Self {
            crc_request_ms: 3_000,
            crc_requests: 3,
            block_ms: 10_000,
            inter_byte_ms: 2_000,
            purge_quiet_ms: 1_000,
            crc_probe_ms: 300,
            handshake_ms: 60_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferError {
    /// This side gave up: the user canceled, or a local error stopped it.
    Canceled(String),
    /// The other side sent CANs.
    PeerCanceled,
    Timeout,
    Failed(String),
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransferError::Canceled(message) => write!(f, "{message}"),
            TransferError::PeerCanceled => write!(f, "the other side canceled the transfer"),
            TransferError::Timeout => write!(f, "timeout"),
            TransferError::Failed(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for TransferError {}

/// The transfer's bytes toward the peer; resolves once the transport took them.
pub trait XmodemLink: Send + Sync {
    fn send(&self, bytes: Vec<u8>) -> BoxFuture<'static, Result<(), TransferError>>;
}

impl<F> XmodemLink for F
where
    F: Fn(Vec<u8>) -> BoxFuture<'static, Result<(), TransferError>> + Send + Sync,
{
    fn send(&self, bytes: Vec<u8>) -> BoxFuture<'static, Result<(), TransferError>> {
        self(bytes)
    }
}

pub trait XmodemSource: Send + Sync {
    fn size(&self) -> u64;
    /// Bytes from `offset`, fewer than `length` only at the end of the file.
    fn read<'a>(
        &'a self,
        offset: u64,
        length: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, TransferError>>;
}

pub trait XmodemSink: Send + Sync {
    fn write<'a>(&'a self, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), TransferError>>;
}

/// CRC-16/XMODEM: polynomial 0x1021, no initial value, no reflection.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &byte in data {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub fn checksum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte))
}

/// One block: header, sequence, its complement, `size` data bytes (padded), check.
pub fn build_block(
    sequence: u8,
    data: &[u8],
    size: XmodemBlockSize,
    mode: CheckMode,
) -> Result<Vec<u8>, String> {
    let size_bytes = size.bytes();
    if data.len() > size_bytes {
        return Err(format!(
            "{} bytes do not fit a {size_bytes}-byte block",
            data.len()
        ));
    }
    let mut block = Vec::with_capacity(3 + size_bytes + 2);
    block.push(if size == XmodemBlockSize::B1024 {
        STX
    } else {
        SOH
    });
    block.push(sequence);
    block.push(!sequence);
    block.extend_from_slice(data);
    block.extend(std::iter::repeat_n(PAD, size_bytes - data.len()));
    let body = &block[3..3 + size_bytes];
    match mode {
        CheckMode::Crc => {
            let crc = crc16(body);
            block.push((crc >> 8) as u8);
            block.push(crc as u8);
        }
        CheckMode::Checksum => block.push(checksum(body)),
    }
    Ok(block)
}

struct InboxState {
    buf: VecDeque<u8>,
    closed: Option<TransferError>,
}

/// Inbound bytes with timed reads. One reader at a time.
#[derive(Clone)]
struct Inbox {
    state: Arc<Mutex<InboxState>>,
    notify: Arc<tokio::sync::Notify>,
}

impl Inbox {
    fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(InboxState {
                buf: VecDeque::new(),
                closed: None,
            })),
            notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    fn available(&self) -> usize {
        self.state.lock().buf.len()
    }

    fn push(&self, bytes: &[u8]) {
        // Kept even after close: what arrives once the transfer is over (the
        // remote prompt, say) belongs to the terminal; see `take_all`.
        if bytes.is_empty() {
            return;
        }
        self.state.lock().buf.extend(bytes);
        self.notify.notify_one();
    }

    fn drain(&self) {
        self.state.lock().buf.clear();
    }

    fn take_all(&self) -> Vec<u8> {
        let mut state = self.state.lock();
        state.buf.drain(..).collect()
    }

    fn take(&self, count: usize) -> Vec<u8> {
        let mut state = self.state.lock();
        let take = count.min(state.buf.len());
        state.buf.drain(..take).collect()
    }

    async fn read(&self, count: usize, timeout_ms: u64) -> Result<Vec<u8>, TransferError> {
        self.wait_for(count, timeout_ms).await?;
        Ok(self.take(count))
    }

    async fn wait_for(&self, count: usize, timeout_ms: u64) -> Result<(), TransferError> {
        let duration = Duration::from_millis(timeout_ms.max(1));
        loop {
            {
                let state = self.state.lock();
                if state.buf.len() >= count {
                    return match &state.closed {
                        Some(error) => Err(error.clone()),
                        None => Ok(()),
                    };
                }
                if let Some(error) = &state.closed {
                    return Err(error.clone());
                }
            }
            match tokio::time::timeout(duration, self.notify.notified()).await {
                Ok(()) => {}
                Err(_) => return Err(TransferError::Timeout),
            }
        }
    }

    fn close(&self, error: TransferError) {
        self.state.lock().closed = Some(error);
        self.notify.notify_one();
    }
}

/// One XMODEM transfer in either direction. Feed the peer's bytes to
/// `consume`; `send` / `receive` run the protocol to completion and return an
/// error on any failure, after telling the peer where that is due.
pub struct XmodemTransfer {
    inbox: Inbox,
    timing: XmodemTiming,
    link: Arc<dyn XmodemLink>,
    /// Why the transfer ended; set once, by `finish`.
    ended: Mutex<Option<TransferError>>,
    /// Consecutive CANs seen; two in a row mean the peer gave up.
    cancel_streak: Mutex<u32>,
}

impl XmodemTransfer {
    pub fn new(link: Arc<dyn XmodemLink>, timing: XmodemTiming) -> Self {
        Self::with_inbox(link, timing, Inbox::new())
    }

    fn with_inbox(link: Arc<dyn XmodemLink>, timing: XmodemTiming, inbox: Inbox) -> Self {
        Self {
            inbox,
            timing,
            link,
            ended: Mutex::new(None),
            cancel_streak: Mutex::new(0),
        }
    }

    pub fn consume(&self, bytes: &[u8]) {
        self.inbox.push(bytes);
    }

    pub fn has_ended(&self) -> bool {
        self.ended.lock().is_some()
    }

    /// Input the protocol did not consume, for the terminal: what came in
    /// after the transfer ended, and the tail of a failed one.
    pub fn leftover(&self) -> Vec<u8> {
        self.inbox.take_all()
    }

    /// Stops the transfer from this side: the peer is told with CANs.
    pub fn cancel(&self, message: &str) {
        self.finish(Some(TransferError::Canceled(message.to_string())), true);
    }

    /// Stops the transfer because of a local error; the peer is told.
    pub fn fail(&self, error: TransferError) {
        self.finish(Some(error), true);
    }

    /// Stops the transfer without telling the peer (the session is gone).
    pub fn abandon(&self, message: &str) {
        self.finish(Some(TransferError::Failed(message.to_string())), false);
    }

    fn set_cancel_streak(&self, value: u32) {
        *self.cancel_streak.lock() = value;
    }

    fn note_cancel(&self, byte: u8) -> Result<(), TransferError> {
        if byte != CAN {
            self.set_cancel_streak(0);
            return Ok(());
        }
        let mut streak = self.cancel_streak.lock();
        *streak += 1;
        if *streak >= 2 {
            return Err(TransferError::PeerCanceled);
        }
        Ok(())
    }

    /// Sends `source` as one file, in `block_size` blocks while the receiver
    /// asks for CRC. Resolves after the receiver has acknowledged the EOT.
    pub async fn send<F>(
        &self,
        source: &dyn XmodemSource,
        block_size: XmodemBlockSize,
        mut on_progress: F,
    ) -> Result<(), TransferError>
    where
        F: FnMut(u64) + Send,
    {
        match self.send_inner(source, block_size, &mut on_progress).await {
            Ok(()) => Ok(()),
            Err(error) => Err(self.fail_with(error)),
        }
    }

    async fn send_inner(
        &self,
        source: &dyn XmodemSource,
        block_size: XmodemBlockSize,
        on_progress: &mut (dyn FnMut(u64) + Send),
    ) -> Result<(), TransferError> {
        let mode = self.await_receiver().await?;
        // Plain (checksum) XMODEM predates 1K blocks; a receiver that asks
        // for checksums may not know the STX header.
        let preferred = if mode == CheckMode::Checksum {
            XmodemBlockSize::B128
        } else {
            block_size
        };
        let mut offset = 0u64;
        let mut sequence: u8 = 1;
        let total = source.size();
        while offset < total {
            let remaining = total - offset;
            let size = if preferred == XmodemBlockSize::B1024 && remaining <= SHORT_TAIL_BYTES {
                XmodemBlockSize::B128
            } else {
                preferred
            };
            let data = source.read(offset, size.bytes()).await?;
            if data.is_empty() {
                return Err(TransferError::Failed(
                    "the file ended before its reported size".into(),
                ));
            }
            let block = build_block(sequence, &data, size, mode).map_err(TransferError::Failed)?;
            self.deliver(&block, sequence == 1).await?;
            offset += data.len() as u64;
            sequence = sequence.wrapping_add(1);
            on_progress(offset);
        }
        self.deliver(&[EOT], false).await?;
        self.finish(None, false);
        Ok(())
    }

    /// Receives one file into `sink`; resolves with the byte count, padding
    /// included (XMODEM carries no file size). Asks for CRC first and falls
    /// back to checksums for senders that never learned `C`; the check mode is
    /// settled by the first block that arrives, whichever was asked for.
    pub async fn receive<F>(
        &self,
        sink: &dyn XmodemSink,
        mut on_progress: F,
    ) -> Result<u64, TransferError>
    where
        F: FnMut(u64) + Send,
    {
        match self.receive_inner(sink, &mut on_progress).await {
            Ok(received) => Ok(received),
            Err(error) => Err(self.fail_with(error)),
        }
    }

    async fn retry(
        &self,
        problem: &str,
        errors: &mut u32,
        mode: Option<CheckMode>,
        handshake: u8,
        request: &mut Option<u8>,
    ) -> Result<(), TransferError> {
        self.purge().await?;
        *errors += 1;
        if *errors >= MAX_ERRORS {
            return Err(TransferError::Failed(problem.to_string()));
        }
        *request = Some(if mode.is_none() { handshake } else { NAK });
        Ok(())
    }

    async fn receive_inner(
        &self,
        sink: &dyn XmodemSink,
        on_progress: &mut (dyn FnMut(u64) + Send),
    ) -> Result<u64, TransferError> {
        let timing = &self.timing;
        let mut mode: Option<CheckMode> = None;
        let mut handshake = CRC_REQUEST;
        let mut crc_requests = 0u32;
        let mut errors = 0u32;
        let mut expected: u8 = 1;
        let mut received = 0u64;
        // The byte to send before the next wait; None after ignored input.
        let mut request: Option<u8> = Some(handshake);

        loop {
            if let Some(byte) = request {
                self.write(&[byte]).await?;
            }

            let header = {
                let timeout_ms = if mode.is_none() && handshake == CRC_REQUEST {
                    timing.crc_request_ms
                } else {
                    timing.block_ms
                };
                match self.inbox.read(1, timeout_ms).await {
                    Ok(bytes) => bytes[0],
                    Err(TransferError::Timeout) => {
                        if mode.is_none() && handshake == CRC_REQUEST {
                            crc_requests += 1;
                            if crc_requests >= timing.crc_requests {
                                handshake = NAK;
                            }
                        }
                        errors += 1;
                        if errors >= MAX_ERRORS {
                            return Err(TransferError::Failed(if mode.is_none() {
                                "no sender answered (start sx or the device's XMODEM send first)"
                                    .into()
                            } else {
                                "the sender stopped responding".into()
                            }));
                        }
                        request = Some(if mode.is_none() { handshake } else { NAK });
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            };

            let size = if header == SOH {
                XmodemBlockSize::B128
            } else if header == STX {
                XmodemBlockSize::B1024
            } else if header == EOT {
                self.write(&[ACK]).await?;
                self.finish(None, false);
                return Ok(received);
            } else {
                self.note_cancel(header)?;
                if mode.is_none() {
                    // Echo of the command line, a banner: not the sender yet.
                    request = None;
                } else {
                    self.retry(
                        "too much line noise",
                        &mut errors,
                        mode,
                        handshake,
                        &mut request,
                    )
                    .await?;
                }
                continue;
            };
            self.set_cancel_streak(0);
            let size_bytes = size.bytes();

            // Sequence, complement, data and the first check byte; a CRC block
            // has a second one, which settles the mode on the first block.
            let fixed = match self
                .inbox
                .read(2 + size_bytes + 1, timing.inter_byte_ms)
                .await
            {
                Ok(bytes) => bytes,
                Err(TransferError::Timeout) => {
                    self.retry(
                        "the sender kept sending incomplete blocks",
                        &mut errors,
                        mode,
                        handshake,
                        &mut request,
                    )
                    .await?;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let mut second_check: Option<u8> = None;
            if mode != Some(CheckMode::Checksum) {
                let probe_ms = if mode == Some(CheckMode::Crc) {
                    timing.inter_byte_ms
                } else {
                    timing.crc_probe_ms
                };
                match self.inbox.read(1, probe_ms).await {
                    Ok(bytes) => second_check = Some(bytes[0]),
                    Err(TransferError::Timeout) if mode != Some(CheckMode::Crc) => {}
                    Err(TransferError::Timeout) => {
                        self.retry(
                            "the sender kept sending incomplete blocks",
                            &mut errors,
                            mode,
                            handshake,
                            &mut request,
                        )
                        .await?;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }

            let sequence = fixed[0];
            let data = &fixed[2..2 + size_bytes];
            let first_check = fixed[2 + size_bytes];
            let block_mode = if second_check.is_some() {
                CheckMode::Crc
            } else {
                CheckMode::Checksum
            };
            let valid = fixed[1] == !sequence
                && match block_mode {
                    CheckMode::Crc => {
                        crc16(data)
                            == (((first_check as u16) << 8) | second_check.unwrap_or(0) as u16)
                    }
                    CheckMode::Checksum => checksum(data) == first_check,
                };
            if !valid {
                self.retry(
                    "too many corrupted blocks",
                    &mut errors,
                    mode,
                    handshake,
                    &mut request,
                )
                .await?;
                continue;
            }
            if mode.is_none() {
                mode = Some(block_mode);
            }

            if sequence == expected {
                sink.write(data.to_vec()).await?;
                received += size_bytes as u64;
                expected = expected.wrapping_add(1);
                errors = 0;
                on_progress(received);
            } else if sequence == expected.wrapping_sub(1) && received > 0 {
                // Our ACK was lost and the sender repeated the block.
            } else if sequence == 0 && expected == 1 {
                return Err(TransferError::Failed(
                    "the sender is using YMODEM (it sent a file header block); only XMODEM is supported"
                        .into(),
                ));
            } else {
                return Err(TransferError::Failed(format!(
                    "block sequence error: expected {expected}, received {sequence}"
                )));
            }
            request = Some(ACK);
        }
    }

    /// Waits for the receiver's opening request and returns the mode it asked for.
    async fn await_receiver(&self) -> Result<CheckMode, TransferError> {
        let deadline = Instant::now() + Duration::from_millis(self.timing.handshake_ms);
        let mut mode: Option<CheckMode> = None;
        // Keep reading while bytes are at hand: a receiver that gave up on CRC
        // while the file dialog was open has moved on to NAK, and the latest
        // request is the one it still means.
        loop {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;
            if remaining == 0 && self.inbox.available() == 0 {
                return Err(TransferError::Failed(
                    "no receiver asked for the file (start rx or the device's XMODEM receive first)"
                        .into(),
                ));
            }
            let byte = match self.inbox.read(1, remaining.max(1)).await {
                Ok(bytes) => bytes[0],
                Err(TransferError::Timeout) => {
                    return Err(TransferError::Failed(
                        "no receiver asked for the file (start rx or the device's XMODEM receive first)"
                            .into(),
                    ));
                }
                Err(error) => return Err(error),
            };
            if byte == CRC_REQUEST {
                mode = Some(CheckMode::Crc);
            } else if byte == NAK {
                mode = Some(CheckMode::Checksum);
            } else if byte == STREAMING_REQUEST {
                return Err(TransferError::Failed(
                    "the receiver asked for YMODEM-G streaming, which is not supported".into(),
                ));
            } else {
                self.note_cancel(byte)?;
            }
            if mode.is_some() && self.inbox.available() == 0 {
                break;
            }
        }
        self.set_cancel_streak(0);
        Ok(mode.expect("loop breaks only with a mode"))
    }

    /// Sends `packet` until the receiver acknowledges it.
    async fn deliver(&self, packet: &[u8], first_block: bool) -> Result<(), TransferError> {
        let mut errors = 0u32;
        loop {
            self.write(packet).await?;
            let reply = self.await_reply(first_block).await?;
            if reply == Some(ACK) {
                return Ok(());
            }
            // NAK, or silence: send it again.
            errors += 1;
            if errors >= MAX_ERRORS {
                return Err(TransferError::Failed(
                    if reply.is_none() {
                        "the receiver stopped responding"
                    } else {
                        "the receiver rejected the block too many times"
                    }
                    .into(),
                ));
            }
        }
    }

    /// ACK, NAK, or None on timeout. A repeated `C` from a receiver still
    /// opening counts as a NAK for the first block only; anything else is
    /// noise, apart from CANs.
    async fn await_reply(&self, first_block: bool) -> Result<Option<u8>, TransferError> {
        let deadline = Instant::now() + Duration::from_millis(self.timing.block_ms);
        loop {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;
            if remaining == 0 {
                return Ok(None);
            }
            let byte = match self.inbox.read(1, remaining).await {
                Ok(bytes) => bytes[0],
                Err(TransferError::Timeout) => return Ok(None),
                Err(error) => return Err(error),
            };
            if byte == ACK || byte == NAK {
                self.set_cancel_streak(0);
                return Ok(Some(byte));
            }
            if byte == CRC_REQUEST && first_block {
                self.set_cancel_streak(0);
                return Ok(Some(NAK));
            }
            self.note_cancel(byte)?;
        }
    }

    /// Discards input until the line has been quiet for a while.
    async fn purge(&self) -> Result<(), TransferError> {
        loop {
            self.inbox.drain();
            match self.inbox.wait_for(1, self.timing.purge_quiet_ms).await {
                Err(TransferError::Timeout) => return Ok(()),
                Err(error) => return Err(error),
                Ok(()) => {}
            }
        }
    }

    async fn write(&self, bytes: &[u8]) -> Result<(), TransferError> {
        if let Some(ended) = self.ended.lock().clone() {
            return Err(ended);
        }
        self.link.send(bytes.to_vec()).await
    }

    fn fail_with(&self, error: TransferError) -> TransferError {
        // A peer that canceled does not need CANs back; a transfer that was
        // already finished (canceled, abandoned) has done its notifying.
        let notify_peer = !matches!(error, TransferError::PeerCanceled);
        self.finish(Some(error.clone()), notify_peer);
        error
    }

    fn finish(&self, error: Option<TransferError>, notify_peer: bool) {
        let ended = {
            let mut guard = self.ended.lock();
            if guard.is_some() {
                return;
            }
            let value = error.unwrap_or_else(|| TransferError::Canceled("transfer ended".into()));
            *guard = Some(value.clone());
            value
        };
        self.inbox.close(ended);
        if notify_peer {
            let link = self.link.clone();
            runtime().spawn(async move {
                let _ = link.send(cancel_sequence()).await;
            });
        }
    }
}

/// Drives one XMODEM transfer for a terminal: local file I/O, notices and the
/// byte stream ownership while a transfer runs.
#[derive(Clone)]
pub struct XmodemController {
    session_id: String,
    service: Arc<AppService>,
    events: async_channel::Sender<TransferEvent>,
    language: crate::i18n::LanguageContext,
    inner: Arc<Mutex<ControllerInner>>,
}

struct ControllerInner {
    transfer: Option<Arc<XmodemTransfer>>,
    /// Output held back while a file dialog is open. A receiver's opening
    /// requests arrive then, and can be acted on right away instead of
    /// waiting for its next retry; if the dialog is canceled, the bytes go on
    /// to the terminal as if nothing had happened.
    held: Option<Vec<Vec<u8>>>,
    disposed: bool,
}

impl XmodemController {
    pub fn new(
        service: Arc<AppService>,
        session_id: String,
        events: async_channel::Sender<TransferEvent>,
        language: &str,
    ) -> Self {
        Self {
            session_id,
            service,
            events,
            language: crate::i18n::LanguageContext::new(language),
            inner: Arc::new(Mutex::new(ControllerInner {
                transfer: None,
                held: None,
                disposed: false,
            })),
        }
    }

    pub fn set_language(&self, language: &str) {
        self.language.set(language);
    }

    fn tr(&self, key: &str) -> String {
        self.language.t(key)
    }

    fn tr_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.language.translate(key, args)
    }

    fn localize_error(&self, raw: &str) -> String {
        crate::transfer::localize_detail(&self.language, raw)
    }

    fn localize_failure(&self, message: &str) -> String {
        if let Some(rest) = message.strip_prefix("block sequence error: expected ")
            && let Some((expected, received)) = rest.split_once(", received ")
        {
            return self.tr_args(
                "block sequence error: expected {expected}, received {received}",
                &[("expected", expected), ("received", received)],
            );
        }
        if let Some(rest) = message.strip_prefix("cannot write ")
            && let Some((name, error)) = rest.split_once(": ")
        {
            let detail = self.localize_error(error);
            return self.tr_args(
                "cannot write {name}: {error}",
                &[("name", name), ("error", detail.as_str())],
            );
        }
        if let Some((bytes, rest)) = message.split_once(" bytes do not fit a ")
            && let Some(size) = rest.strip_suffix("-byte block")
        {
            return self.tr_args(
                "{bytes} bytes do not fit a {size}-byte block",
                &[("bytes", bytes), ("size", size)],
            );
        }
        self.localize_error(message)
    }

    fn error_text(&self, error: &TransferError) -> String {
        match error {
            TransferError::PeerCanceled => self.tr("the other side canceled the transfer"),
            TransferError::Timeout => self.tr("timeout"),
            TransferError::Canceled(message) => self.localize_error(message),
            TransferError::Failed(message) => self.localize_failure(message),
        }
    }

    pub fn is_active(&self) -> bool {
        let inner = self.inner.lock();
        inner.transfer.is_some() || inner.held.is_some()
    }

    fn is_disposed(&self) -> bool {
        self.inner.lock().disposed
    }

    pub fn consume(&self, bytes: &[u8]) {
        let mut inner = self.inner.lock();
        if let Some(transfer) = &inner.transfer {
            transfer.consume(bytes);
        } else if let Some(held) = inner.held.as_mut() {
            held.push(bytes.to_vec());
        }
    }

    /// Cancels the running transfer; false when there is none to cancel.
    pub fn cancel(&self) -> bool {
        let transfer = self.inner.lock().transfer.clone();
        let Some(transfer) = transfer else {
            return false;
        };
        transfer.cancel("transfer canceled");
        true
    }

    /// The session ended under the transfer: fail it without CANs.
    pub fn session_ended(&self) {
        let transfer = self.inner.lock().transfer.clone();
        if let Some(transfer) = transfer {
            transfer.abandon("the session ended");
        }
    }

    pub fn dispose(&self) {
        let transfer = {
            let mut inner = self.inner.lock();
            inner.disposed = true;
            inner.held = None;
            inner.transfer.take()
        };
        if let Some(transfer) = transfer {
            transfer.abandon("the terminal was closed");
        }
    }

    /// Starts holding output back for a dialog; false when a transfer is on.
    pub fn begin(&self, label: &str) -> bool {
        let mut inner = self.inner.lock();
        if inner.disposed {
            return false;
        }
        if inner.transfer.is_some() || inner.held.is_some() {
            drop(inner);
            self.report(
                self.tr_args(
                    "{label}: a transfer is already running",
                    &[("label", label)],
                ),
                TransferNoticeKind::Error,
            );
            return false;
        }
        inner.held = Some(Vec::new());
        true
    }

    /// The dialog was canceled: the held output belongs to the terminal.
    pub fn release(&self) {
        let held = self.inner.lock().held.take();
        let disposed = self.inner.lock().disposed;
        if disposed {
            return;
        }
        if let Some(held) = held {
            for bytes in held {
                self.to_terminal(bytes);
            }
        }
    }

    fn activate(&self) -> Arc<XmodemTransfer> {
        let service = self.service.clone();
        let session_id = self.session_id.clone();
        let link_fn = move |bytes: Vec<u8>| -> BoxFuture<'static, Result<(), TransferError>> {
            let service = service.clone();
            let session_id = session_id.clone();
            Box::pin(async move {
                service
                    .write_session_bytes(&session_id, bytes)
                    .await
                    .map_err(|error| TransferError::Failed(error.to_string()))
            })
        };
        let link: Arc<dyn XmodemLink> = Arc::new(link_fn);
        let transfer = Arc::new(XmodemTransfer::new(link, XmodemTiming::default()));
        let mut inner = self.inner.lock();
        if let Some(held) = inner.held.take() {
            for bytes in held {
                transfer.consume(&bytes);
            }
        }
        inner.transfer = Some(transfer.clone());
        transfer
    }

    /// The transfer is over: the stream is the terminal's again.
    fn settle(&self, transfer: &Arc<XmodemTransfer>) {
        let leftover = {
            let mut inner = self.inner.lock();
            let current = inner
                .transfer
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, transfer));
            if !current {
                return;
            }
            inner.transfer = None;
            let disposed = inner.disposed;
            if disposed {
                return;
            }
            transfer.leftover()
        };
        if !leftover.is_empty() {
            self.to_terminal(leftover);
        }
    }

    /// Sends one local file, chosen in a dialog, in `block_size` blocks.
    pub async fn run_send(self, block_size: usize, path: String) {
        let label = if block_size == 1024 {
            "XMODEM-1K"
        } else {
            "XMODEM"
        };
        let info = match self.service.zmodem_file_info(&path).await {
            Ok(info) => info,
            Err(error) => {
                self.release();
                let detail = self.localize_error(&error.to_string());
                self.report(
                    self.tr_args(
                        "{label} failed: {error}",
                        &[("label", label), ("error", detail.as_str())],
                    ),
                    TransferNoticeKind::Error,
                );
                return;
            }
        };
        if self.is_disposed() {
            self.release();
            return;
        }

        let transfer = self.activate();
        self.report(
            self.tr_args(
                "{label}: waiting for the receiver to ask for {name}…",
                &[("label", label), ("name", &info.name)],
            ),
            TransferNoticeKind::Active,
        );
        let source = FileSource {
            reader: Arc::new(ChunkedFileReader::new(
                self.service.clone(),
                path,
                info.size,
            )),
        };
        let reporter = self.clone();
        let name = info.name.clone();
        let total = info.size;
        let mut last_report: Option<Instant> = None;
        let result = transfer
            .send(
                &source,
                XmodemBlockSize::from_bytes(block_size),
                move |sent| {
                    if sent != total
                        && last_report.is_some_and(|at| at.elapsed() < Duration::from_millis(50))
                    {
                        return;
                    }
                    last_report = Some(Instant::now());
                    let progress = format_progress(sent, Some(total));
                    reporter.report(
                        reporter.tr_args(
                            "{label} sending {name}: {progress}",
                            &[
                                ("label", label),
                                ("name", &name),
                                ("progress", progress.as_str()),
                            ],
                        ),
                        TransferNoticeKind::Active,
                    );
                },
            )
            .await;
        match result {
            Ok(()) => {
                let size = format_bytes(info.size);
                self.report(
                    self.tr_args(
                        "{label}: sent {name} ({size})",
                        &[("label", label), ("name", &info.name), ("size", size.as_str())],
                    ),
                    TransferNoticeKind::Success,
                );
            }
            Err(error) => self.report_failure(label, error),
        }
        self.settle(&transfer);
    }

    /// Receives one file into a location chosen in a dialog.
    pub async fn run_receive(self, target: String) {
        let label = "XMODEM";
        if let Err(error) = self.service.zmodem_create_file(&target).await {
            self.release();
            let detail = self.localize_error(&error.to_string());
            self.report(
                self.tr_args(
                    "{label} failed: {error}",
                    &[("label", label), ("error", detail.as_str())],
                ),
                TransferNoticeKind::Error,
            );
            return;
        }
        if self.is_disposed() {
            self.release();
            return;
        }

        let name = file_name(&target);
        let transfer = self.activate();
        self.report(
            self.tr_args(
                "{label}: waiting for the sender to start {name}…",
                &[("label", label), ("name", &name)],
            ),
            TransferNoticeKind::Active,
        );
        let sink = Arc::new(WriterSink {
            writer: tokio::sync::Mutex::new(BufferedFileWriter::new(self.service.clone(), target)),
        });
        let reporter = self.clone();
        let progress_name = name.clone();
        let mut last_report: Option<Instant> = None;
        let result = transfer
            .receive(sink.as_ref(), move |received| {
                if last_report.is_some_and(|at| at.elapsed() < Duration::from_millis(50)) {
                    return;
                }
                last_report = Some(Instant::now());
                let progress = format_bytes(received);
                reporter.report(
                    reporter.tr_args(
                        "{label} receiving {name}: {progress}",
                        &[
                            ("label", label),
                            ("name", &progress_name),
                            ("progress", progress.as_str()),
                        ],
                    ),
                    TransferNoticeKind::Active,
                );
            })
            .await;
        match result {
            Ok(_received) => match sink.writer.lock().await.finish().await {
                Ok(size) => {
                    let size = format_bytes(size);
                    self.report(
                        self.tr_args(
                            "{label}: received {name} ({size})",
                            &[("label", label), ("name", &name), ("size", size.as_str())],
                        ),
                        TransferNoticeKind::Success,
                    );
                }
                Err(error) => self.report_failure(
                    label,
                    TransferError::Failed(format!("cannot write {name}: {error}")),
                ),
            },
            Err(error) => self.report_failure(label, error),
        }
        self.settle(&transfer);
    }

    fn report_failure(&self, label: &str, error: TransferError) {
        if self.is_disposed() {
            return;
        }
        let detail = self.error_text(&error);
        match error {
            TransferError::Canceled(_) => self.report(
                self.tr_args(
                    "{label}: {message}",
                    &[("label", label), ("message", detail.as_str())],
                ),
                TransferNoticeKind::Success,
            ),
            _ => self.report(
                self.tr_args(
                    "{label} failed: {error}",
                    &[("label", label), ("error", detail.as_str())],
                ),
                TransferNoticeKind::Error,
            ),
        }
    }

    fn report(&self, message: String, kind: TransferNoticeKind) {
        if self.is_disposed() {
            return;
        }
        let _ = self.events.try_send(TransferEvent::Notice {
            session_id: self.session_id.clone(),
            message,
            kind,
        });
    }

    fn to_terminal(&self, bytes: Vec<u8>) {
        let _ = self.events.try_send(TransferEvent::ToTerminal {
            session_id: self.session_id.clone(),
            bytes,
        });
    }
}

struct FileSource {
    reader: Arc<ChunkedFileReader>,
}

impl XmodemSource for FileSource {
    fn size(&self) -> u64 {
        self.reader.size()
    }

    fn read<'a>(
        &'a self,
        offset: u64,
        length: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, TransferError>> {
        Box::pin(async move {
            self.reader
                .read(offset, length)
                .await
                .map_err(TransferError::Failed)
        })
    }
}

struct WriterSink {
    writer: tokio::sync::Mutex<BufferedFileWriter>,
}

impl XmodemSink for WriterSink {
    fn write<'a>(&'a self, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), TransferError>> {
        Box::pin(async move {
            let mut writer = self.writer.lock().await;
            writer.push(&bytes).await.map_err(TransferError::Failed)
        })
    }
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    fn fast() -> XmodemTiming {
        XmodemTiming {
            crc_request_ms: 30,
            crc_requests: 3,
            block_ms: 150,
            inter_byte_ms: 100,
            purge_quiet_ms: 20,
            crc_probe_ms: 30,
            handshake_ms: 150,
        }
    }

    fn bytes(length: usize, seed: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(length);
        let mut state = seed as u64;
        for _ in 0..length {
            state = (state.wrapping_mul(1103515245).wrapping_add(12345)) & 0x7fff_ffff;
            out.push((state >> 16) as u8);
        }
        out
    }

    struct VecSource {
        data: Vec<u8>,
    }

    impl XmodemSource for VecSource {
        fn size(&self) -> u64 {
            self.data.len() as u64
        }

        fn read<'a>(
            &'a self,
            offset: u64,
            length: usize,
        ) -> BoxFuture<'a, Result<Vec<u8>, TransferError>> {
            let start = offset as usize;
            let end = (start + length).min(self.data.len());
            let out = if start >= self.data.len() {
                Vec::new()
            } else {
                self.data[start..end].to_vec()
            };
            Box::pin(async move { Ok(out) })
        }
    }

    #[derive(Default)]
    struct Collector {
        data: Mutex<Vec<u8>>,
    }

    impl XmodemSink for Collector {
        fn write<'a>(&'a self, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), TransferError>> {
            Box::pin(async move {
                self.data.lock().extend_from_slice(&bytes);
                Ok(())
            })
        }
    }

    impl Collector {
        fn data(&self) -> Vec<u8> {
            self.data.lock().clone()
        }
    }

    type Tamper = Arc<dyn Fn(Vec<u8>, usize) -> Option<Vec<u8>> + Send + Sync>;

    struct Wire {
        sender: Arc<XmodemTransfer>,
        receiver: Arc<XmodemTransfer>,
        to_receiver: Arc<Mutex<Vec<Vec<u8>>>>,
        to_sender: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    impl Wire {
        fn new(sender_timing: XmodemTiming, receiver_timing: XmodemTiming) -> Self {
            Self::with_tamper(sender_timing, receiver_timing, None, None)
        }

        fn with_tamper(
            sender_timing: XmodemTiming,
            receiver_timing: XmodemTiming,
            tamper_to_receiver: Option<Tamper>,
            tamper_to_sender: Option<Tamper>,
        ) -> Self {
            let sender_inbox = Inbox::new();
            let receiver_inbox = Inbox::new();
            let to_receiver: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
            let to_sender: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));

            let log = to_receiver.clone();
            let inbox = receiver_inbox.clone();
            let sender_link = Arc::new(
                move |chunk: Vec<u8>| -> BoxFuture<'static, Result<(), TransferError>> {
                    let log = log.clone();
                    let inbox = inbox.clone();
                    let tamper = tamper_to_receiver.clone();
                    Box::pin(async move {
                        tokio::task::yield_now().await;
                        let index = {
                            let mut log = log.lock();
                            log.push(chunk.clone());
                            log.len() - 1
                        };
                        let delivered = match &tamper {
                            Some(tamper) => tamper(chunk, index),
                            None => Some(chunk),
                        };
                        if let Some(bytes) = delivered {
                            inbox.push(&bytes);
                        }
                        Ok(())
                    })
                },
            );

            let log = to_sender.clone();
            let inbox = sender_inbox.clone();
            let receiver_link = Arc::new(
                move |chunk: Vec<u8>| -> BoxFuture<'static, Result<(), TransferError>> {
                    let log = log.clone();
                    let inbox = inbox.clone();
                    let tamper = tamper_to_sender.clone();
                    Box::pin(async move {
                        tokio::task::yield_now().await;
                        let index = {
                            let mut log = log.lock();
                            log.push(chunk.clone());
                            log.len() - 1
                        };
                        let delivered = match &tamper {
                            Some(tamper) => tamper(chunk, index),
                            None => Some(chunk),
                        };
                        if let Some(bytes) = delivered {
                            inbox.push(&bytes);
                        }
                        Ok(())
                    })
                },
            );

            let sender = Arc::new(XmodemTransfer::with_inbox(
                sender_link,
                sender_timing,
                sender_inbox,
            ));
            let receiver = Arc::new(XmodemTransfer::with_inbox(
                receiver_link,
                receiver_timing,
                receiver_inbox,
            ));
            Self {
                sender,
                receiver,
                to_receiver,
                to_sender,
            }
        }

        fn block_headers(&self) -> Vec<u8> {
            self.to_receiver
                .lock()
                .iter()
                .filter(|chunk| chunk.first().is_some_and(|b| *b == SOH || *b == STX))
                .map(|chunk| chunk[0])
                .collect()
        }

        fn replies(&self) -> Vec<u8> {
            self.to_sender
                .lock()
                .iter()
                .filter(|chunk| chunk.len() == 1)
                .map(|chunk| chunk[0])
                .collect()
        }
    }

    fn padded(data: &[u8], total: usize) -> Vec<u8> {
        let mut out = vec![PAD; total];
        out[..data.len()].copy_from_slice(data);
        out
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    #[test]
    fn framing_checks() {
        assert_eq!(crc16(b"123456789"), 0x31c3);
        assert_eq!(crc16(&[]), 0);
        assert_eq!(checksum(&[0xff, 0x01, 0x02]), 0x02);

        let data = [1u8, 2, 3];
        let crc = build_block(1, &data, XmodemBlockSize::B128, CheckMode::Crc).unwrap();
        assert_eq!(crc.len(), 133);
        assert_eq!(&crc[..6], &[SOH, 1, 0xfe, 1, 2, 3]);
        assert_eq!(crc[6], PAD);
        assert_eq!(crc[130], PAD);
        assert_eq!(
            ((crc[131] as u16) << 8) | crc[132] as u16,
            crc16(&crc[3..131])
        );

        let sum = build_block(255, &data, XmodemBlockSize::B1024, CheckMode::Checksum).unwrap();
        assert_eq!(sum.len(), 1028);
        assert_eq!(&sum[..3], &[STX, 255, 0]);
        assert_eq!(sum[1027], checksum(&sum[3..1027]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn moves_a_file_in_crc_mode_with_padding() {
        let wire = Wire::new(fast(), fast());
        let file = bytes(1000, 1);
        let sink = Collector::default();
        let progress = Arc::new(Mutex::new(Vec::new()));
        let progress_for_task = progress.clone();
        let source = VecSource { data: file.clone() };
        let sender = wire.sender.clone();
        let receiver = wire.receiver.clone();
        let (sent, received) = tokio::join!(
            sender.send(&source, XmodemBlockSize::B128, move |sent| {
                progress_for_task.lock().push(sent);
            }),
            receiver.receive(&sink, |_| {}),
        );
        sent.unwrap();
        assert_eq!(received.unwrap(), 1024);
        assert_eq!(sink.data(), padded(&file, 1024));
        assert_eq!(wire.block_headers(), vec![SOH; 8]);
        assert_eq!(wire.replies()[0], CRC_REQUEST);
        assert!(!wire.replies().contains(&NAK));
        assert_eq!(wire.to_receiver.lock().last().unwrap(), &vec![EOT]);
        assert_eq!(progress.lock().last().copied(), Some(1000));
        assert!(
            wire.to_receiver
                .lock()
                .iter()
                .filter(|chunk| chunk.first() == Some(&SOH))
                .all(|chunk| chunk.len() == 133)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn uses_1k_blocks_and_short_tail_blocks() {
        let wire = Wire::new(fast(), fast());
        let file = bytes(2500, 7);
        let sink = Collector::default();
        let source = VecSource { data: file.clone() };
        let sender = wire.sender.clone();
        let receiver = wire.receiver.clone();
        let (sent, received) = tokio::join!(
            sender.send(&source, XmodemBlockSize::B1024, |_| {}),
            receiver.receive(&sink, |_| {}),
        );
        sent.unwrap();
        received.unwrap();
        assert_eq!(wire.block_headers(), vec![STX, STX, SOH, SOH, SOH, SOH]);
        assert_eq!(sink.data(), padded(&file, 2560));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sends_an_empty_file_as_a_bare_eot() {
        let wire = Wire::new(fast(), fast());
        let sink = Collector::default();
        let source = VecSource { data: Vec::new() };
        let sender = wire.sender.clone();
        let receiver = wire.receiver.clone();
        let (sent, received) = tokio::join!(
            sender.send(&source, XmodemBlockSize::B128, |_| {}),
            receiver.receive(&sink, |_| {}),
        );
        sent.unwrap();
        assert_eq!(received.unwrap(), 0);
        assert!(wire.block_headers().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn resends_a_block_the_receiver_rejected() {
        let corrupted = Arc::new(Mutex::new(false));
        let corrupted_for_tamper = corrupted.clone();
        let tamper: Tamper = Arc::new(move |chunk, _index| {
            if chunk[0] == SOH && chunk[1] == 2 && !*corrupted_for_tamper.lock() {
                *corrupted_for_tamper.lock() = true;
                let mut bad = chunk;
                bad[10] ^= 0xff;
                return Some(bad);
            }
            Some(chunk)
        });
        let wire = Wire::with_tamper(fast(), fast(), Some(tamper), None);
        let file = bytes(300, 3);
        let sink = Collector::default();
        let source = VecSource { data: file.clone() };
        let sender = wire.sender.clone();
        let receiver = wire.receiver.clone();
        let (sent, received) = tokio::join!(
            sender.send(&source, XmodemBlockSize::B128, |_| {}),
            receiver.receive(&sink, |_| {}),
        );
        sent.unwrap();
        received.unwrap();
        assert!(*corrupted.lock());
        assert_eq!(sink.data(), padded(&file, 384));
        assert!(wire.replies().contains(&NAK));
        assert_eq!(wire.block_headers(), vec![SOH; 4]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn repeats_a_block_whose_ack_was_lost() {
        let acks = Arc::new(Mutex::new(0u32));
        let dropped = Arc::new(Mutex::new(false));
        let acks_for_tamper = acks.clone();
        let dropped_for_tamper = dropped.clone();
        let tamper: Tamper = Arc::new(move |chunk, _index| {
            if chunk.len() == 1 && chunk[0] == ACK {
                let mut acks = acks_for_tamper.lock();
                *acks += 1;
                if *acks == 2 && !*dropped_for_tamper.lock() {
                    *dropped_for_tamper.lock() = true;
                    return None;
                }
            }
            Some(chunk)
        });
        let mut slow_receiver = fast();
        slow_receiver.block_ms = fast().block_ms * 4;
        let wire = Wire::with_tamper(fast(), slow_receiver, None, Some(tamper));
        let file = bytes(300, 5);
        let sink = Collector::default();
        let source = VecSource { data: file.clone() };
        let sender = wire.sender.clone();
        let receiver = wire.receiver.clone();
        let (sent, received) = tokio::join!(
            sender.send(&source, XmodemBlockSize::B128, |_| {}),
            receiver.receive(&sink, |_| {}),
        );
        sent.unwrap();
        received.unwrap();
        assert!(*dropped.lock());
        assert_eq!(sink.data(), padded(&file, 384));
        assert_eq!(wire.block_headers(), vec![SOH; 4]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn gives_up_after_the_peer_cancels() {
        let receiver_cell: Arc<Mutex<Option<Arc<XmodemTransfer>>>> = Arc::new(Mutex::new(None));
        let seen = Arc::new(Mutex::new(0u32));
        let cell = receiver_cell.clone();
        let tamper: Tamper = Arc::new(move |chunk, _index| {
            if chunk.first() == Some(&SOH) {
                let mut seen = seen.lock();
                *seen += 1;
                if *seen == 3
                    && let Some(receiver) = cell.lock().as_ref()
                {
                    receiver.cancel("stop");
                }
            }
            Some(chunk)
        });
        let wire = Wire::with_tamper(fast(), fast(), Some(tamper), None);
        *receiver_cell.lock() = Some(wire.receiver.clone());
        let file = bytes(1000, 9);
        let sink = Collector::default();
        let source = VecSource { data: file };
        let sender = wire.sender.clone();
        let receiver = wire.receiver.clone();
        let (sent, received) = tokio::join!(
            sender.send(&source, XmodemBlockSize::B128, |_| {}),
            receiver.receive(&sink, |_| {}),
        );
        assert_eq!(sent, Err(TransferError::PeerCanceled));
        assert_eq!(received, Err(TransferError::Canceled("stop".to_string())));
        settle().await;
        assert!(
            wire.to_sender
                .lock()
                .iter()
                .any(|chunk| chunk.first() == Some(&CAN))
        );
        assert!(
            !wire
                .to_receiver
                .lock()
                .iter()
                .any(|chunk| chunk.first() == Some(&CAN))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn fails_the_sender_when_no_receiver_asks() {
        let wire = Wire::new(fast(), fast());
        let source = VecSource { data: bytes(10, 1) };
        let error = wire
            .sender
            .send(&source, XmodemBlockSize::B128, |_| {})
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no receiver asked"));
        settle().await;
        assert!(
            wire.to_receiver
                .lock()
                .iter()
                .any(|chunk| chunk.first() == Some(&CAN))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stops_on_abandon_without_telling_the_peer() {
        let wire = Wire::new(fast(), fast());
        let receiver = wire.receiver.clone();
        let sink = Collector::default();
        let pending = receiver.receive(&sink, |_| {});
        tokio::time::sleep(Duration::from_millis(10)).await;
        receiver.abandon("the session ended");
        let error = pending.await.unwrap_err();
        assert_eq!(error.to_string(), "the session ended");
        settle().await;
        assert!(
            !wire
                .to_sender
                .lock()
                .iter()
                .any(|chunk| chunk.first() == Some(&CAN))
        );
    }

    fn checksum_peer_consume(
        chunk: &[u8],
        file: &[u8],
        log: &Mutex<Vec<u8>>,
        state: &Mutex<(usize, bool)>,
        inbox: &Inbox,
    ) {
        for &byte in chunk {
            log.lock().push(byte);
            let mut state = state.lock();
            if state.1 {
                continue;
            }
            if byte == NAK || byte == ACK {
                if byte == ACK {
                    state.0 += 1;
                }
                let block_index = state.0;
                let blocks = file.len().div_ceil(128);
                if block_index >= blocks {
                    state.1 = true;
                    inbox.push(&[EOT]);
                } else {
                    let start = block_index * 128;
                    let end = (start + 128).min(file.len());
                    let block = build_block(
                        (block_index + 1) as u8,
                        &file[start..end],
                        XmodemBlockSize::B128,
                        CheckMode::Checksum,
                    )
                    .unwrap();
                    inbox.push(&block);
                }
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn receives_from_a_checksum_only_sender() {
        let file = bytes(200, 11);
        let receiver_inbox = Inbox::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::new(Mutex::new((0usize, false)));
        let file_for_link = file.clone();
        let log_for_link = log.clone();
        let state_for_link = state.clone();
        let inbox_for_link = receiver_inbox.clone();
        let link = Arc::new(
            move |chunk: Vec<u8>| -> BoxFuture<'static, Result<(), TransferError>> {
                let file = file_for_link.clone();
                let log = log_for_link.clone();
                let state = state_for_link.clone();
                let inbox = inbox_for_link.clone();
                Box::pin(async move {
                    tokio::task::yield_now().await;
                    checksum_peer_consume(&chunk, &file, &log, &state, &inbox);
                    Ok(())
                })
            },
        );
        let receiver = XmodemTransfer::with_inbox(link, fast(), receiver_inbox);
        let sink = Collector::default();
        let received = receiver.receive(&sink, |_| {}).await.unwrap();
        assert_eq!(received, 256);
        assert_eq!(sink.data(), padded(&file, 256));
        let log = log.lock().clone();
        assert_eq!(&log[..3], &[CRC_REQUEST, CRC_REQUEST, CRC_REQUEST]);
        assert_eq!(log[3], NAK);
        assert_eq!(log.iter().filter(|&&b| b == NAK).count(), 1);
    }

    fn crc_receiver_consume(
        chunk: &[u8],
        pending: &Mutex<Vec<u8>>,
        expected: &Mutex<u8>,
        out: &Mutex<Vec<u8>>,
        inbox: &Inbox,
    ) {
        let mut pending_guard = pending.lock();
        pending_guard.extend_from_slice(chunk);
        loop {
            if pending_guard.is_empty() {
                return;
            }
            if pending_guard[0] == EOT {
                pending_guard.remove(0);
                inbox.push(&[ACK]);
                continue;
            }
            let size = if pending_guard[0] == STX { 1024 } else { 128 };
            let total = 3 + size + 2;
            if pending_guard.len() < total {
                return;
            }
            let block: Vec<u8> = pending_guard.drain(..total).collect();
            let data = &block[3..3 + size];
            let crc = ((block[3 + size] as u16) << 8) | block[4 + size] as u16;
            let mut expected_guard = expected.lock();
            if block[1] == *expected_guard && crc16(data) == crc {
                out.lock().extend_from_slice(data);
                *expected_guard = expected_guard.wrapping_add(1);
                inbox.push(&[ACK]);
            } else {
                inbox.push(&[NAK]);
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sends_1k_crc_blocks_to_a_receiver_that_opens_with_c() {
        let file = bytes(3000, 13);
        let sender_inbox = Inbox::new();
        let pending = Arc::new(Mutex::new(Vec::new()));
        let expected = Arc::new(Mutex::new(1u8));
        let out = Arc::new(Mutex::new(Vec::new()));
        let pending_for_link = pending.clone();
        let expected_for_link = expected.clone();
        let out_for_link = out.clone();
        let inbox_for_link = sender_inbox.clone();
        let link = Arc::new(
            move |chunk: Vec<u8>| -> BoxFuture<'static, Result<(), TransferError>> {
                let pending = pending_for_link.clone();
                let expected = expected_for_link.clone();
                let out = out_for_link.clone();
                let inbox = inbox_for_link.clone();
                Box::pin(async move {
                    tokio::task::yield_now().await;
                    crc_receiver_consume(&chunk, &pending, &expected, &out, &inbox);
                    Ok(())
                })
            },
        );
        let sender = XmodemTransfer::with_inbox(link, fast(), sender_inbox);
        sender.consume(&[CRC_REQUEST]);
        sender.consume(&[CRC_REQUEST]);
        let source = VecSource { data: file.clone() };
        sender
            .send(&source, XmodemBlockSize::B1024, |_| {})
            .await
            .unwrap();
        assert_eq!(*out.lock(), padded(&file, 3072));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn falls_back_to_128_byte_blocks_for_checksum_receivers() {
        let file = bytes(400, 17);
        let headers = Arc::new(Mutex::new(Vec::new()));
        let sender_inbox = Arc::new(Mutex::new(None::<Inbox>));
        let headers_for_link = headers.clone();
        let inbox_for_link = sender_inbox.clone();
        let link = Arc::new(
            move |chunk: Vec<u8>| -> BoxFuture<'static, Result<(), TransferError>> {
                let headers = headers_for_link.clone();
                let inbox = inbox_for_link.clone();
                Box::pin(async move {
                    tokio::task::yield_now().await;
                    let Some(inbox) = inbox.lock().clone() else {
                        return Ok(());
                    };
                    if chunk.first().is_some_and(|b| *b == SOH || *b == STX) {
                        headers.lock().push(chunk[0]);
                    }
                    if (chunk[0] == SOH && checksum(&chunk[3..131]) == chunk[131])
                        || chunk[0] == EOT
                    {
                        inbox.push(&[ACK]);
                    } else {
                        inbox.push(&[NAK]);
                    }
                    Ok(())
                })
            },
        );
        let sender = XmodemTransfer::new(link, fast());
        *sender_inbox.lock() = Some(sender.inbox.clone());
        sender.consume(&[CRC_REQUEST, NAK]);
        let source = VecSource { data: file };
        sender
            .send(&source, XmodemBlockSize::B1024, |_| {})
            .await
            .unwrap();
        assert_eq!(*headers.lock(), vec![SOH, SOH, SOH, SOH]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rejects_a_ymodem_batch_header() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let receiver_inbox = Arc::new(Mutex::new(None::<Inbox>));
        let sent_for_link = sent.clone();
        let inbox_for_link = receiver_inbox.clone();
        let link = Arc::new(
            move |chunk: Vec<u8>| -> BoxFuture<'static, Result<(), TransferError>> {
                let sent = sent_for_link.clone();
                let inbox = inbox_for_link.clone();
                Box::pin(async move {
                    tokio::task::yield_now().await;
                    sent.lock().push(chunk.clone());
                    if chunk[0] == CRC_REQUEST
                        && let Some(inbox) = inbox.lock().clone()
                    {
                        let block = build_block(
                            0,
                            b"name\0\x31\x32\x33",
                            XmodemBlockSize::B128,
                            CheckMode::Crc,
                        )
                        .unwrap();
                        inbox.push(&block);
                    }
                    Ok(())
                })
            },
        );
        let receiver = XmodemTransfer::new(link, fast());
        *receiver_inbox.lock() = Some(receiver.inbox.clone());
        let sink = Collector::default();
        let error = receiver.receive(&sink, |_| {}).await.unwrap_err();
        assert!(error.to_string().contains("YMODEM"));
        settle().await;
        assert!(sent.lock().iter().any(|chunk| chunk[0] == CAN));
    }
}
