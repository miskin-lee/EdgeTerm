//! Panic reports written where a user can find them (`src/crashReport.ts`).

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

pub const REPORT_FILE: &str = "crash-report.txt";

static PENDING_CRASH: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The last crash report not yet dismissed in the UI.
pub fn pending_crash() -> Option<String> {
    PENDING_CRASH.lock().ok().and_then(|slot| slot.clone())
}

pub fn clear_pending_crash() {
    if let Ok(mut slot) = PENDING_CRASH.lock() {
        *slot = None;
    }
}

/// The text of a crash report: everything needed to place the failure.
pub fn describe_crash(message: &str, location: Option<&str>, backtrace: &str) -> String {
    let mut lines = vec![
        "EdgeTerm crash report".to_string(),
        format!("time: {}", chrono::Local::now().to_rfc3339()),
        format!(
            "platform: {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
        format!("version: {}", env!("CARGO_PKG_VERSION")),
        String::new(),
        format!("message: {message}"),
    ];
    if let Some(location) = location {
        lines.push(format!("location: {location}"));
    }
    if !backtrace.trim().is_empty() {
        lines.push("stack:".into());
        lines.push(backtrace.trim().to_string());
    }
    let recent = recent_errors();
    if !recent.is_empty() {
        lines.push("recent errors:".into());
        for error in recent {
            lines.push(format!("  {error}"));
        }
    }
    lines.join("\n")
}

pub fn report_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("EdgeTerm")
        .join(REPORT_FILE)
}

pub fn write_report(report: &str) -> Option<PathBuf> {
    let path = report_path();
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        eprintln!(
            "EdgeTerm: cannot create crash report folder {}: {error}",
            parent.display()
        );
        return None;
    }
    std::fs::File::create(&path)
        .and_then(|mut file| file.write_all(report.as_bytes()))
        .ok()?;
    Some(path)
}

static RECENT_ERRORS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Records recent runtime errors; crash reports include the latest 10.
pub fn record_error(message: impl Into<String>) {
    if let Ok(mut errors) = RECENT_ERRORS.lock() {
        errors.push_back(message.into());
        while errors.len() > 10 {
            errors.pop_front();
        }
    }
}

pub fn recent_errors() -> Vec<String> {
    RECENT_ERRORS
        .lock()
        .map(|errors| errors.iter().cloned().collect())
        .unwrap_or_default()
}

/// Replaces the default panic hook with one that saves a report first, then
/// still prints the panic the usual way.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unprintable panic".to_string());
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        record_error(match location.as_deref() {
            Some(location) => format!("{message} @ {location}"),
            None => message.clone(),
        });
        let report = describe_crash(&message, location.as_deref(), &backtrace);
        if let Some(path) = write_report(&report) {
            eprintln!(
                "EdgeTerm panicked; crash report written to {}",
                path.display()
            );
        }
        if let Ok(mut slot) = PENDING_CRASH.lock() {
            *slot = Some(report);
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_carries_header_message_and_location() {
        let report = describe_crash("boom", Some("src/main.rs:12:3"), "frame 0\nframe 1");
        assert!(report.starts_with("EdgeTerm crash report\n"));
        assert!(report.contains("message: boom"));
        assert!(report.contains("location: src/main.rs:12:3"));
        assert!(report.contains("stack:\nframe 0\nframe 1"));
        assert!(report.contains(&format!("version: {}", env!("CARGO_PKG_VERSION"))));
    }
}
