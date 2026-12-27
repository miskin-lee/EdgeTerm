//! Configurable i18n framework.
//!
//! English source strings are the translation keys. Built-in locales are
//! embedded JSON packages, while users can drop additional locales and
//! overrides into a configurable directory:
//!
//! - `i18n/config.json`: optional language metadata, default language and
//!   fallback chain.
//! - `i18n/<lang>.json`: either `{ "language": { "code", "label" }, "messages": { ... } }`
//!   or a flat `{ "Key": "Translation" }` map.
//!
//! The directory defaults to `<config>/EdgeTerm/i18n`, can be overridden by
//! `EDGETERM_I18N_DIR` or the `i18nDir` setting, and can be reloaded at runtime.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use serde::Deserialize;

pub const BUILTIN_EN: &str = "en";
pub const BUILTIN_ZH_CN: &str = "zh-CN";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageInfo {
    pub code: &'static str,
    pub label: &'static str,
}

#[derive(Deserialize)]
struct RawLanguage {
    code: String,
    label: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawConfig {
    #[serde(default)]
    default_language: Option<String>,
    #[serde(default)]
    fallback: Vec<String>,
    #[serde(default)]
    languages: Vec<RawLanguage>,
}

#[derive(Deserialize)]
struct RawLocaleEnvelope {
    #[serde(default)]
    messages: Option<HashMap<String, String>>,
}

struct Locale {
    info: LanguageInfo,
    messages: HashMap<&'static str, &'static str>,
}

struct Registry {
    locales: Vec<Locale>,
    fallback: Vec<&'static str>,
    default_language: &'static str,
}

static REGISTRY: OnceLock<RwLock<Option<Registry>>> = OnceLock::new();

fn leak(value: impl Into<String>) -> &'static str {
    Box::leak(value.into().into_boxed_str())
}

fn lock_registry() -> &'static RwLock<Option<Registry>> {
    REGISTRY.get_or_init(|| RwLock::new(None))
}

fn ensure_initialized() {
    let lock = lock_registry();
    if lock.read().map(|guard| guard.is_some()).unwrap_or(false) {
        return;
    }
    let registry = load_registry(None);
    if let Ok(mut guard) = lock.write()
        && guard.is_none()
    {
        *guard = Some(registry);
    }
}

fn with_registry<R>(f: impl FnOnce(&Registry) -> R) -> Option<R> {
    ensure_initialized();
    let lock = lock_registry();
    let guard = lock.read().ok()?;
    guard.as_ref().map(f)
}

impl Registry {
    fn builtin() -> Self {
        let mut zh_messages = HashMap::new();
        if let Ok(envelope) =
            serde_json::from_str::<RawLocaleEnvelope>(include_str!("../locales/zh-CN.json"))
            && let Some(messages) = envelope.messages
        {
            for (key, value) in messages {
                zh_messages.insert(leak(key), leak(value));
            }
        }
        let detected = detect_system_language();
        Self {
            locales: vec![
                Locale {
                    info: LanguageInfo {
                        code: BUILTIN_EN,
                        label: "English",
                    },
                    messages: HashMap::new(),
                },
                Locale {
                    info: LanguageInfo {
                        code: BUILTIN_ZH_CN,
                        label: "简体中文",
                    },
                    messages: zh_messages,
                },
            ],
            fallback: vec![BUILTIN_EN],
            default_language: detected,
        }
    }

