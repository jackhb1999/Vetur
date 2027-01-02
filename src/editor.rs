//! Editor integration: diagnostics and quick fixes in `jsconfig.json` / `tsconfig.json`.
//!
//! The side bar is easy to miss, so every finding is also underlined on the line that
//! causes it and offered as a quick fix at the caret.

use crate::config::{self, ConfigIssue, ConfigState};
use crate::diagnostics::{self, Severity as Finding};
use crate::ide_settings::{self, IdeIssue, TomlDoc};
use crate::jsonc::Node;
use crate::vue::{self, ProjectFiles, VueProject};
use openidea_plugin::diagnostics::DiagnosticsProvider;
use openidea_plugin::providers::{CodeAction, Document, Providers};
use openidea_plugin::{Diagnostic, Location, Position, Range, Severity, TextEdit, host, text};

/// Whether `path` is one of the config files this plugin reports in.
pub fn is_config(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    matches!(name, "jsconfig.json" | "tsconfig.json")
}

/// Whether `path` is the project's `.openidea/settings.toml`.
pub fn is_ide_settings(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized == ide_settings::SETTINGS_PATH
        || normalized.ends_with(&format!("/{}", ide_settings::SETTINGS_PATH))
}

/// The config's file name, as `ConfigState` names it.
fn config_name(path: &str) -> &'static str {
    if path.rsplit(['/', '\\']).next() == Some("tsconfig.json") {
        "tsconfig.json"
    } else {
        "jsconfig.json"
    }
}

/// Reads project files on the editing path, where there is no `Invocation`.
struct HostFiles(host::Project);

impl ProjectFiles for HostFiles {
    fn read(&self, rel: &str) -> Option<String> {
        self.0.read_file(rel).ok()
    }
}

fn project() -> Option<host::Project> {
    host::invoking_project().or_else(|| host::projects().ok()?.into_iter().next())
}

/// The open project when it matches the plugin's activation markers; outside
/// those projects the editor providers stay silent.
fn active_project() -> Option<host::Project> {
    project().filter(crate::workspace_matches)
}

/// The project's Vue facts and the issues of an unsaved config document.
fn analyze(doc: &Document) -> Option<(VueProject, ConfigState, Vec<ConfigIssue>)> {
    if !is_config(&doc.path) {
        return None;
    }
    let files = HostFiles(active_project()?);
    let project = vue::detect(&files)?;
    let state = ConfigState::from_text(config_name(&doc.path), &doc.text);
    let settings = crate::Settings::load().config;
    let issues = config::analyze(&state, &project, &settings);
    Some((project, state, issues))
}

/// The bytes to underline for `issue`: the key itself, or an empty span at the
/// enclosing object's opening brace when the key is missing.
fn underline(root: &Node, issue: &ConfigIssue) -> (usize, usize) {
    let options = root.member("compilerOptions");
    let options_at = options.map_or(root.span.0, |m| m.value.span.0);
    match issue {
        ConfigIssue::Option { key: "include", .. } => key_or(root, "include", root.span.0),
        ConfigIssue::Option { key, .. } => options.map_or((options_at, options_at), |m| {
            key_or(&m.value, key, options_at)
        }),
        ConfigIssue::VueCompilerOptions { .. } => key_or(root, "vueCompilerOptions", root.span.0),
        ConfigIssue::Alias => options.map_or((root.span.0, root.span.0), |m| {
            key_or(&m.value, "paths", options_at)
        }),
        ConfigIssue::Missing | ConfigIssue::InvalidJson | ConfigIssue::Extends(_) => (0, 0),
    }
}

/// The span of `key` in `node`, or an empty span at `fallback`.
fn key_or(node: &Node, key: &str, fallback: usize) -> (usize, usize) {
    node.member(key)
        .map_or((fallback, fallback), |m| m.key_span)
}

/// The range to mark: the key's span, or the whole line an empty span sits on.
fn highlight(text: &str, span: (usize, usize)) -> Range {
    let (start, end) = (span.0.min(text.len()), span.1.min(text.len()));
    if start != end {
        return Range::new(text::position(text, start), text::position(text, end));
    }
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    Range::new(
        text::position(text, line_start),
        text::position(text, line_end),
    )
}

fn sdk_severity(severity: Finding) -> Severity {
    match severity {
        Finding::Error => Severity::Error,
        Finding::Warning => Severity::Warning,
        Finding::Info => Severity::Info,
    }
}

