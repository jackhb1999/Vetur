//! Cross-platform locations of OpenIDEA's managed Vue Language Server executables.
//!
//! OpenIDEA installs each `@vue/language-server` release into its local application
//! data directory (the same root as `dirs::data_local_dir()` + `ai.l0ng.openidea`):
//!
//! - Windows: `%LOCALAPPDATA%\ai.l0ng.openidea\tools\vue-language-server-versions\<release>\node_modules\.bin\vue-language-server.cmd`
//! - macOS: `~/Library/Application Support/ai.l0ng.openidea/tools/vue-language-server-versions/<release>/node_modules/.bin/vue-language-server`
//! - Linux: `$XDG_DATA_HOME/ai.l0ng.openidea/tools/vue-language-server-versions/<release>/node_modules/.bin/vue-language-server`
//!   (or `~/.local/share/ai.l0ng.openidea/...`)
//!
//! A plugin runs inside WASI and does not inherit the host's environment variables,
//! so these paths are inferred from the project root and can be overridden explicitly
//! in the Vue2 plugin settings (`vueLanguageServerLocalDataDir`). Forward slashes are
//! used in generated paths because both `PathBuf` on Windows and TOML accept them.

pub const IDENTIFIER: &str = "ai.l0ng.openidea";
pub const RELEASE_DIR: &str = "vue-language-server-versions";
pub const BIN_RELATIVE: &str = "node_modules/.bin";
pub const EXECUTABLE: &str = "vue-language-server";
pub const EXECUTABLE_WINDOWS: &str = "vue-language-server.cmd";

/// Host platform used to name the executable and the default local data root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}

impl Platform {
    pub fn label(self, chinese: bool) -> &'static str {
        match (self, chinese) {
            (Self::Windows, true) => "Windows",
            (Self::Macos, true) => "macOS",
            (Self::Linux, true) => "Linux",
            (Self::Windows, false) => "Windows",
            (Self::Macos, false) => "macOS",
            (Self::Linux, false) => "Linux",
        }
    }

    pub fn executable(self) -> &'static str {
        match self {
            Self::Windows => EXECUTABLE_WINDOWS,
            Self::Macos | Self::Linux => EXECUTABLE,
        }
    }

    /// The OS local data directory OpenIDEA uses, derived from the project root.
    pub fn default_local_data_dir(self, hints: &EnvHints) -> Option<String> {
        let root = match self {
            Self::Windows => hints
                .local_app_data
                .clone()
                .or_else(|| hints.home.as_ref().map(|h| format!("{h}/AppData/Local")))?,
            Self::Macos => format!("{}/Library/Application Support", hints.home.as_ref()?),
            Self::Linux => hints
                .xdg_data_home
                .clone()
                .or_else(|| hints.home.as_ref().map(|h| format!("{h}/.local/share")))?,
        };
        Some(join(&root, IDENTIFIER))
    }
}

/// Best-effort host environment values derived from an absolute project root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvHints {
    pub home: Option<String>,
    pub local_app_data: Option<String>,
    pub xdg_data_home: Option<String>,
}

impl EnvHints {
    /// Extracts `C:/Users/<name>`, `/Users/<name>` or `/home/<name>` from a project root.
    pub fn from_project_root(root: &str) -> Self {
        let normalized = root.replace('\\', "/");
        let trimmed = normalized.trim_end_matches('/');
        let parts: Vec<&str> = trimmed.split('/').collect();
        let bytes = trimmed.as_bytes();
        let windows_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';

        if windows_drive {
            let home = (parts.get(1) == Some(&"Users") && parts.len() >= 3)
                .then(|| format!("{}/Users/{}", parts[0], parts[2]));
            let local_app_data = home.as_ref().map(|h| format!("{h}/AppData/Local"));
            Self {
                home,
                local_app_data,
                xdg_data_home: None,
            }
        } else if parts.len() >= 3 && parts[1] == "Users" {
            let home = format!("/Users/{}", parts[2]);
            Self {
                home: Some(home),
                local_app_data: None,
                xdg_data_home: None,
            }
        } else if parts.len() >= 3 && parts[1] == "home" {
            let home = format!("/home/{}", parts[2]);
            Self {
                home: Some(home),
                local_app_data: None,
                xdg_data_home: None,
            }
        } else if parts.get(1) == Some(&"root") {
            Self {
                home: Some("/root".into()),
                local_app_data: None,
                xdg_data_home: None,
            }
        } else {
            Self::default()
        }
    }
}

/// Infers the host OS from the shape of the project root.
pub fn infer_platform(project_root: &str) -> Platform {
    let normalized = project_root.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Platform::Windows;
    }
    if normalized.starts_with("/Users/")
        || normalized.starts_with("/Volumes/")
        || normalized.starts_with("/Library/")
    {
        return Platform::Macos;
    }
    Platform::Linux
}

