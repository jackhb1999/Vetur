//! Inspection and format-preserving repair of `.openidea/settings.toml`.
//!
//! OpenIDEA's Vue 2 hybrid mode is controlled by project-overridable settings:
//! `toolDownloads.vueLanguageServerVersion`, `languageServers.vtsls.enabled`,
//! and — only when the plugin settings name a target — `tools.vue-language-server.path`
//! and `languages.node.interpreter`. The plugin reads the project's own settings
//! file (the global one lives outside the project and is not visible without an
//! `fs.read` grant).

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
    // Only a real header line (`[section]`, not `# [section]` in a comment).
    let mut offset = 0;
    let mut found = None;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        if line.trim() == header {
            found = Some((offset, offset + raw.len()));
            break;
        }
        offset += raw.len();
    }
    let Some((pos, header_end)) = found else {
        return text.to_owned();
    };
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
    /// `[tools.vue-language-server] path` does not match the path configured in
    /// the plugin settings (`expected: Some`), or does not name a Vue-2 compatible
    /// vue-language-server executable (`expected: None`).
    ToolPath {
        actual: Option<String>,
        expected: Option<String>,
    },
    /// `[languages.node] interpreter` does not match the interpreter configured
    /// in the plugin settings (`expected: Some`), or does not name a node
    /// executable (`expected: None`).
    NodeInterpreter {
        actual: Option<String>,
        expected: Option<String>,
    },
}

