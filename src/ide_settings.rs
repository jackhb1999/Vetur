//! Inspection and format-preserving repair of `.openidea/settings.toml`.
//!
//! OpenIDEA's Vue 2 hybrid mode is controlled by three project-overridable
//! settings: `toolDownloads.vueLanguageServerVersion`, `languageServers.vtsls`
//! / `languageServers.vue-language-server`, and `tools.vue-language-server.path`.
//! The plugin reads the project's own settings file (the global one lives outside
//! the project and is not visible without an `fs.read` grant).

pub const SETTINGS_PATH: &str = ".openidea/settings.toml";
pub const DEFAULT_VUE_LS_VERSION: &str = "3.0.11";

/// A `key = value` line inside a TOML section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingEntry {
    pub section: String,
    pub key: String,
    pub value: String,
    pub value_span: (usize, usize),
    pub line_start: usize,
    pub line_end: usize,
}

/// Parsed `.openidea/settings.toml`, with byte offsets for safe patching.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TomlDoc {
    pub entries: Vec<SettingEntry>,
    /// Byte offsets of `[section]` headers, by section name.
    pub sections: Vec<(String, usize)>,
}

impl TomlDoc {
    pub fn parse(text: &str) -> Self {
        let mut doc = Self::default();
        let mut section = String::new();
        let mut offset = 0;
        for raw in text.split_inclusive('\n') {
            let end = offset + raw.len();
            let line = raw.trim_end_matches(['\r', '\n']);
            let trimmed = line.trim_start();
            if let Some(header) = trimmed.strip_prefix('[')
                && let Some(close) = header.find(']')
            {
                section = header[..close].trim().to_owned();
                doc.sections.push((section.clone(), offset));
            } else if !trimmed.starts_with('#')
                && let Some((key, _)) = trimmed.split_once('=')
            {
                let key = key.trim();
                let value_start = offset + line.find('=').unwrap_or(0) + 1;
                let after_eq = &line[line.find('=').unwrap_or(0) + 1..];
                let leading = after_eq.len() - after_eq.trim_start_matches([' ', '\t']).len();
                let raw_value = strip_inline_comment(after_eq).trim();
                let start = value_start + leading;
                let span = (start, start + raw_value.len());
                let (entry_section, entry_key) = if section.is_empty() && key.contains('.') {
                    let (left, right) = key.rsplit_once('.').unwrap();
                    (left.to_owned(), right.to_owned())
                } else {
                    (section.clone(), key.to_owned())
                };
                doc.entries.push(SettingEntry {
                    section: entry_section,
                    key: entry_key,
                    value: raw_value.to_owned(),
                    value_span: span,
                    line_start: offset,
                    line_end: end,
                });
            }
            offset = end;
        }
        doc
    }

    /// Looks up a `key` inside `section`, accepting both `[section]` + `key` and
    /// root-level dotted keys (`section.key = ...`).
    pub fn get(&self, section: &str, key: &str) -> Option<&SettingEntry> {
        self.entries
            .iter()
            .find(|e| e.section == section && e.key == key)
    }

    pub fn value(&self, section: &str, key: &str) -> Option<String> {
        self.get(section, key).map(|e| unquote(&e.value))
    }
}

/// Removes an inline `# comment` outside quotes and returns the value prefix.
fn strip_inline_comment(text: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        let c = b as char;
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                return &text[..i];
            }
            None => {}
        }
    }
    text
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        let inner = &value[1..value.len() - 1];
        if value.starts_with('\'') {
            return inner.to_owned();
        }
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        value.to_owned()
    }
}

/// Quotes a string as a basic TOML string.
pub fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Sets `key = value` in `section`, preserving comments, indentation and other sections.
pub fn upsert(text: &str, section: &str, key: &str, value: &str) -> String {
    let doc = TomlDoc::parse(text);
    if let Some(entry) = doc.get(section, key) {
        let mut out = String::with_capacity(text.len() + value.len());
        out.push_str(&text[..entry.value_span.0]);
        out.push_str(value);
        out.push_str(&text[entry.value_span.1..]);
        return out;
    }
    let line = format!("{key} = {value}\n");
    if let Some((_, header)) = doc.sections.iter().find(|(name, _)| name == section) {
        // Insert at the end of this section, i.e. just before the next `[header]`.
        let end = doc
            .sections
            .iter()
            .map(|(_, pos)| *pos)
            .find(|pos| *pos > *header)
            .unwrap_or(text.len());
        let mut out = String::with_capacity(text.len() + line.len() + 1);
        out.push_str(&text[..end]);
        if end > 0 && !text[..end].ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&line);
        out.push_str(&text[end..]);
        return out;
    }
    let mut out = text.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&format!("[{section}]\n{line}"));
    out
}

