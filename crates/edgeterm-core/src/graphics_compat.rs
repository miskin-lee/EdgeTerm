//! Opt-in graphics compatibility mode.
//!
//! Unlike the terminal and CSS switches in the frontend, WebKitGTK and
//! WebView2 read their graphics configuration while the first webview is
//! being created. The preference therefore lives in `appearance.json` and is
//! applied from `run()` before a window exists.
//!
//! Every variable changed here is recorded and restored for local shells:
//! these are settings for EdgeTerm's own webview, not for programs started
//! inside its terminal.

#[cfg(target_os = "linux")]
use std::ffi::OsStr;
use std::ffi::OsString;
use std::sync::OnceLock;

#[cfg(target_os = "linux")]
const WEBKIT_DISABLE_DMABUF_RENDERER: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
#[cfg(target_os = "windows")]
const WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";

#[derive(Debug)]
pub struct InjectedVariable {
    pub name: &'static str,
    /// The value to restore in a child shell; `None` means it was unset.
    pub original: Option<OsString>,
}

static INJECTED: OnceLock<Vec<InjectedVariable>> = OnceLock::new();

/// Variables this process changed, empty when compatibility mode is off or
/// the user had already configured the relevant variable themselves.
pub fn injected() -> &'static [InjectedVariable] {
    INJECTED.get().map_or(&[], Vec::as_slice)
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn record(changes: &mut Vec<InjectedVariable>, name: &'static str, original: Option<OsString>) {
    changes.push(InjectedVariable { name, original });
}

/// Apply the saved preference. Must run before the first webview is created.
pub fn apply() {
    if !crate::store::startup_compatibility_mode() {
        let _ = INJECTED.set(Vec::new());
        return;
    }

    
    let mut changes = Vec::new();
    #[cfg(target_os = "linux")]
    {
        let original = std::env::var_os(WEBKIT_DISABLE_DMABUF_RENDERER);
        if linux_should_disable_dmabuf(original.as_deref()) {
            // Safety: `apply()` runs once at startup, single-threaded, before
            // GTK/WebKit/EGL or other threads can read the environment.
            unsafe { std::env::set_var(WEBKIT_DISABLE_DMABUF_RENDERER, "1") };
            record(&mut changes, WEBKIT_DISABLE_DMABUF_RENDERER, original);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let original = std::env::var_os(WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS);
        let existing = match std::env::var(WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS) {
            Ok(value) => Some(value),
            Err(std::env::VarError::NotPresent) => None,
            Err(std::env::VarError::NotUnicode(_)) => {
                // Never overwrite flags whose encoding we cannot preserve.
                return;
            }
        };
        if let Some(arguments) = webview2_arguments(existing.as_deref()) {
            // Safety: see the Linux branch above.
            unsafe {
                std::env::set_var(WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS, arguments);
            }
            record(
                &mut changes,
                WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS,
                original,
            );
        }
    }

    let _ = INJECTED.set(changes);
}

#[cfg(target_os = "linux")]
fn linux_should_disable_dmabuf(original: Option<&OsStr>) -> bool {
    // An empty value means unset to the driver; a non-Unicode value still
    // counts as an explicit user setting and is left untouched.
    !original.is_some_and(|value| !value.is_empty())
}

/// Append `--disable-gpu` without discarding flags the user already set.
/// `None` means no change: the flag is already present or the existing value
/// is not valid Unicode (left untouched rather than corrupting it).
#[cfg(any(target_os = "windows", test))]
fn webview2_arguments(existing: Option<&str>) -> Option<String> {
    const DISABLE_GPU: &str = "--disable-gpu";
    let existing = existing.unwrap_or("");
    if existing
        .split_whitespace()
        .any(|argument| argument == DISABLE_GPU)
    {
        return None;
    }
    Some(if existing.trim().is_empty() {
        DISABLE_GPU.to_string()
    } else {
        format!("{existing} {DISABLE_GPU}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_dmabuf_switch_honours_an_existing_value() {
        assert!(linux_should_disable_dmabuf(None));
        assert!(linux_should_disable_dmabuf(Some(OsStr::new(""))));
        assert!(!linux_should_disable_dmabuf(Some(OsStr::new("0"))));
    }

    #[test]
    fn webview2_gpu_flag_is_appended_once() {
        assert_eq!(webview2_arguments(None).as_deref(), Some("--disable-gpu"));
        assert_eq!(
            webview2_arguments(Some("--autoplay-policy=no-user-gesture-required")).as_deref(),
            Some("--autoplay-policy=no-user-gesture-required --disable-gpu")
        );
        assert_eq!(webview2_arguments(Some("--disable-gpu --foo")), None);
        assert_eq!(
            webview2_arguments(Some("--disable-gpu-compositing")),
            Some("--disable-gpu-compositing --disable-gpu".into())
        );
    }
}
