//! Persistent user preferences (`%APPDATA%\Editroom\settings.json`) and Windows system
//! light/dark theme detection (`UI-066`, `DL-037`).

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::i18n::Lang;
use crate::theme::AppTheme;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSettings {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_lang")]
    pub lang: String,
    #[serde(default)]
    pub recent_projects: Vec<String>,
    #[serde(default = "yes")]
    pub mcp_enabled: bool,
    #[serde(default)]
    pub auto_reveal_export: bool,
    #[serde(default)]
    pub llm_url: String,
    #[serde(default)]
    pub llm_model: String,
    #[serde(default)]
    pub llm_key: String,
    /// User-customized single-key shortcuts (`action_id -> single lowercase char`, `DL-041`..`DL-045`).
    #[serde(default)]
    pub shortcuts: std::collections::BTreeMap<String, String>,
    /// Time display format: `false` = SMPTE timecode (`00:00:05:15`), `true` = simple (`0:05.50`).
    #[serde(default)]
    pub simple_time: bool,
    /// Enable background autosave & crash recovery drafts.
    #[serde(default = "yes")]
    pub autosave: bool,
    /// Show live animated AI cursor & step-by-step playback during Magic / MCP edits.
    #[serde(default = "yes")]
    pub show_magic_at_work: bool,
    /// Persisted Media Library Grid/List view mode & panel sizes.
    #[serde(default)]
    pub library_grid: bool,
    #[serde(default)]
    pub library_width: Option<f32>,
    #[serde(default)]
    pub timeline_height: Option<f32>,
}

fn default_theme() -> String {
    "dark".to_owned()
}
fn default_lang() -> String {
    "zh".to_owned()
}
fn yes() -> bool {
    true
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            lang: default_lang(),
            recent_projects: Vec::new(),
            mcp_enabled: true,
            auto_reveal_export: false,
            llm_url: String::new(),
            llm_model: String::new(),
            llm_key: String::new(),
            shortcuts: std::collections::BTreeMap::new(),
            simple_time: false,
            autosave: true,
            show_magic_at_work: true,
            library_grid: false,
            library_width: None,
            timeline_height: None,
        }
    }
}

impl UserSettings {
    pub fn candidate_paths() -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(base) = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("LOCALAPPDATA"))
            .or_else(|| std::env::var_os("HOME"))
        {
            out.push(PathBuf::from(base).join("Editroom").join("settings.json"));
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent()
        {
            out.push(parent.join("editroom-settings.json"));
        }
        out.push(std::env::temp_dir().join("editroom-settings.json"));
        out
    }

    pub fn load() -> Self {
        for path in Self::candidate_paths() {
            if let Ok(text) = std::fs::read_to_string(&path)
                && let Ok(parsed) = serde_json::from_str(&text)
            {
                return parsed;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let Ok(json) = serde_json::to_string_pretty(self) else {
            return;
        };
        for path in Self::candidate_paths() {
            if let Some(parent) = path.parent()
                && std::fs::create_dir_all(parent).is_err()
            {
                continue;
            }
            if std::fs::write(&path, &json).is_ok() {
                return;
            }
        }
    }

    pub fn app_theme(&self) -> AppTheme {
        AppTheme::from_key(&self.theme).unwrap_or(AppTheme::Dark)
    }

    pub fn set_theme(&mut self, theme: AppTheme) {
        self.theme = theme.key().to_owned();
    }

    pub fn lang(&self) -> Lang {
        if self.lang.eq_ignore_ascii_case("en") {
            Lang::En
        } else {
            Lang::Zh
        }
    }

    pub fn set_lang(&mut self, lang: Lang) {
        self.lang = match lang {
            Lang::Zh => "zh".to_owned(),
            Lang::En => "en".to_owned(),
        };
    }

    pub fn push_recent(&mut self, path: &std::path::Path) {
        let s = path.to_string_lossy().into_owned();
        self.recent_projects.retain(|p| p != &s);
        self.recent_projects.insert(0, s);
        self.recent_projects.truncate(8);
    }

    /// Returns the active single-key binding for `action_id`, falling back to `default_key`.
    pub fn key_for(&self, action_id: &str, default_key: char) -> char {
        self.shortcuts
            .get(action_id)
            .and_then(|s| s.chars().next())
            .map(|c| c.to_ascii_lowercase())
            .unwrap_or(default_key)
    }

    pub fn set_key(&mut self, action_id: &str, key: char) {
        self.shortcuts
            .insert(action_id.to_owned(), key.to_ascii_lowercase().to_string());
    }

    /// Builds an LLM config from user settings (falling back to environment variables).
    pub fn llm_config(&self) -> Option<crate::magic::Config> {
        if !self.llm_url.trim().is_empty() && !self.llm_model.trim().is_empty() {
            return Some(crate::magic::Config {
                url: self.llm_url.trim().to_owned(),
                model: self.llm_model.trim().to_owned(),
                key: self.llm_key.trim().to_owned(),
            });
        }
        crate::magic::Config::from_env()
    }
}

/// Queries Windows Personalize registry `AppsUseLightTheme` once (returns `true` if OS is dark).
pub fn system_is_dark() -> bool {
    static DARK: OnceLock<bool> = OnceLock::new();
    *DARK.get_or_init(|| {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            if let Ok(out) = Command::new("reg.exe")
                .args([
                    "query",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                    "/v",
                    "AppsUseLightTheme",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                let text = String::from_utf8_lossy(&out.stdout);
                // `0x1` = Light mode, `0x0` = Dark mode.
                if text.contains("0x1") {
                    return false;
                }
            }
        }
        true
    })
}

/// Opens Windows Explorer with `path` selected (`Show in Finder` equivalent).
pub fn reveal_in_folder(path: &std::path::Path) {
    #[cfg(windows)]
    {
        let _ = Command::new("explorer.exe")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}

/// Copies `text` to the system clipboard (`clip.exe` on Windows, zero unsafe code).
pub fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(windows)]
    {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(mut child) = Command::new("cmd.exe")
            .args(["/C", "clip"])
            .stdin(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            return child.wait().is_ok_and(|s| s.success());
        }
    }
    let _ = text;
    false
}