/// Removes a `key = ...` line from `section`, keeping comments and other entries.
/// When the section has no remaining content, the empty `[section]` header is removed too.
pub fn remove_entry(text: &str, section: &str, key: &str) -> String {
    let doc = TomlDoc::parse(text);
    let Some(entry) = doc.get(section, key) else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..entry.line_start]);
    out.push_str(&text[entry.line_end..]);
    remove_empty_section(&out, section)
}

fn remove_empty_section(text: &str, section: &str) -> String {
    let header = format!("[{section}]");
    let Some(pos) = text.find(&header) else {
        return text.to_owned();
    };
    let header_end = text[pos..].find('\n').map_or(text.len(), |i| pos + i + 1);
    let next = text[header_end..]
        .find("\n[")
        .map_or(text.len(), |i| header_end + i + 1);
    let body = &text[header_end..next];
    if !body.trim().is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..pos]);
    out.push_str(&text[next..]);
    out
}

/// One finding in the project's `.openidea/settings.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdeIssue {
    /// `[toolDownloads] vueLanguageServerVersion` is missing or not a Vue 2 version.
    VueVersion {
        actual: Option<String>,
        expected: String,
    },
    /// `[languageServers.vtsls] enabled` is not `true`.
    VtslsEnabled { actual: Option<String> },
    /// `[languageServers.vue-language-server] enabled` is not `true`.
    VueServerEnabled { actual: Option<String> },
    /// `[tools.vue-language-server] path` overrides the managed version with an
    /// incompatible release (or is absent, in which case the IDE auto-selects).
    ToolPath {
        actual: Option<String>,
        expected: String,
    },
}

impl IdeIssue {
    pub fn key(&self) -> &'static str {
        match self {
            Self::VueVersion { .. } => "settings-vue-version",
            Self::VtslsEnabled { .. } => "settings-vtsls",
            Self::VueServerEnabled { .. } => "settings-vue-server",
            Self::ToolPath { .. } => "settings-tool-path",
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(
            self,
            Self::VueVersion {
                actual: Some(_),
                ..
            } | Self::ToolPath {
                actual: Some(_),
                ..
            }
        )
    }

    /// The exact fix for this issue when no interactive choice is needed.
    pub fn fix(&self, text: &str, tool_path: Option<&str>) -> String {
        let version = match self {
            Self::VueVersion { expected, .. } | Self::ToolPath { expected, .. } => {
                expected.as_str()
            }
            _ => DEFAULT_VUE_LS_VERSION,
        };
        match self {
            Self::VueVersion { .. } => upsert(
                text,
                "toolDownloads",
                "vueLanguageServerVersion",
                &toml_string(version),
            ),
            Self::VtslsEnabled { .. } => upsert(text, "languageServers.vtsls", "enabled", "true"),
            Self::VueServerEnabled { .. } => upsert(
                text,
                "languageServers.vue-language-server",
                "enabled",
                "true",
            ),
            Self::ToolPath {
                actual: Some(_), ..
            } => match tool_path {
                Some(path) if !path.trim().is_empty() => upsert(
                    text,
                    "tools.vue-language-server",
                    "path",
                    &toml_string(path.trim()),
                ),
                _ => remove_entry(text, "tools.vue-language-server", "path"),
            },
            Self::ToolPath { actual: None, .. } => match tool_path {
                Some(path) if !path.trim().is_empty() => upsert(
                    text,
                    "tools.vue-language-server",
                    "path",
                    &toml_string(path.trim()),
                ),
                _ => text.to_owned(),
            },
        }
    }