/// The quick fix that resolves `issue` on its own.
fn fix_title(issue: &ConfigIssue, chinese: bool) -> String {
    let (en, zh) = match issue {
        ConfigIssue::Option {
            key: "strictFunctionTypes",
            ..
        } => (
            "Set compilerOptions.strictFunctionTypes = true",
            "设置 compilerOptions.strictFunctionTypes = true",
        ),
        ConfigIssue::Option { key: "allowJs", .. } => (
            "Set compilerOptions.allowJs = true",
            "设置 compilerOptions.allowJs = true",
        ),
        ConfigIssue::Option {
            key: "moduleResolution",
            ..
        } => (
            "Set compilerOptions.moduleResolution = \"node\"",
            "设置 compilerOptions.moduleResolution = \"node\"",
        ),
        ConfigIssue::Option {
            key: "experimentalDecorators",
            ..
        } => (
            "Set compilerOptions.experimentalDecorators = true",
            "设置 compilerOptions.experimentalDecorators = true",
        ),
        ConfigIssue::Option { key: "include", .. } => (
            "Add \"include\": [\"src/**/*\"]",
            "添加 \"include\": [\"src/**/*\"]",
        ),
        ConfigIssue::Alias => (
            "Add baseUrl and paths[\"@/*\"] → src/*",
            "添加 baseUrl 与 paths[\"@/*\"] → src/*",
        ),
        ConfigIssue::VueCompilerOptions { expected, .. } => {
            if expected.get("target").and_then(|t| t.as_f64()) == Some(2.7) {
                (
                    "Set vueCompilerOptions.target = 2.7",
                    "设置 vueCompilerOptions.target = 2.7",
                )
            } else {
                (
                    "Set vueCompilerOptions.target = 2",
                    "设置 vueCompilerOptions.target = 2",
                )
            }
        }
        ConfigIssue::Missing => (
            "Create a Vue 2 jsconfig.json",
            "创建适配 Vue 2 的 jsconfig.json",
        ),
        ConfigIssue::InvalidJson | ConfigIssue::Extends(_) => ("Fix this setting", "修复此配置"),
        ConfigIssue::Option { .. } => ("Fix this setting", "修复此配置"),
    };
    if chinese {
        zh.to_owned()
    } else {
        en.to_owned()
    }
}

/// The TOML section and key an IDE-settings issue points at.
fn ide_issue_location(issue: &IdeIssue) -> (&'static str, &'static str) {
    match issue {
        IdeIssue::VueVersion { .. } => ("toolDownloads", "vueLanguageServerVersion"),
        IdeIssue::VtslsEnabled { .. } => ("languageServers.vtsls", "enabled"),
        IdeIssue::ToolPath { .. } => ("tools.vue-language-server", "path"),
        IdeIssue::NodeInterpreter { .. } => ("languages.node", "interpreter"),
    }
}

fn underline_ide(text: &str, issue: &IdeIssue) -> (usize, usize) {
    let doc = TomlDoc::parse(text);
    let (section, key) = ide_issue_location(issue);
    doc.get(section, key).map_or((0, 0), |e| e.value_span)
}

fn ide_fix_title(issue: &IdeIssue, chinese: bool) -> String {
    let (en, zh) = match issue {
        IdeIssue::VueVersion { expected, .. } => (
            format!("Set vueLanguageServerVersion = \"{expected}\""),
            format!("设置 vueLanguageServerVersion = \"{expected}\""),
        ),
        IdeIssue::VtslsEnabled { .. } => (
            "Set [languageServers.vtsls] enabled = true".into(),
            "设置 [languageServers.vtsls] enabled = true".into(),
        ),
        IdeIssue::ToolPath { .. } => (
            "Remove the invalid tools.vue-language-server.path".into(),
            "移除无效的 tools.vue-language-server.path".into(),
        ),
        IdeIssue::NodeInterpreter { .. } => (
            "Remove the invalid [languages.node] interpreter".into(),
            "移除无效的 [languages.node] interpreter".into(),
        ),
    };
    if chinese { zh } else { en }
}

fn analyze_ide(doc: &Document) -> Option<Vec<IdeIssue>> {
    if !is_ide_settings(&doc.path) || active_project().is_none() {
        return None;
    }
    let settings = crate::Settings::load();
    Some(ide_settings::analyze(&doc.text, &settings.expected()))
}