/// Expands `~`, `%LOCALAPPDATA%`, `%USERPROFILE%`, `$HOME` and `$XDG_DATA_HOME`
/// in a user-supplied local data directory and normalizes separators to `/`.
pub fn expand(raw: &str, hints: &EnvHints) -> String {
    let mut out = raw.trim().replace('\\', "/");
    if out.is_empty() {
        return out;
    }
    if let Some(home) = &hints.home {
        if let Some(rest) = out.strip_prefix("~/") {
            out = join(home, rest);
        } else if out == "~" {
            out = home.clone();
        }
    }
    // Expand `%VAR%` (Windows-style) case-insensitively.
    let mut expanded = String::with_capacity(out.len());
    let mut chars = out.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            let mut name = String::new();
            let mut closed = false;
            for next in chars.by_ref() {
                if next == '%' {
                    closed = true;
                    break;
                }
                name.push(next);
            }
            if closed && let Some(value) = lookup_var(&name, hints) {
                expanded.push_str(&value.replace('\\', "/"));
            } else {
                expanded.push('%');
                expanded.push_str(&name);
                if closed {
                    expanded.push('%');
                }
            }
        } else if c == '$' {
            let mut name = String::new();
            let braced = chars.peek() == Some(&'{');
            if braced {
                chars.next();
            }
            while let Some(&next) = chars.peek() {
                if next.is_ascii_alphanumeric() || next == '_' {
                    name.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            if braced && chars.peek() == Some(&'}') {
                chars.next();
            }
            if !name.is_empty()
                && let Some(value) = lookup_var(&name, hints)
            {
                expanded.push_str(&value.replace('\\', "/"));
            } else {
                expanded.push('$');
                if braced {
                    expanded.push('{');
                }
                expanded.push_str(&name);
                if braced {
                    expanded.push('}');
                }
            }
        } else {
            expanded.push(c);
        }
    }
    expanded.trim_end_matches('/').to_owned()
}

fn lookup_var(name: &str, hints: &EnvHints) -> Option<String> {
    let key = name.to_ascii_uppercase();
    match key.as_str() {
        "HOME" | "USERPROFILE" => hints.home.clone(),
        "LOCALAPPDATA" => hints
            .local_app_data
            .clone()
            .or_else(|| hints.home.as_ref().map(|h| format!("{h}/AppData/Local"))),
        "XDG_DATA_HOME" => hints.xdg_data_home.clone(),
        _ => None,
    }
}

fn join(base: &str, rest: &str) -> String {
    let base = base.trim_end_matches('/');
    let rest = rest.trim_start_matches('/');
    if rest.is_empty() {
        base.to_owned()
    } else {
        format!("{base}/{rest}")
    }
}

/// One candidate executable path for a specific platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformPath {
    pub platform: Platform,
    pub path: Option<String>,
    pub primary: bool,
}

/// The path OpenIDEA manages for `version` on `platform`.
pub fn managed_executable(
    version: &str,
    local_data_override: Option<&str>,
    platform: Platform,
    hints: &EnvHints,
) -> Option<String> {
    let root = match local_data_override.map(|v| v.trim()) {
        Some(raw) if !raw.is_empty() => expand(raw, hints),
        _ => platform.default_local_data_dir(hints)?,
    };
    if root.is_empty() {
        return None;
    }
    Some(join(
        &join(&join(&root, "tools"), &format!("{RELEASE_DIR}/{version}")),
        &format!("{BIN_RELATIVE}/{}", platform.executable()),
    ))
}

/// Candidate paths for the inferred host platform first, followed by the other
/// platforms so the user can always choose the correct runtime file.
pub fn candidates(
    version: &str,
    local_data_override: Option<&str>,
    project_root: &str,
) -> Vec<PlatformPath> {
    let hints = EnvHints::from_project_root(project_root);
    let primary = infer_platform(project_root);
    let mut out = Vec::new();
    for platform in [primary, Platform::Windows, Platform::Macos, Platform::Linux] {
        if out
            .iter()
            .any(|item: &PlatformPath| item.platform == platform)
        {
            continue;
        }
        out.push(PlatformPath {
            platform,
            path: managed_executable(version, local_data_override, platform, &hints),
            primary: platform == primary,
        });
    }
    out
}