impl IdeIssue {
    pub fn key(&self) -> &'static str {
        match self {
            Self::VueVersion { .. } => "settings-vue-version",
            Self::VtslsEnabled { .. } => "settings-vtsls",
            Self::ToolPath { .. } => "settings-tool-path",
            Self::NodeInterpreter { .. } => "settings-node-interpreter",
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

    /// The exact fix for this issue.
    pub fn fix(&self, text: &str) -> String {
        match self {
            Self::VueVersion { expected, .. } => upsert(
                text,
                "toolDownloads",
                "vueLanguageServerVersion",
                &toml_string(expected),
            ),
            Self::VtslsEnabled { .. } => upsert(text, "languageServers.vtsls", "enabled", "true"),
            Self::ToolPath {
                expected: Some(wanted),
                ..
            } => upsert(
                text,
                "tools.vue-language-server",
                "path",
                &toml_string(wanted),
            ),
            // An invalid override is removed so the IDE resolves the managed
            // runtime from vueLanguageServerVersion again.
            Self::ToolPath { expected: None, .. } => {
                remove_entry(text, "tools.vue-language-server", "path")
            }
            Self::NodeInterpreter {
                expected: Some(wanted),
                ..
            } => set_node_interpreter(text, Some(wanted)),
            Self::NodeInterpreter { expected: None, .. } => {
                remove_entry(text, "languages.node", "interpreter")
            }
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
            Self::VtslsEnabled { actual } => {
                let (title, detail) = if chinese {
                    (
                        "[languageServers.vtsls] enabled 应为 true".to_owned(),
                        format!(
                            "Vue 2 hybrid 模式需要 vtsls 与 vue-language-server；\
                             项目级 enabled = true 可覆盖全局关闭。当前：{}。",
                            actual.as_deref().unwrap_or("缺失")
                        ),
                    )
                } else {
                    (
                        "[languageServers.vtsls] enabled should be true".to_owned(),
                        format!(
                            "Vue 2 hybrid mode needs vtsls enabled; a project-level enabled = true \
                             overrides a global disable. Current: {}.",
                            actual.as_deref().unwrap_or("missing")
                        ),
                    )
                };
                (title, detail)
            }
            Self::ToolPath { actual, expected } => {
                let actual_text =
                    actual
                        .as_deref()
                        .unwrap_or(if chinese { "缺失" } else { "missing" });
                if let Some(expected) = expected {
                    let (title, detail) = if chinese {
                        (
                            "tools.vue-language-server.path 与插件设置不一致".into(),
                            format!(
                                "插件设置中已指定 vueLanguageServerExecutablePath = {expected}；\
                                 项目 .openidea/settings.toml 的 [tools.vue-language-server] path 当前为 {actual_text}。\
                                 点击修复会按插件设置写入该路径。"
                            ),
                        )
                    } else {
                        (
                            "tools.vue-language-server.path does not match the plugin setting"
                                .into(),
                            format!(
                                "The plugin's vueLanguageServerExecutablePath is {expected}, while \
                                 [tools.vue-language-server] path in .openidea/settings.toml is \
                                 {actual_text}. The fix writes the path from the plugin setting."
                            ),
                        )
                    };
                    return (title, detail);
                }
                let (title, detail) = if chinese {
                    (
                        "tools.vue-language-server.path 未指向 Vue 2 兼容的可执行文件".into(),
                        format!(
                            ".openidea/settings.toml 的 [tools.vue-language-server] path = {actual_text} \
                             不是 Vue 2 兼容的 vue-language-server 可执行文件（Windows 应为 vue-language-server.cmd，\
                             macOS/Linux 应为 vue-language-server；IDE 托管目录应为 \
                             tools/vue-language-server-versions/3.0.x/）。\
                             在侧边栏「路径设置」或「操作」里重新选择可执行文件，或点击修复移除该 path，\
                             由 IDE 按 vueLanguageServerVersion 自动解析。"
                        ),
                    )
                } else {
                    (
                        "tools.vue-language-server.path is not a Vue 2 vue-language-server".into(),
                        format!(
                            "[tools.vue-language-server] path = {actual_text} in .openidea/settings.toml is \
                             not a Vue 2 compatible vue-language-server executable (expected \
                             vue-language-server.cmd on Windows, vue-language-server on macOS/Linux; \
                             under tools/vue-language-server-versions/3.0.x/ for the managed runtime). \
                             Pick the executable again in the sidebar's path settings, or let the fix \
                             remove the path so the IDE resolves vueLanguageServerVersion."
                        ),
                    )
                };
                (title, detail)
            }
            Self::NodeInterpreter { actual, expected } => {
                let actual_text =
                    actual
                        .as_deref()
                        .unwrap_or(if chinese { "缺失" } else { "missing" });
                if let Some(expected) = expected {
                    let (title, detail) = if chinese {
                        (
                            "[languages.node] interpreter 与插件设置不一致".into(),
                            format!(
                                "Vue 2 适配 Node 14–18；插件设置中已指定 nodeInterpreterPath = {expected}，\
                                 项目 .openidea/settings.toml 的 [languages.node] interpreter 当前为 {actual_text}。\
                                 点击修复会写入该解释器，并在缺失时补上 packageManager = \"npm\" 与 runtime = \"node\"。"
                            ),
                        )
                    } else {
                        (
                            "[languages.node] interpreter does not match the plugin setting".into(),
                            format!(
                                "Vue 2 targets Node 14–18. The plugin's nodeInterpreterPath is {expected}, \
                                 while [languages.node] interpreter in .openidea/settings.toml is \
                                 {actual_text}. The fix writes that interpreter and adds packageManager = \
                                 \"npm\" and runtime = \"node\" when they are missing."
                            ),
                        )
                    };
                    return (title, detail);
                }
                let (title, detail) = if chinese {
                    (
                        "[languages.node] interpreter 不是 node 可执行文件".into(),
                        format!(
                            "Vue 2 适配 Node 14–18；.openidea/settings.toml 的 [languages.node] interpreter = {actual_text} \
                             不是 node 可执行文件（Windows 应为 node.exe，macOS/Linux 应为 bin/node）。\
                             在侧边栏「路径设置」或「操作」里重新选择 node 可执行文件，或点击修复移除该项。"
                        ),
                    )
                } else {
                    (
                        "[languages.node] interpreter is not a node executable".into(),
                        format!(
                            "Vue 2 targets Node 14–18; [languages.node] interpreter = {actual_text} in \
                             .openidea/settings.toml is not a node executable (expected node.exe on \
                             Windows, bin/node on macOS/Linux). Pick the node executable again in the \
                             sidebar's path settings, or let the fix remove the entry."
                        ),
                    )
                };
                (title, detail)
            }
        }
    }
}

/// What the plugin settings ask `.openidea/settings.toml` to contain.
///
/// `tool_path` and `node_interpreter` are optional: when the matching plugin
/// setting is empty, the value present in the file is only validated; when it
/// is set, the file must use exactly that path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expected<'a> {
    pub version: &'a str,
    pub tool_path: Option<&'a str>,
    pub node_interpreter: Option<&'a str>,
}