    fn resolve_code(&self, requested: &str) -> &'static str {
        let requested = requested.trim();
        if !requested.is_empty()
            && let Some(locale) = self
                .locales
                .iter()
                .find(|locale| locale.info.code.eq_ignore_ascii_case(requested))
        {
            return locale.info.code;
        }
        if let Some(locale) = self
            .locales
            .iter()
            .find(|locale| locale.info.code == self.default_language)
        {
            return locale.info.code;
        }
        for fallback in &self.fallback {
            if let Some(locale) = self
                .locales
                .iter()
                .find(|locale| locale.info.code == *fallback)
            {
                return locale.info.code;
            }
        }
        self.locales
            .first()
            .map(|locale| locale.info.code)
            .unwrap_or(BUILTIN_EN)
    }

    fn lookup(&self, language: &str, key: &str) -> Option<&'static str> {
        let code = self.resolve_code(language);
        if let Some(locale) = self.locales.iter().find(|locale| locale.info.code == code)
            && let Some(value) = locale.messages.get(key)
        {
            return Some(*value);
        }
        for fallback in &self.fallback {
            if *fallback == code {
                continue;
            }
            if let Some(locale) = self
                .locales
                .iter()
                .find(|locale| locale.info.code == *fallback)
                && let Some(value) = locale.messages.get(key)
            {
                return Some(*value);
            }
        }
        if code != BUILTIN_EN
            && let Some(locale) = self
                .locales
                .iter()
                .find(|locale| locale.info.code == BUILTIN_EN)
            && let Some(value) = locale.messages.get(key)
        {
            return Some(*value);
        }
        None
    }

    fn apply_config(&mut self, raw: RawConfig) {
        if let Some(default_language) = raw.default_language
            && !default_language.trim().is_empty()
        {
            self.default_language = leak(default_language);
        }
        if !raw.fallback.is_empty() {
            self.fallback = raw
                .fallback
                .into_iter()
                .filter(|code| !code.trim().is_empty())
                .map(leak)
                .collect();
        }
        for language in raw.languages {
            let code = language.code.trim();
            let label = language.label.trim();
            if code.is_empty() {
                continue;
            }
            if let Some(locale) = self
                .locales
                .iter_mut()
                .find(|locale| locale.info.code.eq_ignore_ascii_case(code))
            {
                if !label.is_empty() {
                    locale.info.label = leak(label);
                }
            } else {
                let code_static = leak(code);
                self.locales.push(Locale {
                    info: LanguageInfo {
                        code: code_static,
                        label: if label.is_empty() {
                            code_static
                        } else {
                            leak(label)
                        },
                    },
                    messages: HashMap::new(),
                });
            }
        }
    }

    fn merge_locale(
        &mut self,
        code: String,
        label: Option<String>,
        messages: HashMap<String, String>,
    ) {
        if let Some(locale) = self
            .locales
            .iter_mut()
            .find(|locale| locale.info.code.eq_ignore_ascii_case(&code))
        {
            if let Some(label) = label
                && !label.trim().is_empty()
            {
                locale.info.label = leak(label);
            }
            for (key, value) in messages {
                locale.messages.insert(leak(key), leak(value));
            }
        } else {
            let code_static = leak(code);
            let label_static = label
                .filter(|value| !value.trim().is_empty())
                .map(leak)
                .unwrap_or(code_static);
            let mut map = HashMap::new();
            for (key, value) in messages {
                map.insert(leak(key), leak(value));
            }
            self.locales.push(Locale {
                info: LanguageInfo {
                    code: code_static,
                    label: label_static,
                },
                messages: map,
            });
        }
    }

    fn apply_dir(&mut self, dir: &Path) {
        if !dir.is_dir() {
            return;
        }
        let config_path = dir.join("config.json");
        if let Ok(raw) = std::fs::read_to_string(&config_path) {
            match serde_json::from_str::<RawConfig>(&raw) {
                Ok(config) => self.apply_config(config),
                Err(error) => {
                    edgeterm_core::logging::record(
                        "WARN",
                        format_args!(
                            "ignoring unreadable i18n config at {}: {error}",
                            config_path.display()
                        ),
                    );
                }
            }
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().is_some_and(|ext| ext == "json")
                    && path.file_name().is_some_and(|name| name != "config.json")
            })
            .collect();
        files.sort();
        for path in files {
            let raw = match std::fs::read_to_string(&path) {
                Ok(raw) => raw,
                Err(error) => {
                    edgeterm_core::logging::record(
                        "WARN",
                        format_args!(
                            "ignoring unreadable i18n locale {}: {error}",
                            path.display()
                        ),
                    );
                    continue;
                }
            };
            let value: serde_json::Value = match serde_json::from_str(&raw) {
                Ok(value) => value,
                Err(error) => {
                    edgeterm_core::logging::record(
                        "WARN",
                        format_args!("ignoring invalid i18n locale {}: {error}", path.display()),
                    );
                    continue;
                }
            };
            let Some(object) = value.as_object() else {
                continue;
            };
            let fallback_code = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(BUILTIN_EN)
                .to_string();
            let (code, label, messages) = if let Some(message_map) =
                object.get("messages").and_then(|value| value.as_object())
            {
                let language = object.get("language").and_then(|value| value.as_object());
                let code = language
                    .and_then(|language| language.get("code"))
                    .and_then(|value| value.as_str())
                    .or_else(|| object.get("code").and_then(|value| value.as_str()))
                    .unwrap_or(&fallback_code)
                    .to_string();
                let label = language
                    .and_then(|language| language.get("label"))
                    .and_then(|value| value.as_str())
                    .or_else(|| object.get("label").and_then(|value| value.as_str()))
                    .map(str::to_string);
                let messages = message_map
                    .iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|value| (key.clone(), value.to_string()))
                    })
                    .collect();
                (code, label, messages)
            } else {
                let messages = object
                    .iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|value| (key.clone(), value.to_string()))
                    })
                    .collect();
                (fallback_code, None, messages)
            };
            self.merge_locale(code, label, messages);
        }
    }
}