    /// Title and detail for the Vue2 view and notifications.
    pub fn describe(&self, chinese: bool) -> (String, String) {
        match self {
            Self::VueVersion { actual, expected } => {
                let (title, detail) = if chinese {
                    (
                        format!("Vue Language Server 版本应为 {expected}"),
                        format!(
                            ".openidea/settings.toml 的 [toolDownloads] vueLanguageServerVersion 应为 \"{expected}\"（或 \"3.0.x\"）；
                             @vue/language-server 3.1+ 已不支持 Vue 2。当前：{}。",
                            actual.as_deref().unwrap_or("缺失")
                        ),
                    )
                } else {
                    (
                        format!("Vue Language Server version should be {expected}"),
                        format!(
                            "Set [toolDownloads] vueLanguageServerVersion = \"{expected}\" (or \"3.0.x\") in .openidea/settings.toml; \
                             @vue/language-server 3.1+ dropped Vue 2 support. Current: {}.",
                            actual.as_deref().unwrap_or("missing")
                        ),
                    )
                };
                (title, detail)
            }
            Self::VtslsEnabled { actual } | Self::VueServerEnabled { actual } => {
                let name = match self {
                    Self::VtslsEnabled { .. } => "vtsls",
                    _ => "vue-language-server",
                };
                let (title, detail) = if chinese {
                    (
                        format!("[languageServers.{name}] enabled 应为 true"),
                        format!(
                            "Vue 2 hybrid 模式需要同时启用 vue-language-server 与 vtsls；\
                             项目级 enabled = true 可覆盖全局关闭。当前：{}。",
                            actual.as_deref().unwrap_or("缺失")
                        ),
                    )
                } else {
                    (
                        format!("[languageServers.{name}] enabled should be true"),
                        format!(
                            "Vue 2 hybrid mode needs both vue-language-server and vtsls enabled; \
                             a project-level enabled = true overrides a global disable. Current: {}.",
                            actual.as_deref().unwrap_or("missing")
                        ),
                    )
                };
                (title, detail)
            }
            Self::ToolPath { actual, expected } => {
                let (title, detail) = if chinese {
                    (
                        "tools.vue-language-server.path 未指向 Vue 2 版本".into(),
                        format!(
                            "当前 path = {} 会覆盖 vueLanguageServerVersion 并导致 Vue 2 解析失败；\
                             推荐删除该行由 IDE 按 {expected} 自动选择，或指向 \
                             tools/vue-language-server-versions/{expected}/node_modules/.bin/vue-language-server[.cmd]。",
                            actual.as_deref().unwrap_or("缺失")
                        ),
                    )
                } else {
                    (
                        "tools.vue-language-server.path does not target Vue 2".into(),
                        format!(
                            "Current path = {} overrides vueLanguageServerVersion and breaks Vue 2; \
                             remove it so the IDE resolves {expected} automatically, or point it at \
                             tools/vue-language-server-versions/{expected}/node_modules/.bin/vue-language-server[.cmd].",
                            actual.as_deref().unwrap_or("missing")
                        ),
                    )
                };
                (title, detail)
            }
        }
    }
}

/// Whether `value` is accepted by OpenIDEA for a Vue 2 project: `3.0.x` or an
/// exact `3.0.<patch>` (e.g. `3.0.11`). `latest`, `3`, `3.1+` and ranges are not.
pub fn vue_two_version_ok(value: &str) -> bool {
    let value = value.trim().trim_matches('"').trim_matches('\'').trim();
    if value == "3.0.x" {
        return true;
    }
    let Some(core) = value.strip_prefix("3.0.") else {
        return false;
    };
    !core.is_empty() && core.bytes().all(|b| b.is_ascii_digit())
}

/// Whether an explicit `tools.vue-language-server.path` is compatible with Vue 2.
pub fn tool_path_ok(path: &str) -> bool {
    let path = path.replace('\\', "/");
    let path = path.to_ascii_lowercase();
    if path.contains("vue-language-server-versions/") {
        // IDE-managed release path: must select 3.0.x, not latest or 3.1+.
        let Some(release) = path.split("vue-language-server-versions/").nth(1) else {
            return false;
        };
        let release = release.split('/').next().unwrap_or("");
        return vue_two_version_ok(release);
    }
    // A local/custom path can be valid if it names a 3.0.x server; otherwise
    // we cannot prove compatibility and treat it as an override to review.
    path.contains("3.0.") && !path.contains("3.1.") && !path.contains("3.2.")
}