impl DiagnosticsProvider for crate::Vetur {
    fn diagnostics(&mut self, doc: &Document) -> Vec<Diagnostic> {
        let chinese = host::locale().starts_with("zh");
        if let Some(issues) = analyze_ide(doc) {
            return issues
                .iter()
                .map(|issue| {
                    let (title, _) = issue.describe(chinese);
                    let mut diagnostic = Diagnostic::new(
                        highlight(&doc.text, underline_ide(&doc.text, issue)),
                        if issue.is_error() {
                            Severity::Error
                        } else {
                            Severity::Warning
                        },
                        title,
                    );
                    diagnostic.code = Some(issue.key().into());
                    diagnostic.source = Some("Vue2".into());
                    diagnostic
                })
                .collect();
        }
        let Some((_, state, issues)) = analyze(doc) else {
            return Vec::new();
        };
        let Some(root) = state.parsed.as_ref() else {
            return Vec::new();
        };
        issues
            .iter()
            .map(|issue| {
                let (severity, title, _) = diagnostics::describe(&state, issue, chinese);
                let mut diagnostic = Diagnostic::new(
                    highlight(&doc.text, underline(root, issue)),
                    sdk_severity(severity),
                    title,
                );
                diagnostic.code = Some(issue.key().into());
                diagnostic.source = Some("Vue2".into());
                diagnostic
            })
            .collect()
    }
}

impl Providers for crate::Vetur {
    /// Template -> script navigation in `.vue` files (merged with the language
    /// server's results by the host).
    fn definition(&mut self, doc: &Document, at: Position) -> Vec<Location> {
        let project = active_project();
        if project.is_none() {
            return Vec::new();
        }
        let settings = crate::Settings::load();
        if settings.template_navigation {
            let template = crate::vue_nav::definition(&doc.path, &doc.text, at);
            if !template.is_empty() {
                return template;
            }
        }
        if !settings.import_navigation {
            return Vec::new();
        }
        // Extension-less imports (`import Form from './Form'` → `Form.vue`).
        let root = project.as_ref().and_then(|p| p.root().ok());
        crate::import_nav::definition(
            &doc.path,
            &doc.text,
            at,
            root.as_deref(),
            &|candidate: &str| {
                project
                    .as_ref()
                    .is_some_and(|p| p.exists(candidate).unwrap_or(false))
            },
        )
    }