fn load_registry(override_dir: Option<&Path>) -> Registry {
    let mut registry = Registry::builtin();
    registry.apply_dir(&config_dir(override_dir));
    registry
}

/// Directory scanned for `config.json` and locale JSON files.
pub fn config_dir(override_dir: Option<&Path>) -> PathBuf {
    if let Some(dir) = override_dir {
        return dir.to_path_buf();
    }
    if let Ok(dir) = std::env::var("EDGETERM_I18N_DIR") {
        let dir = dir.trim();
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    edgeterm_core::store::config_dir().join("i18n")
}

/// Loads built-in and configured locales, replacing any previous registry.
pub fn init(override_dir: Option<&Path>) {
    let registry = load_registry(override_dir);
    let lock = lock_registry();
    if let Ok(mut guard) = lock.write() {
        *guard = Some(registry);
    }
}

/// Reloads locales from the configured directory.
pub fn reload(override_dir: Option<&Path>) {
    init(override_dir);
}

/// Built-in and configured languages in menu order.
pub fn available_languages() -> Vec<LanguageInfo> {
    with_registry(|registry| registry.locales.iter().map(|locale| locale.info).collect())
        .unwrap_or_else(|| {
            vec![LanguageInfo {
                code: BUILTIN_EN,
                label: "English",
            }]
        })
}

/// Resolves an arbitrary setting value to an available language code.
pub fn normalize_language(language: &str) -> &'static str {
    with_registry(|registry| registry.resolve_code(language)).unwrap_or(BUILTIN_EN)
}

/// Detects the system language. GPUI itself has no locale API, so this asks
/// the OS where it can: Windows' user locale and macOS' `AppleLocale` (a GUI
/// app launched from Explorer/Finder has no `LANG` environment variable),
/// falling back to the POSIX locale environment on Unix and in tests.
pub fn detect_system_language() -> &'static str {
    if let Some(locale) = platform_locale()
        && let Some(language) = classify_locale(&locale)
    {
        return language;
    }
    detect_from_values([
        std::env::var("LC_ALL").ok(),
        std::env::var("LC_MESSAGES").ok(),
        std::env::var("LANG").ok(),
    ])
}

fn classify_locale(value: &str) -> Option<&'static str> {
    let lower = value.trim().to_lowercase();
    if lower.is_empty() || lower == "c" || lower == "posix" {
        return None;
    }
    if lower.starts_with("zh") {
        Some(BUILTIN_ZH_CN)
    } else {
        Some(BUILTIN_EN)
    }
}

fn detect_from_values(values: [Option<String>; 3]) -> &'static str {
    for value in values.into_iter().flatten() {
        if let Some(language) = classify_locale(&value) {
            return language;
        }
    }
    BUILTIN_EN
}