/// The expected TOML block a Vue 2 project should have.
pub fn snippet(expected_version: &str, tool_path: Option<&str>) -> String {
    let mut out = format!(
        "[toolDownloads]\nvueLanguageServerVersion = {}\n\n\
         [languageServers.vtsls]\nenabled = true\n\n\
         [languageServers.vue-language-server]\nenabled = true\n",
        toml_string(expected_version)
    );
    if let Some(path) = tool_path
        && !path.trim().is_empty()
    {
        out.push_str(&format!(
            "\n[tools.vue-language-server]\npath = {}\n",
            toml_string(path.trim())
        ));
    } else {
        out.push_str(&format!(
            "\n# 默认由 IDE 按 vueLanguageServerVersion 自动下载并选择运行文件：\n\
             # Windows: %LOCALAPPDATA%\\ai.l0ng.openidea\\tools\\vue-language-server-versions\\{expected_version}\\node_modules\\.bin\\vue-language-server.cmd\n\
             # macOS:   ~/Library/Application Support/ai.l0ng.openidea/tools/vue-language-server-versions/{expected_version}/node_modules/.bin/vue-language-server\n\
             # Linux:   ~/.local/share/ai.l0ng.openidea/tools/vue-language-server-versions/{expected_version}/node_modules/.bin/vue-language-server\n\
             # 仅当全局 settings.toml 的 path 指向 3.1+ 时才需要覆盖：\n\
             # [tools.vue-language-server]\n\
             # path = \".../tools/vue-language-server-versions/{expected_version}/node_modules/.bin/vue-language-server.cmd\"\n"
        ));
    }
    out
}

/// Inspects `.openidea/settings.toml` text (empty when the file is absent).
pub fn analyze(text: &str, expected_version: &str) -> Vec<IdeIssue> {
    let doc = TomlDoc::parse(text);
    let mut issues = Vec::new();
    let version = doc.value("toolDownloads", "vueLanguageServerVersion");
    if !version.as_deref().is_some_and(vue_two_version_ok) {
        issues.push(IdeIssue::VueVersion {
            actual: version,
            expected: expected_version.to_owned(),
        });
    }
    let vtsls = doc.value("languageServers.vtsls", "enabled");
    if vtsls.as_deref() != Some("true") {
        issues.push(IdeIssue::VtslsEnabled { actual: vtsls });
    }
    let vue_server = doc.value("languageServers.vue-language-server", "enabled");
    if vue_server.as_deref() != Some("true") {
        issues.push(IdeIssue::VueServerEnabled { actual: vue_server });
    }
    if let Some(path) = doc.value("tools.vue-language-server", "path")
        && !tool_path_ok(&path)
    {
        issues.push(IdeIssue::ToolPath {
            actual: Some(path),
            expected: expected_version.to_owned(),
        });
    }
    issues
}

/// Patches every fixable issue in `.openidea/settings.toml`.
/// A `tool_path` is only written when supplied; otherwise an incompatible
/// `path` override is deleted so the IDE can resolve `expected_version`.
pub fn patch(text: &str, expected_version: &str, tool_path: Option<&str>) -> String {
    let mut out = text.to_owned();
    for issue in analyze(&out, expected_version) {
        out = issue.fix(&out, tool_path);
    }
    out
}

/// Current status line for one of the four settings, for the report view.
pub fn status_line(text: &str, section: &str, key: &str, expected: &str) -> String {
    let doc = TomlDoc::parse(text);
    let actual = doc.value(section, key);
    match actual {
        Some(value) if value == expected => format!("✓ [{section}] {key} = {value}"),
        Some(value) => format!("✗ [{section}] {key} = {value}（期望 {expected}）"),
        None => format!("✗ [{section}] {key} 缺失（期望 {expected}）"),
    }
}