/// Human-readable explanation of where the IDE downloads the version's runtime.
pub fn download_guide(
    version: &str,
    local_data_override: Option<&str>,
    project_root: &str,
    chinese: bool,
) -> String {
    let primary = candidates(version, local_data_override, project_root)
        .into_iter()
        .find(|c| c.primary);
    let example = primary.and_then(|c| c.path).unwrap_or_else(|| {
        format!(
            ".../{RELEASE_DIR}/{version}/{BIN_RELATIVE}/{}",
            EXECUTABLE_WINDOWS
        )
    });
    if chinese {
        format!(
            "OpenIDEA 会把 @vue/language-server {version} 下载到应用本地数据目录，\
             运行文件默认位于：{example}。\
             可在「Vue2: Download Vue Language Server」中一键下载，或手动打开 IDE 的 Language Servers 页面安装。"
        )
    } else {
        format!(
            "OpenIDEA downloads @vue/language-server {version} into its local application data \
             directory; the runtime file defaults to {example}. Use \"Vue2: Download Vue Language \
             Server\" to install it, or open the IDE's Language Servers page manually."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_windows_macos_and_linux_from_project_root() {
        assert_eq!(
            infer_platform("C:/Users/jackH/Work/Vetur"),
            Platform::Windows
        );
        assert_eq!(infer_platform("D:\\work\\vetur"), Platform::Windows);
        assert_eq!(infer_platform("/Users/jackH/Work/Vetur"), Platform::Macos);
        assert_eq!(infer_platform("/home/jackH/Work/Vetur"), Platform::Linux);
        assert_eq!(infer_platform("/mnt/d/work"), Platform::Linux);
    }

    #[test]
    fn derives_default_local_data_dirs() {
        let win = EnvHints::from_project_root("C:/Users/jackH/Work/Vetur");
        assert_eq!(win.home.as_deref(), Some("C:/Users/jackH"));
        assert_eq!(
            Platform::Windows.default_local_data_dir(&win).as_deref(),
            Some("C:/Users/jackH/AppData/Local/ai.l0ng.openidea")
        );
        assert_eq!(
            managed_executable("3.0.11", None, Platform::Windows, &win).as_deref(),
            Some(
                "C:/Users/jackH/AppData/Local/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd"
            )
        );

        let mac = EnvHints::from_project_root("/Users/jackH/Work/Vetur");
        assert_eq!(
            managed_executable("3.0.x", None, Platform::Macos, &mac).as_deref(),
            Some(
                "/Users/jackH/Library/Application Support/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.x/node_modules/.bin/vue-language-server"
            )
        );

        let linux = EnvHints::from_project_root("/home/jackH/Work/Vetur");
        assert_eq!(
            managed_executable("3.0.11", None, Platform::Linux, &linux).as_deref(),
            Some(
                "/home/jackH/.local/share/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server"
            )
        );
    }

    #[test]
    fn expands_custom_local_data_dir_variables() {
        let win = EnvHints::from_project_root("C:/Users/jackH/Work/Vetur");
        assert_eq!(expand("C:\\Custom\\OpenIDEA", &win), "C:/Custom/OpenIDEA");
        assert_eq!(
            expand("%LOCALAPPDATA%/MyOpenIDEA/", &win),
            "C:/Users/jackH/AppData/Local/MyOpenIDEA"
        );
        assert_eq!(
            managed_executable(
                "3.0.11",
                Some("D:/apps/openidea-data"),
                Platform::Windows,
                &win
            )
            .as_deref(),
            Some(
                "D:/apps/openidea-data/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd"
            )
        );

        let linux = EnvHints::from_project_root("/home/jackH/Work/Vetur");
        assert_eq!(
            expand("~/.local/share/custom", &linux),
            "/home/jackH/.local/share/custom"
        );
        assert_eq!(
            expand("$HOME/opt/openidea", &linux),
            "/home/jackH/opt/openidea"
        );
        assert_eq!(
            expand("${XDG_DATA_HOME}/openidea", &linux),
            "${XDG_DATA_HOME}/openidea"
        );
    }

    #[test]
    fn candidates_put_inferred_platform_first() {
        let paths = candidates("3.0.11", None, "C:/Users/jackH/Work/Vetur");
        assert_eq!(paths.len(), 3);
        assert!(paths[0].primary);
        assert_eq!(paths[0].platform, Platform::Windows);
        assert!(
            paths[0]
                .path
                .as_deref()
                .unwrap()
                .ends_with("vue-language-server.cmd")
        );
        assert!(
            paths[1]
                .path
                .as_deref()
                .unwrap()
                .ends_with("/vue-language-server")
        );
        assert!(
            paths[2]
                .path
                .as_deref()
                .unwrap()
                .ends_with("/vue-language-server")
        );
    }

    #[test]
    fn guide_mentions_the_expected_runtime_path() {
        let guide = download_guide("3.0.11", None, "C:/Users/jackH/Work/Vetur", true);
        assert!(guide.contains("C:/Users/jackH/AppData/Local/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd"));
    }
}