#[cfg(windows)]
fn platform_locale() -> Option<String> {
    // GetUserDefaultLocaleName lives in kernel32 and returns a BCP-47-ish
    // locale name such as "zh-CN" or "en-US". Declared directly instead of
    // pulling a Windows bindings crate into the GUI binary.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultLocaleName(locale_name: *mut u16, cch_locale_name: i32) -> i32;
    }
    let mut buffer = [0u16; 85];
    let length = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    if length <= 0 {
        return None;
    }
    let name = String::from_utf16_lossy(&buffer[..(length as usize - 1)]);
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(target_os = "macos")]
fn platform_locale() -> Option<String> {
    // `defaults` reads the same per-user preference AppKit/Navigator use.
    let read = |key: &str| -> Option<String> {
        let output = std::process::Command::new("defaults")
            .args(["read", key])
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|value| !value.is_empty())
    };
    if let Some(locale) = read("-g AppleLocale") {
        return Some(locale);
    }
    // AppleLanguages is an array like ("zh-Hans-CN", "en-US"); take the first.
    read("-g AppleLanguages").and_then(|values| {
        values
            .split(['"', '\''])
            .map(str::trim)
            .find(|part| part.len() >= 2 && part.contains(['-', '_']))
            .map(str::to_string)
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_locale() -> Option<String> {
    None
}

/// Translates `key` for `language`; falls back through the configured chain
/// and finally returns the English key unchanged.
pub fn t<'a>(language: &str, key: &'a str) -> &'a str {
    if let Some(Some(found)) = with_registry(|registry| registry.lookup(language, key)) {
        return found;
    }
    key
}

/// Translates `key` and replaces `{name}` placeholders with `params`.
pub fn translate(language: &str, key: &str, params: &[(&str, &str)]) -> String {
    let mut text = t(language, key).to_string();
    for (name, value) in params {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// Renders an `AppError` using its structured code and ordered arguments.
pub fn localize_app_error(language: &str, error: &edgeterm_core::error::AppError) -> String {
    if error.code() == edgeterm_core::error::ErrorCode::External {
        return localize_diagnostic_text(language, error.message());
    }
    localize_coded(language, error.code(), error.params())
}

/// Localizes a diagnostic string that may have lost its typed `AppError`
/// across a task or channel boundary. Known core messages are classified back
/// into their structured code; locale keys are translated directly.
pub fn localize_diagnostic_text(language: &str, message: &str) -> String {
    let (code, params) = edgeterm_core::error::classify_message(message);
    if code != edgeterm_core::error::ErrorCode::External {
        return localize_coded(language, code, &params);
    }
    let direct = t(language, message);
    if direct != message {
        direct.to_string()
    } else {
        message.to_string()
    }
}

fn localize_coded(
    language: &str,
    code: edgeterm_core::error::ErrorCode,
    params: &[String],
) -> String {
    let template = code.template();
    if template.is_empty() {
        return String::new();
    }
    let mut args: Vec<(String, String)> = Vec::new();
    let mut rest = template;
    let mut index = 0;
    while let Some(open) = rest.find('{') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            break;
        };
        if let Some(value) = params.get(index) {
            let localized = if edgeterm_core::error::classify_message(value).0
                != edgeterm_core::error::ErrorCode::External
            {
                localize_diagnostic_text(language, value)
            } else {
                value.clone()
            };
            args.push((after_open[..close].to_string(), localized));
        }
        index += 1;
        rest = &after_open[close + 1..];
    }
    let refs: Vec<(&str, &str)> = args
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    translate(language, template, &refs)
}

/// A cheaply cloneable language handle for background controllers and workers.
///
/// `EdgeTermApp::set_language` updates every handle it owns, so long-running
/// controllers always render notices in the current UI language.
#[derive(Clone)]
pub struct LanguageContext {
    current: std::sync::Arc<parking_lot::Mutex<String>>,
}

impl LanguageContext {
    pub fn new(language: &str) -> Self {
        Self {
            current: std::sync::Arc::new(parking_lot::Mutex::new(
                normalize_language(language).to_string(),
            )),
        }
    }

    pub fn set(&self, language: &str) {
        *self.current.lock() = normalize_language(language).to_string();
    }

    pub fn code(&self) -> String {
        self.current.lock().clone()
    }

    pub fn t(&self, key: &str) -> String {
        let code = self.code();
        t(&code, key).to_string()
    }

    pub fn translate(&self, key: &str, params: &[(&str, &str)]) -> String {
        let code = self.code();
        translate(&code, key, params)
    }