/// Replaces the release segment in an IDE-managed path with `expected_version`.
pub fn rewrite_path_release(path: &str, expected_version: &str) -> Option<String> {
    let marker = if path.contains("vue-language-server-versions\\") {
        "vue-language-server-versions\\"
    } else if path.contains("vue-language-server-versions/") {
        "vue-language-server-versions/"
    } else {
        return None;
    };
    let (prefix, rest) = path.split_once(marker)?;
    let sep = if marker.ends_with('\\') { '\\' } else { '/' };
    let tail = rest
        .split(sep)
        .skip(1)
        .collect::<Vec<_>>()
        .join(&sep.to_string());
    if tail.is_empty() {
        return None;
    }
    Some(format!("{prefix}{marker}{expected_version}{sep}{tail}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_and_root_dotted_keys() {
        let text = "\
# project settings
languageServers.vtsls.enabled = false

[languages.node]
interpreter = \"\"

[toolDownloads] # downloads
vueLanguageServerVersion = \"3.1.0\" # too new

[tools.vue-language-server]
path = \"C:/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd\"
";
        let doc = TomlDoc::parse(text);
        assert_eq!(
            doc.value("toolDownloads", "vueLanguageServerVersion")
                .as_deref(),
            Some("3.1.0")
        );
        assert_eq!(
            doc.value("languages.node", "interpreter").as_deref(),
            Some("")
        );
        assert_eq!(
            doc.value("languageServers.vtsls", "enabled").as_deref(),
            Some("false")
        );
        assert_eq!(doc.sections.len(), 3);
    }

    #[test]
    fn upsert_preserves_comments_and_creates_sections() {
        let text = "\
# header
[toolDownloads]
vueLanguageServerVersion = \"3.1.0\" # current

[languageServers.vtsls]
enabled = false
";
        let patched = upsert(
            text,
            "toolDownloads",
            "vueLanguageServerVersion",
            "\"3.0.11\"",
        );
        assert!(patched.contains("# header"));
        assert!(patched.contains("vueLanguageServerVersion = \"3.0.11\" # current"));
        assert_eq!(
            TomlDoc::parse(&patched)
                .value("toolDownloads", "vueLanguageServerVersion")
                .as_deref(),
            Some("3.0.11")
        );

        let patched = upsert(
            &patched,
            "languageServers.vue-language-server",
            "enabled",
            "true",
        );
        assert_eq!(
            TomlDoc::parse(&patched)
                .value("languageServers.vue-language-server", "enabled")
                .as_deref(),
            Some("true")
        );
        assert!(patched.contains("[languageServers.vtsls]\nenabled = false\n"));
        assert_eq!(patched.matches("[toolDownloads]").count(), 1);
    }

    #[test]
    fn detects_all_missing_settings_and_patches_them() {
        let issues = analyze("", DEFAULT_VUE_LS_VERSION);
        assert_eq!(issues.len(), 3);
        assert_eq!(issues[0].key(), "settings-vue-version");
        assert_eq!(issues[1].key(), "settings-vtsls");
        assert_eq!(issues[2].key(), "settings-vue-server");

        let patched = patch("", DEFAULT_VUE_LS_VERSION, None);
        assert!(
            analyze(&patched, DEFAULT_VUE_LS_VERSION).is_empty(),
            "{patched}"
        );
        assert!(patched.contains("vueLanguageServerVersion = \"3.0.11\""));
        assert!(patched.contains("[languageServers.vtsls]\nenabled = true"));
        assert!(patched.contains("[languageServers.vue-language-server]\nenabled = true"));
    }

    #[test]
    fn detects_incompatible_version_and_tool_path_override() {
        let text = "\
[toolDownloads]
vueLanguageServerVersion = \"latest\"

[languageServers.vtsls]
enabled = true

[languageServers.vue-language-server]
enabled = true

[tools.vue-language-server]
path = \"C:/tools/vue-language-server-versions/latest/node_modules/.bin/vue-language-server.cmd\"
";
        let issues = analyze(text, DEFAULT_VUE_LS_VERSION);
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().any(|i| i.key() == "settings-vue-version"));
        assert!(issues.iter().any(|i| i.key() == "settings-tool-path"));

        let patched = patch(text, DEFAULT_VUE_LS_VERSION, None);
        assert!(
            analyze(&patched, DEFAULT_VUE_LS_VERSION).is_empty(),
            "{patched}"
        );
        assert!(!patched.contains("[tools.vue-language-server]"));
    }

    #[test]
    fn accepts_three_zero_x_and_exact_versions() {
        for version in ["3.0.11", "3.0.8", "3.0.x", "\"3.0.11\""] {
            assert!(vue_two_version_ok(version), "{version}");
        }
        for version in ["latest", "3", "3.1.0", "3.2.1", "^3.0.0", "../local", ""] {
            assert!(!vue_two_version_ok(version), "{version}");
        }
    }

    #[test]
    fn rewrites_managed_path_release() {
        let path = "C:/Users/me/AppData/Local/ai.l0ng.openidea/tools/vue-language-server-versions/3.1.0/node_modules/.bin/vue-language-server.cmd";
        assert_eq!(
            rewrite_path_release(path, "3.0.11").as_deref(),
            Some(
                "C:/Users/me/AppData/Local/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd"
            )
        );
        let rewritten = rewrite_path_release(path, "3.0.11").unwrap();
        assert!(tool_path_ok(&rewritten));
        assert!(!tool_path_ok(path));
    }
}
