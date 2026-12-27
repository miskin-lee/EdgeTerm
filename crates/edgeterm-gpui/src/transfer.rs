//! Shared plumbing for the terminal file-transfer protocols (XMODEM and
//! ZMODEM): chunked local file I/O through the core bridge, progress
//! formatting and the notice events the terminal consumes.

use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};

use edgeterm_core::app::AppService;

/// Application-level chunk for local file I/O across the bridge.
pub const FILE_CHUNK_SIZE: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferNoticeKind {
    Active,
    Success,
    Error,
}

/// Events a transfer task sends back to the UI thread.
#[derive(Clone, Debug)]
pub enum TransferEvent {
    Notice {
        session_id: String,
        message: String,
        kind: TransferNoticeKind,
    },
    /// Bytes that belong to the terminal (held output released by a canceled
    /// dialog, or input that arrived after a transfer ended).
    ToTerminal { session_id: String, bytes: Vec<u8> },
    /// A ZMODEM receiver parsed a file offer and needs a save path.
    ZmodemOffer {
        session_id: String,
        name: String,
        size: Option<u64>,
        respond: async_channel::Sender<Option<String>>,
    },
    /// A ZMODEM sender session started and needs files to offer.
    ZmodemPickFiles {
        session_id: String,
        respond: async_channel::Sender<Vec<String>>,
    },
    /// Close a transfer file dialog opened for this session.
    CloseTransferDialog { session_id: String },
    /// The session's transfer activity changed (notices may not change).
    SessionChanged { session_id: String },
}