    pub fn localize_error(&self, error: &edgeterm_core::error::AppError) -> String {
        let code = self.code();
        localize_app_error(&code, error)
    }

    pub fn localize_message(&self, message: &str) -> String {
        let code = self.code();
        localize_diagnostic_text(&code, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "edgeterm-i18n-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn builtin_locale_translates_and_interpolates() {
        let registry = Registry::builtin();
        assert_eq!(registry.lookup("zh-CN", "File"), Some("文件"));
        assert_eq!(registry.lookup("zh-CN", "All sessions"), Some("所有会话"));
        assert_eq!(registry.lookup("en", "File"), None);
        let mut registry = registry;
        registry.apply_dir(Path::new("/definitely/missing/i18n"));
        assert_eq!(
            translate(
                "zh-CN",
                "No sessions match “{filter}”.",
                &[("filter", "abc")]
            ),
            "没有匹配“abc”的会话。"
        );
    }

    #[test]
    fn external_locale_and_overrides_are_loaded() {
        let dir = temp_dir("external");
        std::fs::write(
            dir.join("config.json"),
            r#"{
                "defaultLanguage": "en",
                "fallback": ["en"],
                "languages": [
                    { "code": "ja", "label": "日本語" },
                    { "code": "zh-CN", "label": "简体中文（覆盖）" }
                ]
            }"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("ja.json"),
            r#"{
                "language": { "code": "ja", "label": "日本語" },
                "messages": { "File": "ファイル", "New Session...": "新規セッション..." }
            }"#,
        )
        .unwrap();
        std::fs::write(dir.join("zh-CN.json"), r#"{ "File": "文件（覆盖）" }"#).unwrap();

        let mut registry = Registry::builtin();
        registry.apply_dir(&dir);
        assert_eq!(registry.resolve_code("ja"), "ja");
        assert_eq!(registry.resolve_code("zh-CN"), "zh-CN");
        assert_eq!(registry.lookup("ja", "File"), Some("ファイル"));
        assert_eq!(registry.lookup("zh-CN", "File"), Some("文件（覆盖）"));
        assert_eq!(registry.lookup("zh-CN", "Edit"), Some("编辑"));
        assert!(
            registry
                .locales
                .iter()
                .any(|locale| locale.info.code == "ja" && locale.info.label == "日本語")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flat_locale_file_uses_filename_code() {
        let dir = temp_dir("flat");
        std::fs::write(dir.join("fr.json"), r#"{ "File": "Fichier" }"#).unwrap();
        let mut registry = Registry::builtin();
        registry.apply_dir(&dir);
        assert_eq!(registry.resolve_code("fr"), "fr");
        assert_eq!(registry.lookup("fr", "File"), Some("Fichier"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fallback_chain_and_unknown_language() {
        let mut registry = Registry::builtin();
        registry.fallback = vec!["zh-CN", "en"];
        registry.default_language = "en";
        assert_eq!(registry.resolve_code("unknown"), "en");
        assert_eq!(registry.lookup("unknown", "File"), Some("文件"));
        assert_eq!(registry.lookup("zh-CN", "missing-key"), None);
    }

    #[test]
    fn classifies_platform_locale_names() {
        assert_eq!(classify_locale("zh-CN"), Some(BUILTIN_ZH_CN));
        assert_eq!(classify_locale("zh-Hans-CN"), Some(BUILTIN_ZH_CN));
        assert_eq!(classify_locale("zh_TW.UTF-8"), Some(BUILTIN_ZH_CN));
        assert_eq!(classify_locale("en-US"), Some(BUILTIN_EN));
        assert_eq!(classify_locale("C"), None);
        assert_eq!(classify_locale("POSIX"), None);
    }

    #[test]
    fn detects_system_language_from_posix_locale() {
        assert_eq!(
            detect_from_values([None, None, Some("zh_CN.UTF-8".into())]),
            "zh-CN"
        );
        assert_eq!(
            detect_from_values([Some("en_US.UTF-8".into()), Some("zh_CN".into()), None]),
            "en"
        );
        assert_eq!(
            detect_from_values([Some("C".into()), None, Some("POSIX".into())]),
            "en"
        );
    }
}