impl<'a> Expected<'a> {
    pub fn new(version: &'a str) -> Self {
        Self {
            version,
            ..Self::default()
        }
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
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
///
/// A path under the IDE's managed `vue-language-server-versions/<release>` tree
/// must select the 3.0.x line; any other path is accepted when its file name is
/// a `vue-language-server` executable.
pub fn tool_path_ok(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    if lower.contains("vue-language-server-versions/") {
        let release = lower
            .split("vue-language-server-versions/")
            .nth(1)
            .and_then(|rest| rest.split('/').next())
            .unwrap_or("");
        return vue_two_version_ok(release);
    }
    crate::runtime::looks_like_vue_language_server(path)
}

/// The recommended TOML block a Vue 2 project should have.
pub fn snippet(expected: &Expected) -> String {
    let mut out = format!(
        "[toolDownloads]\nvueLanguageServerVersion = {}\n\n\
         [languageServers.vtsls]\nenabled = true\n",
        toml_string(expected.version)
    );
    out.push_str(
        "\n# Vue 2 适配 Node 14–18；可执行文件路径在 Vue2 侧边栏「路径设置」里选择并写入：\n\
         # [tools.vue-language-server]\n\
         # path = \".../tools/vue-language-server-versions/<版本>/node_modules/.bin/vue-language-server.cmd\"\n\
         # [languages.node]\n\
         # interpreter = \".../node\"\n",
    );
    out
}

/// Writes (or clears, for `None`) `[tools.vue-language-server] path`.
pub fn set_tool_path(text: &str, path: Option<&str>) -> String {
    match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(path) => upsert(
            text,
            "tools.vue-language-server",
            "path",
            &toml_string(path),
        ),
        None => remove_entry(text, "tools.vue-language-server", "path"),
    }
}

/// Writes (or clears, for `None`) `[languages.node] interpreter`, supplying the
/// package manager / runtime defaults when the file has none.
pub fn set_node_interpreter(text: &str, interpreter: Option<&str>) -> String {
    let Some(interpreter) = interpreter.map(str::trim).filter(|p| !p.is_empty()) else {
        return remove_entry(text, "languages.node", "interpreter");
    };
    let out = upsert(
        text,
        "languages.node",
        "interpreter",
        &toml_string(interpreter),
    );
    let doc = TomlDoc::parse(&out);
    let out = if doc.value("languages.node", "packageManager").is_none() {
        upsert(&out, "languages.node", "packageManager", "\"npm\"")
    } else {
        out
    };
    if doc.value("languages.node", "runtime").is_none() {
        upsert(&out, "languages.node", "runtime", "\"node\"")
    } else {
        out
    }
}

/// Inspects `.openidea/settings.toml` text (empty when the file is absent).
pub fn analyze(text: &str, expected: &Expected) -> Vec<IdeIssue> {
    let doc = TomlDoc::parse(text);
    let mut issues = Vec::new();
    let version = doc.value("toolDownloads", "vueLanguageServerVersion");
    if !version.as_deref().is_some_and(vue_two_version_ok) {
        issues.push(IdeIssue::VueVersion {
            actual: version,
            expected: expected.version.to_owned(),
        });
    }
    let vtsls = doc.value("languageServers.vtsls", "enabled");
    if vtsls.as_deref() != Some("true") {
        issues.push(IdeIssue::VtslsEnabled { actual: vtsls });
    }
    // The two paths live in `.openidea/settings.toml`. A plugin setting names
    // the expected path (the file must use exactly it); when the setting is
    // empty, a present value is only validated (absent = not checked).
    let path = doc.value("tools.vue-language-server", "path");
    if let Some(wanted) = non_empty(expected.tool_path) {
        if path.as_deref() != Some(wanted) {
            issues.push(IdeIssue::ToolPath {
                actual: path,
                expected: Some(wanted.to_owned()),
            });
        }
    } else if let Some(actual) = path
        && !tool_path_ok(&actual)
    {
        issues.push(IdeIssue::ToolPath {
            actual: Some(actual),
            expected: None,
        });
    }
    let interpreter = doc.value("languages.node", "interpreter");
    if let Some(wanted) = non_empty(expected.node_interpreter) {
        if interpreter.as_deref() != Some(wanted) {
            issues.push(IdeIssue::NodeInterpreter {
                actual: interpreter,
                expected: Some(wanted.to_owned()),
            });
        }
    } else if let Some(actual) = interpreter
        && !crate::runtime::looks_like_node(&actual)
    {
        issues.push(IdeIssue::NodeInterpreter {
            actual: Some(actual),
            expected: None,
        });
    }
    issues
}

/// Patches every fixable issue in `.openidea/settings.toml`.
pub fn patch(text: &str, expected: &Expected) -> String {
    let mut out = text.to_owned();
    for issue in analyze(&out, expected) {
        out = issue.fix(&out);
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
        // Only the version and vtsls are always checked.
        let issues = analyze("", &Expected::new(DEFAULT_VUE_LS_VERSION));
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].key(), "settings-vue-version");
        assert_eq!(issues[1].key(), "settings-vtsls");