pub fn format_progress(transferred: u64, total: Option<u64>) -> String {
    match total {
        None | Some(0) => format_bytes(transferred),
        Some(total) => {
            let percent = ((transferred as f64 / total as f64) * 100.0)
                .floor()
                .min(100.0) as u64;
            format!(
                "{percent}% ({} / {})",
                format_bytes(transferred),
                format_bytes(total)
            )
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let units = ["KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64 / 1024.0;
    let mut unit = units[0];
    for next in &units[1..] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if value >= 10.0 {
        format!("{value:.1} {unit}")
    } else {
        format!("{value:.2} {unit}")
    }
}

/// Reads a local file in FILE_CHUNK_SIZE pieces, keeping the current chunk so
/// small protocol blocks cost one bridge round trip per megabyte.
pub struct ChunkedFileReader {
    path: String,
    size: u64,
    service: Arc<AppService>,
    cache: tokio::sync::Mutex<ChunkCache>,
}

struct ChunkCache {
    offset: u64,
    data: Vec<u8>,
}

impl ChunkedFileReader {
    pub fn new(service: Arc<AppService>, path: String, size: u64) -> Self {
        Self {
            path,
            size,
            service,
            cache: tokio::sync::Mutex::new(ChunkCache {
                offset: 0,
                data: Vec::new(),
            }),
        }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub async fn read(&self, offset: u64, length: usize) -> Result<Vec<u8>, String> {
        if length > FILE_CHUNK_SIZE {
            return Err(format!(
                "read of {length} bytes exceeds the {FILE_CHUNK_SIZE}-byte chunk"
            ));
        }
        if offset >= self.size || length == 0 {
            return Ok(Vec::new());
        }
        let end = (offset + length as u64).min(self.size);
        let mut cache = self.cache.lock().await;
        if offset < cache.offset || end > cache.offset + cache.data.len() as u64 {
            self.load(offset, &mut cache).await?;
            if end > cache.offset + cache.data.len() as u64 {
                return Err("the file ended before its reported size".into());
            }
        }
        let start = (offset - cache.offset) as usize;
        let stop = (end - cache.offset) as usize;
        Ok(cache.data[start..stop].to_vec())
    }

    async fn load(&self, offset: u64, cache: &mut ChunkCache) -> Result<(), String> {
        let requested = (FILE_CHUNK_SIZE as u64).min(self.size - offset) as u32;
        let encoded = self
            .service
            .zmodem_read_chunk(&self.path, offset, requested)
            .await
            .map_err(|error| error.to_string())?;
        let data = B64
            .decode(encoded)
            .map_err(|error| format!("invalid chunk encoding: {error}"))?;
        cache.offset = offset;
        cache.data = data;
        Ok(())
    }
}

/// Streams received bytes into a local file FILE_CHUNK_SIZE at a time.
pub struct BufferedFileWriter {
    path: String,
    service: Arc<AppService>,
    buffer: Vec<u8>,
    scheduled: u64,
    error: Option<String>,
}

impl BufferedFileWriter {
    pub fn new(service: Arc<AppService>, path: String) -> Self {
        Self {
            path,
            service,
            buffer: Vec::new(),
            scheduled: 0,
            error: None,
        }
    }

    pub async fn push(&mut self, bytes: &[u8]) -> Result<(), String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        self.buffer.extend_from_slice(bytes);
        while self.buffer.len() >= FILE_CHUNK_SIZE {
            let rest = self.buffer.split_off(FILE_CHUNK_SIZE);
            let chunk = std::mem::replace(&mut self.buffer, rest);
            if let Err(error) = self.write_chunk(&chunk).await {
                self.buffer.clear();
                return Err(error);
            }
        }
        Ok(())
    }

    async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), String> {
        let encoded = B64.encode(chunk);
        let offset = self.scheduled;
        if let Err(error) = self
            .service
            .zmodem_write_chunk(&self.path, offset, &encoded)
            .await
        {
            let message = error.to_string();
            self.error = Some(message.clone());
            return Err(message);
        }
        self.scheduled += chunk.len() as u64;
        Ok(())
    }

    /// Bytes flushed to disk so far.
    pub fn written(&self) -> u64 {
        self.scheduled
    }

    /// Flushes what is buffered, truncates the file to it and returns its size.
    pub async fn finish(&mut self) -> Result<u64, String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if !self.buffer.is_empty() {
            let rest = std::mem::take(&mut self.buffer);
            self.write_chunk(&rest).await?;
        }
        self.service
            .zmodem_finish_file(&self.path, self.scheduled)
            .await
            .map_err(|error| error.to_string())?;
        Ok(self.scheduled)
    }
}

/// Localizes a diagnostic string from the transfer layer or core service.
///
/// Exact translation keys cover every message this layer emits itself; the
/// small pattern table covers core I/O errors that embed a path, size or inner
/// detail. Anything still unrecognized is an external technical detail and is
/// returned unchanged.
pub fn localize_detail(language: &crate::i18n::LanguageContext, raw: &str) -> String {
    let translated = language.t(raw);
    if translated != raw {
        return translated;
    }
    if let Some(rest) = raw.strip_prefix("read of ")
        && let Some((length, rest)) = rest.split_once(" bytes exceeds the ")
        && let Some(size) = rest.strip_suffix("-byte chunk")
    {
        return language.translate(
            "read of {length} bytes exceeds the {size}-byte chunk",
            &[("length", length), ("size", size)],
        );
    }
    if let Some(path) = raw.strip_prefix("not a regular file: ") {
        return language.translate("not a regular file: {path}", &[("path", path)]);
    }
    if let Some(path) = raw.strip_prefix("refusing to write through the link at ") {
        return language.translate(
            "refusing to write through the link at {path}",
            &[("path", path)],
        );
    }
    if let Some(path) = raw.strip_prefix("file has no usable name: ") {
        return language.translate("file has no usable name: {path}", &[("path", path)]);
    }
    if let Some(rest) = raw.strip_prefix("ZMODEM write chunk exceeds ")
        && let Some(size) = rest.strip_suffix(" bytes")
    {
        return language.translate(
            "ZMODEM write chunk exceeds {size} bytes",
            &[("size", size)],
        );
    }
    if let Some(rest) = raw.strip_prefix("ZMODEM read length must be between 1 and ")
        && let Some(size) = rest.strip_suffix(" bytes")
    {
        return language.translate(
            "ZMODEM read length must be between 1 and {size} bytes",
            &[("size", size)],
        );
    }
    if let Some(error) = raw.strip_prefix("invalid chunk encoding: ") {
        return language.translate(
            "invalid chunk encoding: {error}",
            &[("error", error)],
        );
    }
    if let Some(error) = raw.strip_prefix("local folder preparation failed: ") {
        return language.translate(
            "local folder preparation failed: {error}",
            &[("error", error)],
        );
    }
    if let Some(error) = raw.strip_prefix("local file commit failed: ") {
        return language.translate("local file commit failed: {error}", &[("error", error)]);
    }
    if let Some(error) = raw.strip_prefix("local folder scan failed: ") {
        return language.translate("local folder scan failed: {error}", &[("error", error)]);
    }
    if let Some(path) = raw.strip_prefix("local path is not a regular file: ") {
        return language.translate(
            "local path is not a regular file: {path}",
            &[("path", path)],
        );
    }
    if let Some(path) = raw.strip_prefix("invalid transfer target: ") {
        return language.translate("invalid transfer target: {path}", &[("path", path)]);
    }
    raw.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_byte_counts_like_the_web_view() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.00 KiB");
        assert_eq!(format_bytes(10 * 1024), "10.0 KiB");
        assert_eq!(format_bytes(1536 * 1024), "1.50 MiB");
    }

    #[test]
    fn formats_progress_with_and_without_total() {
        assert_eq!(format_progress(512, None), "512 B");
        assert_eq!(format_progress(512, Some(0)), "512 B");
        assert_eq!(format_progress(512, Some(1024)), "50% (512 B / 1.00 KiB)");
    }
}