    fn code_actions(&mut self, doc: &Document, selection: Range) -> Vec<CodeAction> {
        if let Some(issues) = analyze_ide(doc) {
            let chinese = host::locale().starts_with("zh");
            let end = text::position(&doc.text, doc.text.len());
            return issues
                .iter()
                .filter(|issue| {
                    highlight(&doc.text, underline_ide(&doc.text, issue))
                        .start
                        .line
                        == selection.start.line
                })
                .map(|issue| {
                    let patched = issue.fix(&doc.text);
                    CodeAction {
                        title: ide_fix_title(issue, chinese),
                        kind: Some("quickfix".into()),
                        preferred: true,
                        edits: vec![(
                            doc.path.clone(),
                            vec![TextEdit {
                                range: Range::new(Position::new(0, 0), end),
                                text: patched,
                            }],
                        )],
                        data: None,
                    }
                })
                .collect();
        }
        let Some((project, state, issues)) = analyze(doc) else {
            return Vec::new();
        };
        let Some(root) = state.parsed.as_ref() else {
            return Vec::new();
        };
        let settings = crate::Settings::load();
        let chinese = host::locale().starts_with("zh");
        let end = text::position(&doc.text, doc.text.len());
        issues
            .iter()
            .filter(|issue| issue.fixable())
            .filter(|issue| {
                highlight(&doc.text, underline(root, issue)).start.line == selection.start.line
            })
            .filter_map(|issue| {
                let patched =
                    config::fix_issue(&state, &project, &settings.config, issue.key()).ok()??;
                Some(CodeAction {
                    title: fix_title(issue, chinese),
                    kind: Some("quickfix".into()),
                    preferred: true,
                    edits: vec![(
                        doc.path.clone(),
                        vec![TextEdit {
                            range: Range::new(Position::new(0, 0), end),
                            text: patched,
                        }],
                    )],
                    data: None,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConfigSettings;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MemoryFiles(BTreeMap<String, String>);

    impl ProjectFiles for MemoryFiles {
        fn read(&self, rel: &str) -> Option<String> {
            self.0.get(rel).cloned()
        }
    }

    fn project() -> VueProject {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies":{"vue":"^2.7.16"}}"#.into(),
        );
        vue::detect(&files).unwrap()
    }

    fn state(text: &str) -> ConfigState {
        ConfigState::from_text("jsconfig.json", text)
    }

    #[test]
    fn recognizes_only_the_two_config_files() {
        assert!(is_config("/p/jsconfig.json"));
        assert!(is_config("C:\\p\\tsconfig.json"));
        assert!(!is_config("/p/package.json"));
        assert_eq!(config_name("/p/tsconfig.json"), "tsconfig.json");
        assert_eq!(config_name("/p/jsconfig.json"), "jsconfig.json");
    }

    #[test]
    fn underlines_the_offending_key() {
        let text = "{\n  \"compilerOptions\": {\n    \"allowJs\": true\n  }\n}";
        let parsed = state(text);
        let root = parsed.parsed.as_ref().unwrap();
        let issue = ConfigIssue::Option {
            key: "strictFunctionTypes",
            expected: "true".into(),
            actual: "missing".into(),
            detail: "",
            fixable: true,
        };
        // A missing key marks the `compilerOptions` line.
        assert_eq!(highlight(text, underline(root, &issue)).start.line, 1);

        let text = "{\n  \"compilerOptions\": {\n    \"strictFunctionTypes\": false\n  }\n}";
        let parsed = state(text);
        let root = parsed.parsed.as_ref().unwrap();
        let range = highlight(text, underline(root, &issue));
        assert_eq!(range.start.line, 2, "the key's own line");
        assert!(
            range.end.character > range.start.character,
            "a visible span"
        );
    }

    #[test]
    fn highlight_uses_the_key_span_when_present() {
        let text = "{\n  \"vueCompilerOptions\": {\"target\": 3}\n}";
        let parsed = state(text);
        let root = parsed.parsed.as_ref().unwrap();
        let issue = ConfigIssue::VueCompilerOptions {
            expected: serde_json::json!({"target": 2.7}),
            actual: "{\"target\":3}".into(),
            missing: false,
        };
        let range = highlight(text, underline(root, &issue));
        assert_eq!(range.start.line, 1);
        assert!(range.end.character > range.start.character);
    }

    #[test]
    fn a_quick_fix_changes_only_its_own_setting() {
        let text = "{\n  // Vue CLI\n  \"compilerOptions\": {\n    \"allowJs\": true\n  },\n  \"include\": [\"src/**/*\"]\n}";
        let parsed = state(text);
        let patched = config::fix_issue(
            &parsed,
            &project(),
            &ConfigSettings::default(),
            "strict-function-types",
        )
        .unwrap()
        .expect("the strict issue is fixable");
        assert!(patched.contains("// Vue CLI"));
        assert!(patched.contains("strictFunctionTypes"));
        assert!(
            !patched.contains("vueCompilerOptions"),
            "other findings stay untouched: {patched}"
        );
        // The other issue is still reported afterwards.
        let after = state(&patched);
        let keys: Vec<&str> = config::analyze(&after, &project(), &ConfigSettings::default())
            .iter()
            .map(|i| i.key())
            .collect();
        assert!(keys.contains(&"vue-compiler-options"));
    }

    #[test]
    fn an_unknown_key_offers_nothing() {
        let parsed = state(r#"{"compilerOptions": {}}"#);
        assert!(
            config::fix_issue(&parsed, &project(), &ConfigSettings::default(), "nope")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn extends_configs_are_not_fixable_in_the_editor() {
        let parsed = state(r#"{"extends": "./base.json"}"#);
        assert!(
            config::fix_issue(
                &parsed,
                &project(),
                &ConfigSettings::default(),
                "strict-function-types"
            )
            .is_err()
        );
    }

    fn host_with_vue_two() -> openidea_plugin::mock::MockHost {
        let host = openidea_plugin::mock::MockHost::install();
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file("vue.config.js", "module.exports = {};");
        host
    }

    fn document(text: &str) -> Document {
        Document {
            path: "/project/jsconfig.json".into(),
            language: "jsonc".into(),
            version: 1,
            text: text.into(),
        }
    }

    #[test]
    fn publishes_a_diagnostic_on_the_offending_line() {
        let _host = host_with_vue_two();
        let mut plugin = crate::Vetur::default();
        let found = plugin.diagnostics(&document(
            "{\n  \"compilerOptions\": {\n    \"allowJs\": true\n  }\n}",
        ));
        let strict = found
            .iter()
            .find(|d| d.code.as_deref() == Some("strict-function-types"))
            .expect("the missing strictFunctionTypes is reported");
        assert_eq!(strict.range.start.line, 1, "the compilerOptions line");
        assert_eq!(strict.severity, Severity::Error);
        assert_eq!(strict.source.as_deref(), Some("Vue2"));

        // A document that is not a config is ignored.
        let other = Document {
            path: "/project/src/main.js".into(),
            ..document("{}")
        };
        assert!(plugin.diagnostics(&other).is_empty());
    }

    #[test]
    fn a_healthy_config_publishes_nothing() {
        let _host = host_with_vue_two();
        let mut plugin = crate::Vetur::default();
        let found = plugin.diagnostics(&document(
            "{\n  \"compilerOptions\": {\n    \"strict\": true,\n    \"baseUrl\": \".\",\n    \"paths\": {\"@/*\": [\"src/*\"]}\n  },\n  \"include\": [\"src/**/*\"],\n  \"vueCompilerOptions\": {\"target\": 2.7}\n}",
        ));
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn offers_a_quick_fix_on_the_caret_line_only() {
        let _host = host_with_vue_two();
        let mut plugin = crate::Vetur::default();
        let doc = document(
            "{\n  \"compilerOptions\": {\n    \"allowJs\": true\n  },\n  \"include\": [\"src/**/*\"]\n}",
        );
        let on_options_line = Range::new(Position::new(1, 2), Position::new(1, 2));
        let actions = plugin.code_actions(&doc, on_options_line);
        let strict = actions
            .iter()
            .find(|a| a.title.contains("strictFunctionTypes"))
            .expect("the strict quick fix is offered");
        assert_eq!(strict.kind.as_deref(), Some("quickfix"));
        assert!(strict.preferred);
        let (path, edits) = &strict.edits[0];
        assert_eq!(path, "/project/jsconfig.json");
        assert!(edits[0].text.contains("strictFunctionTypes"));

        // The caret on the root line offers the other fix, not the strict one.
        let on_root_line = Range::new(Position::new(0, 0), Position::new(0, 0));
        let actions = plugin.code_actions(&doc, on_root_line);
        assert!(
            actions
                .iter()
                .any(|a| a.title.contains("vueCompilerOptions")),
            "{actions:?}"
        );
        assert!(
            !actions
                .iter()
                .any(|a| a.title.contains("strictFunctionTypes")),
            "the other line's fix is not offered: {actions:?}"
        );
    }

    #[test]
    fn reports_and_fixes_ide_settings_inline() {
        let _host = host_with_vue_two();
        let mut plugin = crate::Vetur::default();
        let doc = Document {
            path: "/project/.openidea/settings.toml".into(),
            language: "toml".into(),
            version: 1,
            text: "[toolDownloads]\nvueLanguageServerVersion = \"latest\"\n".into(),
        };
        assert!(is_ide_settings(&doc.path));
        let found = plugin.diagnostics(&doc);
        let version = found
            .iter()
            .find(|d| d.code.as_deref() == Some("settings-vue-version"))
            .expect("the Vue LS version is reported");
        assert_eq!(version.range.start.line, 1, "the offending value line");
        assert_eq!(version.severity, Severity::Error);

        let on_line = Range::new(Position::new(1, 30), Position::new(1, 30));
        let actions = plugin.code_actions(&doc, on_line);
        assert_eq!(actions.len(), 1, "{actions:?}");
        let patched = &actions[0].edits[0].1[0].text;
        assert!(patched.contains("vueLanguageServerVersion = \"3.0.11\""));
        assert!(!patched.contains("vueLanguageServerVersion = \"latest\""));
    }

    #[test]
    fn template_navigation_setting_gates_the_definition_provider() {
        let host = host_with_vue_two();
        let sfc = "<template><button @click=\"showPicture\">x</button></template>
<script>export default { methods: { showPicture() {} } };</script>";
        let doc = Document {
            path: "/project/src/App.vue".into(),
            language: "vue".into(),
            version: 1,
            text: sfc.into(),
        };
        let at = {
            let start = sfc.find("showPicture").unwrap() + 3;
            text::position(sfc, start)
        };
        let mut plugin = crate::Vetur::default();
        // Default: enabled.
        assert_eq!(plugin.definition(&doc, at).len(), 1);

        // Disabled by the setting.
        host.set_setting("templateNavigation", "false");
        assert!(plugin.definition(&doc, at).is_empty());
    }

    #[test]
    fn resolves_extensionless_import_through_the_provider() {
        let host = host_with_vue_two();
        host.set_project_root(Some("/project"));
        host.set_setting("importNavigation", "true");
        host.add_file("src/components/Form.vue", "<template><div/></template>");
        host.add_file("src/components/Form.js", "export default {}");
        host.add_file("src/components/Form.css", ".x {}");
        let sfc = "<template><div/></template>
<script>
import JNPFForm from './Form'
export default { components: { JNPFForm } }
</script>";
        let doc = Document {
            path: "/project/src/components/Home.vue".into(),
            language: "vue".into(),
            version: 1,
            text: sfc.into(),
        };
        let mut plugin = crate::Vetur::default();
        // On the specifier string: `.vue` wins over `Form.js` / `Form.css`.
        let at = text::position(sfc, sfc.find("./Form").unwrap() + 3);
        let hits = plugin.definition(&doc, at);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].path, "/project/src/components/Form.vue");

        // On the imported binding name.
        let at = text::position(sfc, sfc.find("JNPFForm").unwrap() + 2);
        let hits = plugin.definition(&doc, at);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].path, "/project/src/components/Form.vue");
    }

    #[test]
    fn resolves_extensionless_import_from_a_js_document() {
        let host = host_with_vue_two();
        host.set_project_root(Some("/project"));
        host.set_setting("importNavigation", "true");
        host.add_file("src/components/Form.vue", "<template><div/></template>");
        let js = "import Form from './components/Form'
export default Form
";
        let doc = Document {
            path: "/project/src/main.js".into(),
            language: "javascript".into(),
            version: 1,
            text: js.into(),
        };
        let mut plugin = crate::Vetur::default();
        let at = text::position(js, js.find("./components/Form").unwrap() + 3);
        let hits = plugin.definition(&doc, at);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].path, "/project/src/components/Form.vue");
    }

    #[test]
    fn import_navigation_is_off_by_default_and_independent_of_template_navigation() {
        let host = host_with_vue_two();
        host.set_project_root(Some("/project"));
        host.add_file("src/components/Form.vue", "<template><div/></template>");
        let sfc = "<template><div/></template>
<script>
import Form from './Form'
export default Form
</script>";
        let doc = Document {
            path: "/project/src/components/Home.vue".into(),
            language: "vue".into(),
            version: 1,
            text: sfc.into(),
        };
        let at = text::position(sfc, sfc.find("./Form").unwrap() + 3);
        let mut plugin = crate::Vetur::default();
        // Default: import navigation is off.
        assert!(plugin.definition(&doc, at).is_empty());

        // Enabling it works even with template navigation turned off.
        host.set_setting("templateNavigation", "false");
        host.set_setting("importNavigation", "true");
        let hits = plugin.definition(&doc, at);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].path, "/project/src/components/Form.vue");
    }

    #[test]
    fn no_editor_help_without_a_project() {
        let host = openidea_plugin::mock::MockHost::install();
        host.set_project_root(None);
        let mut plugin = crate::Vetur::default();
        let doc = document(r#"{"compilerOptions": {}}"#);
        assert!(plugin.diagnostics(&doc).is_empty());
        assert!(
            plugin
                .code_actions(&doc, Range::new(Position::new(0, 0), Position::new(0, 0)))
                .is_empty()
        );
    }

    #[test]
    fn stays_inert_outside_the_activation_markers() {
        let host = openidea_plugin::mock::MockHost::install();
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file("jsconfig.json", r#"{"compilerOptions": {}}"#);
        let mut plugin = crate::Vetur::default();
        assert!(
            plugin
                .diagnostics(&document(r#"{"compilerOptions": {}}"#))
                .is_empty()
        );

        let settings = Document {
            path: "/project/.openidea/settings.toml".into(),
            language: "toml".into(),
            version: 1,
            text: "[toolDownloads]\nvueLanguageServerVersion = \"latest\"\n".into(),
        };
        assert!(plugin.diagnostics(&settings).is_empty());

        let sfc = "<template><button @click=\"showPicture\">x</button></template>
<script>export default { methods: { showPicture() {} } };</script>";
        let vue_doc = Document {
            path: "/project/src/App.vue".into(),
            language: "vue".into(),
            version: 1,
            text: sfc.into(),
        };
        let at = text::position(sfc, sfc.find("showPicture").unwrap() + 3);
        assert!(plugin.definition(&vue_doc, at).is_empty());

        // Vite needs jsconfig.json as well; once it exists the providers work.
        host.add_file("vite.config.js", "export default {};");
        assert_eq!(plugin.definition(&vue_doc, at).len(), 1);
        assert!(
            plugin
                .diagnostics(&document(r#"{"compilerOptions": {}}"#))
                .iter()
                .any(|d| d.code.as_deref() == Some("strict-function-types"))
        );
    }
}