        let patched = patch("", &Expected::new(DEFAULT_VUE_LS_VERSION));
        assert!(
            analyze(&patched, &Expected::new(DEFAULT_VUE_LS_VERSION)).is_empty(),
            "{patched}"
        );
        assert!(patched.contains("vueLanguageServerVersion = \"3.0.11\""));
        assert!(patched.contains("[languageServers.vtsls]\nenabled = true"));
        // The vue-language-server enabled flag does not exist; it is neither
        // reported nor written.
        assert!(!patched.contains("languageServers.vue-language-server"));
    }

    #[test]
    fn validates_the_tool_path_when_it_is_present() {
        let expected = Expected::new(DEFAULT_VUE_LS_VERSION);
        let managed = |release: &str| {
            format!(
                "
[tools.vue-language-server]
path = \"C:/tools/vue-language-server-versions/{release}/node_modules/.bin/vue-language-server.cmd\"
"
            )
        };
        // Absent: not checked.
        assert!(
            !analyze("", &expected)
                .iter()
                .any(|i| i.key() == "settings-tool-path")
        );
        // Valid managed release and a custom executable.
        for good in [
            managed("3.0.11"),
            "
[tools.vue-language-server]
path = \"C:/tools/vue-language-server.cmd\"
"
            .into(),
            "
[tools.vue-language-server]
path = \"/usr/local/bin/vue-language-server\"
"
            .into(),
        ] {
            assert!(
                !analyze(&good, &expected)
                    .iter()
                    .any(|i| i.key() == "settings-tool-path"),
                "{good}"
            );
        }
        // Invalid: a non-3.0.x managed release or a non-executable file.
        for bad in [
            managed("latest"),
            managed("3.2.0"),
            "
[tools.vue-language-server]
path = \"C:/tools/vue-language-server-versions/3.2.0/node_modules/.bin/vue-language-server.cmd\"
"
            .into(),
            "
[tools.vue-language-server]
path = \"C:/tools/foo.exe\"
"
            .into(),
        ] {
            let issues = analyze(&bad, &expected);
            assert!(
                issues.iter().any(|i| i.key() == "settings-tool-path"),
                "{bad}"
            );
            let patched = patch(&bad, &expected);
            assert!(
                !analyze(&patched, &expected)
                    .iter()
                    .any(|i| i.key() == "settings-tool-path"),
                "{patched}"
            );
            assert!(
                !patched.contains("[tools.vue-language-server]"),
                "{patched}"
            );
        }
    }

    #[test]
    fn validates_the_node_interpreter_when_it_is_present() {
        let expected = Expected::new(DEFAULT_VUE_LS_VERSION);
        // Absent: not checked.
        assert!(
            !analyze("", &expected)
                .iter()
                .any(|i| i.key() == "settings-node-interpreter")
        );
        // Valid interpreters.
        for good in [
            "[languages.node]
interpreter = \"C:/Program Files/nodejs/node.exe\"
",
            "[languages.node]
interpreter = \"/usr/local/bin/node\"
",
        ] {
            assert!(
                !analyze(good, &expected)
                    .iter()
                    .any(|i| i.key() == "settings-node-interpreter"),
                "{good}"
            );
        }
        // An invalid interpreter is reported and removed by the fix.
        let bad = "[languages.node]
interpreter = \"/usr/local/bin/npm\"
";
        let issues = analyze(bad, &expected);
        assert!(
            issues
                .iter()
                .any(|i| i.key() == "settings-node-interpreter"),
            "{issues:?}"
        );
        let patched = patch(bad, &expected);
        assert!(!patched.contains("interpreter"), "{patched}");
        assert!(
            analyze(&patched, &expected).is_empty(),
            "no issue after removing it: {patched}"
        );
    }

    #[test]
    fn set_node_interpreter_keeps_existing_package_manager_and_runtime() {
        let text = "[languages.node]
interpreter = \"C:/old/node.exe\"
packageManager = \"yarn\"
runtime = \"bun\"
";
        let patched = set_node_interpreter(text, Some("C:/new/node.exe"));
        assert!(
            patched.contains("interpreter = \"C:/new/node.exe\""),
            "{patched}"
        );
        assert!(patched.contains("packageManager = \"yarn\""), "{patched}");
        assert!(patched.contains("runtime = \"bun\""), "{patched}");

        // A fresh section gets the defaults.
        let patched = set_node_interpreter("", Some("C:/new/node.exe"));
        assert!(patched.contains("packageManager = \"npm\""), "{patched}");
        assert!(patched.contains("runtime = \"node\""), "{patched}");

        // Clearing removes the key.
        let cleared = set_node_interpreter(&patched, None);
        assert!(!cleared.contains("interpreter"), "{cleared}");
    }

    #[test]
    fn compares_the_path_with_the_plugin_setting_when_it_is_set() {
        let wanted = "C:/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd";
        let expected = Expected {
            tool_path: Some(wanted),
            ..Expected::new(DEFAULT_VUE_LS_VERSION)
        };
        // Missing in the file: reported and written by the fix.
        let issues = analyze("", &expected);
        assert!(issues.iter().any(|i| i.key() == "settings-tool-path"));
        let patched = patch("", &expected);
        assert!(patched.contains(wanted), "{patched}");
        assert!(
            !analyze(&patched, &expected)
                .iter()
                .any(|i| i.key() == "settings-tool-path"),
            "{patched}"
        );
        // A different value is rewritten to the expected one.
        let text = "[tools.vue-language-server]
path = \"C:/other/vue-language-server.cmd\"
";
        let patched = patch(text, &expected);
        assert!(patched.contains(wanted), "{patched}");
    }

    #[test]
    fn compares_the_node_interpreter_with_the_plugin_setting_when_it_is_set() {
        let node = "C:/Program Files/nodejs/node.exe";
        let expected = Expected {
            node_interpreter: Some(node),
            ..Expected::new(DEFAULT_VUE_LS_VERSION)
        };
        let issues = analyze("", &expected);
        assert!(
            issues
                .iter()
                .any(|i| i.key() == "settings-node-interpreter")
        );
        let patched = patch("", &expected);
        assert!(
            patched.contains(r#"interpreter = "C:/Program Files/nodejs/node.exe""#),
            "{patched}"
        );
        assert!(patched.contains("packageManager = \"npm\""), "{patched}");
        assert!(
            !analyze(&patched, &expected)
                .iter()
                .any(|i| i.key() == "settings-node-interpreter"),
            "{patched}"
        );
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
}
