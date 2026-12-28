//! Diagnosis and repair of `jsconfig.json` / `tsconfig.json` for Vue 2 + vtsls.

use crate::jsonc::{self, Entry, Node};
use crate::vue::{ProjectFiles, VueProject, default_jsconfig};
use serde_json::{Value, json};

/// Settings that control which fixes are proposed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigSettings {
    pub strict_function_types: bool,
    pub manage_alias: bool,
}

impl Default for ConfigSettings {
    fn default() -> Self {
        Self {
            strict_function_types: true,
            manage_alias: true,
        }
    }
}

/// The configuration file chosen for the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigState {
    pub name: &'static str,
    pub text: String,
    pub exists: bool,
    pub parsed: Option<Node>,
}

impl ConfigState {
    /// Loads `jsconfig.json` if present, else `tsconfig.json`, else an absent `jsconfig.json`.
    pub fn load(files: &dyn ProjectFiles) -> Self {
        for name in ["jsconfig.json", "tsconfig.json"] {
            if let Some(text) = files.read(name) {
                let parsed = jsonc::parse_object(&text).ok();
                return Self {
                    name,
                    text,
                    exists: true,
                    parsed,
                };
            }
        }
        Self {
            name: "jsconfig.json",
            text: String::new(),
            exists: false,
            parsed: None,
        }
    }

    fn options(&self) -> Option<&Node> {
        self.parsed
            .as_ref()?
            .member("compilerOptions")
            .map(|m| &m.value)
    }

    fn extends(&self) -> Option<&str> {
        self.parsed
            .as_ref()?
            .string_member("extends")
            .filter(|s| !s.trim().is_empty())
    }
}

/// A single configuration problem found in the project's config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigIssue {
    /// No `jsconfig.json` / `tsconfig.json` exists.
    Missing,
    /// The config could not be parsed as JSONC.
    InvalidJson,
    /// The config inherits from another file, so effective options are unknown.
    Extends(String),
    /// An option vtsls / Vue 2 needs is missing or wrong.
    Option {
        key: &'static str,
        expected: String,
        actual: String,
        detail: &'static str,
        fixable: bool,
    },
    /// The `@/*` webpack alias has no matching `paths` entry.
    Alias,
}

impl ConfigIssue {
    /// Stable key used by view actions.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Missing => "jsconfig-missing",
            Self::InvalidJson => "jsconfig-invalid",
            Self::Extends(_) => "jsconfig-extends",
            Self::Option { key, .. } => match *key {
                "strictFunctionTypes" => "strict-function-types",
                "allowJs" => "allow-js",
                "moduleResolution" => "module-resolution",
                "experimentalDecorators" => "experimental-decorators",
                other => other,
            },
            Self::Alias => "path-alias",
        }
    }

    /// Whether `fix` can repair this issue.
    pub fn fixable(&self) -> bool {
        match self {
            Self::Option { fixable, .. } => *fixable,
            Self::Missing | Self::Alias => true,
            Self::InvalidJson | Self::Extends(_) => false,
        }
    }
}

/// Analyzes the config for options that affect Vue 2 template navigation and vtsls resolution.
pub fn analyze(
    state: &ConfigState,
    project: &VueProject,
    settings: &ConfigSettings,
) -> Vec<ConfigIssue> {
    if !state.exists {
        return vec![ConfigIssue::Missing];
    }
    let Some(root) = &state.parsed else {
        return vec![ConfigIssue::InvalidJson];
    };
    if let Some(base) = state.extends() {
        return vec![ConfigIssue::Extends(base.to_owned())];
    }

    let mut issues = Vec::new();
    let options = state.options();

    // Vue 2.7's `this` inference for Options API needs strictFunctionTypes or strict.
    // Without it, jump-to-definition and hover inside templates resolve to nothing.
    if settings.strict_function_types
        && !is_true(options, "strictFunctionTypes")
        && !is_true(options, "strict")
    {
        issues.push(ConfigIssue::Option {
            key: "strictFunctionTypes",
            expected: "true".into(),
            actual: option_text(options, "strictFunctionTypes").unwrap_or_else(|| "missing".into()),
            detail: "Vue 2.7 types infer methods/computed on `this` as any without strictFunctionTypes (or strict), breaking template go-to-definition and hover. Set compilerOptions.strictFunctionTypes = true.",
            fixable: true,
        });
    }

    // A tsconfig in a JS Vue 2 project must explicitly allow .js files.
    if state.name == "tsconfig.json" && !is_true(options, "allowJs") {
        issues.push(ConfigIssue::Option {
            key: "allowJs",
            expected: "true".into(),
            actual: option_text(options, "allowJs").unwrap_or_else(|| "missing".into()),
            detail: "vtsls needs compilerOptions.allowJs = true to resolve .js files in a Vue 2 project.",
            fixable: true,
        });
    }

    if let Some(value) = option_text(options, "moduleResolution")
        && ["\"bundler\"", "\"node16\"", "\"nodenext\""].contains(&value.as_str())
    {
        issues.push(ConfigIssue::Option {
            key: "moduleResolution",
            expected: "\"node\"".into(),
            actual: value,
            detail: "Vue 2.7 and its TypeScript plugin expect node (node10) module resolution; bundler / node16 / nodenext break module and @/ alias resolution.",
            fixable: true,
        });
    }

    if project.uses_decorators && !is_true(options, "experimentalDecorators") {
        issues.push(ConfigIssue::Option {
            key: "experimentalDecorators",
            expected: "true".into(),
            actual: option_text(options, "experimentalDecorators").unwrap_or_else(|| "missing".into()),
            detail: "vue-class-component / vue-property-decorator need compilerOptions.experimentalDecorators = true.",
            fixable: true,
        });
    }

    if settings.manage_alias && project.uses_alias && !has_at_alias(options) {
        issues.push(ConfigIssue::Alias);
    }

    if let Some(include) = root.member("include") {
        if !covers_src(&include.value.value) {
            issues.push(ConfigIssue::Option {
                key: "include",
                expected: "\"src/**/*\"".into(),
                actual: json_value_text(&include.value.value),
                detail: "The project's `include` does not cover src/**/*, so vtsls may not load Vue components for navigation.",
                fixable: false,
            });
        }
    } else {
        issues.push(ConfigIssue::Option {
            key: "include",
            expected: "\"src/**/*\"".into(),
            actual: "missing".into(),
            detail: "Add an `include` covering src/**/* so vtsls loads Vue components in the project.",
            fixable: true,
        });
    }

    issues
}

/// Computes the patched config text that resolves every fixable issue.
pub fn fix(
    state: &ConfigState,
    project: &VueProject,
    settings: &ConfigSettings,
) -> Result<String, String> {
    if !state.exists {
        return Ok(default_jsconfig());
    }
    if state.parsed.is_none() || state.extends().is_some() {
        return Err("cannot safely patch an unparsable or `extends` config".into());
    }

    let entries = required_entries(state, project, settings);
    jsonc::patch_object(
        &state.text,
        Some("compilerOptions"),
        &compiler_entries(&entries),
    )
    .and_then(|text| patch_root_entries(&text, &root_entries(&entries)))
}

fn compiler_entries(entries: &[Entry]) -> Vec<Entry> {
    entries
        .iter()
        .filter(|e| e.key != "include")
        .cloned()
        .collect()
}

fn root_entries(entries: &[Entry]) -> Vec<Entry> {
    entries
        .iter()
        .filter(|e| e.key == "include")
        .cloned()
        .collect()
}

fn required_entries(
    state: &ConfigState,
    project: &VueProject,
    settings: &ConfigSettings,
) -> Vec<Entry> {
    let mut entries = Vec::new();
    let options = state.options();
    if settings.strict_function_types
        && !is_true(options, "strictFunctionTypes")
        && !is_true(options, "strict")
    {
        entries.push(Entry::new("strictFunctionTypes", json!(true)));
    }
    if state.name == "tsconfig.json" && !is_true(options, "allowJs") {
        entries.push(Entry::new("allowJs", json!(true)));
    }
    if let Some(value) = option_text(options, "moduleResolution")
        && ["\"bundler\"", "\"node16\"", "\"nodenext\""].contains(&value.as_str())
    {
        entries.push(Entry::new("moduleResolution", json!("node")));
    }
    if project.uses_decorators && !is_true(options, "experimentalDecorators") {
        entries.push(Entry::new("experimentalDecorators", json!(true)));
    }
    if settings.manage_alias && project.uses_alias && !has_at_alias(options) {
        if option_text(options, "baseUrl").is_none() {
            entries.push(Entry::new("baseUrl", json!(".")));
        }
        entries.push(Entry::merge("paths", json!({"@/*": ["src/*"]})));
    }
    if state
        .parsed
        .as_ref()
        .and_then(|r| r.member("include"))
        .is_none()
    {
        entries.push(Entry::new("include", json!(["src/**/*"])));
    }
    entries
}

fn patch_root_entries(text: &str, entries: &[Entry]) -> Result<String, String> {
    if entries.is_empty() {
        return Ok(text.to_owned());
    }
    jsonc::patch_object(text, None, entries)
}

fn is_true(options: Option<&Node>, key: &str) -> bool {
    options
        .and_then(|o| o.member(key))
        .is_some_and(|m| m.value.value == json!(true))
}

fn option_text(options: Option<&Node>, key: &str) -> Option<String> {
    options?
        .member(key)
        .map(|m| json_value_text(&m.value.value))
}

fn json_value_text(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "unknown".into())
}

fn has_at_alias(options: Option<&Node>) -> bool {
    options
        .and_then(|o| o.member("paths"))
        .and_then(|m| m.value.value.get("@/*"))
        .and_then(Value::as_array)
        .is_some_and(|targets| {
            targets
                .iter()
                .any(|t| t.as_str().is_some_and(|s| s.contains("src")))
        })
}

fn covers_src(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        items.iter().filter_map(Value::as_str).any(|glob| {
            matches!(
                glob,
                "**/*" | "src" | "src/" | "src/*" | "src/**" | "src/**/*" | "src/**/*.vue"
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vue::ProjectFiles;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MemoryFiles(BTreeMap<String, String>);

    impl ProjectFiles for MemoryFiles {
        fn read(&self, rel: &str) -> Option<String> {
            self.0.get(rel).cloned()
        }
    }

    fn vue_project() -> VueProject {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies": {"vue": "^2.7.16", "@vue/cli-service": "^5.0.0"}}"#.into(),
        );
        crate::vue::detect(&files).unwrap()
    }

    #[test]
    fn detects_missing_strict_function_types_and_fixes_it() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "jsconfig.json".into(),
            "{\n  // Vue CLI\n  \"compilerOptions\": {\n    \"allowJs\": true,\n  },\n  \"include\": [\"src/**/*\"],\n}".into(),
        );
        let state = ConfigState::load(&files);
        let issues = analyze(&state, &vue_project(), &ConfigSettings::default());
        assert!(issues.iter().any(|i| i.key() == "strict-function-types"));
        assert!(issues.iter().any(|i| i.key() == "path-alias"));
        let patched = fix(&state, &vue_project(), &ConfigSettings::default()).unwrap();
        assert!(patched.contains("// Vue CLI"));
        assert_eq!(
            jsonc::parse_object(&patched)
                .unwrap()
                .member("compilerOptions")
                .unwrap()
                .value
                .member("strictFunctionTypes")
                .unwrap()
                .value
                .value,
            json!(true)
        );
        let root = jsonc::parse_object(&patched).unwrap();
        let paths = &root
            .member("compilerOptions")
            .unwrap()
            .value
            .member("paths")
            .unwrap()
            .value
            .value;
        assert_eq!(paths["@/*"], json!(["src/*"]));
        assert!(
            analyze(
                &ConfigState {
                    text: patched.clone(),
                    exists: true,
                    parsed: jsonc::parse_object(&patched).ok(),
                    ..state
                },
                &vue_project(),
                &ConfigSettings::default()
            )
            .is_empty()
        );
    }

    #[test]
    fn strict_true_is_enough_for_template_navigation() {
        let mut files = MemoryFiles::default();
        files.0.insert("jsconfig.json".into(), r#"{"compilerOptions": {"strict": true, "allowJs": true, "baseUrl": ".", "paths": {"@/*": ["src/*"]}}, "include": ["src/**/*"]}"#.into());
        let state = ConfigState::load(&files);
        assert!(analyze(&state, &vue_project(), &ConfigSettings::default()).is_empty());
    }

    #[test]
    fn never_patches_an_extends_config() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"extends": "@vue/tsconfig/tsconfig.json", "include": ["src/**/*"]}"#.into(),
        );
        let state = ConfigState::load(&files);
        let issues = analyze(&state, &vue_project(), &ConfigSettings::default());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].key(), "jsconfig-extends");
        assert!(fix(&state, &vue_project(), &ConfigSettings::default()).is_err());
    }

    #[test]
    fn fixes_bundler_module_resolution_and_decorators() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies": {"vue": "^2.7.16", "vue-property-decorator": "^9.1.2"}}"#.into(),
        );
        let project = crate::vue::detect(&files).unwrap();
        files.0.insert(
            "tsconfig.json".into(),
            r#"{"compilerOptions": {"strict": true, "moduleResolution": "bundler"}, "include": ["src/**/*"]}"#.into(),
        );
        let state = ConfigState::load(&files);
        let keys: Vec<&str> = analyze(&state, &project, &ConfigSettings::default())
            .iter()
            .map(|i| i.key())
            .collect();
        assert!(keys.contains(&"module-resolution"));
        assert!(keys.contains(&"experimental-decorators"));
        assert!(keys.contains(&"allow-js"));
        let patched = fix(&state, &project, &ConfigSettings::default()).unwrap();
        let root = jsonc::parse_object(&patched).unwrap();
        let options = &root.member("compilerOptions").unwrap().value;
        assert_eq!(options.string_member("moduleResolution"), Some("node"));
        assert_eq!(
            options
                .member("experimentalDecorators")
                .unwrap()
                .value
                .value,
            json!(true)
        );
        assert_eq!(options.member("allowJs").unwrap().value.value, json!(true));
    }

    #[test]
    fn creates_jsconfig_when_missing() {
        let files = MemoryFiles::default();
        let state = ConfigState::load(&files);
        assert_eq!(state.name, "jsconfig.json");
        let patched = fix(&state, &vue_project(), &ConfigSettings::default()).unwrap();
        assert!(
            analyze(
                &ConfigState {
                    text: patched.clone(),
                    exists: true,
                    parsed: jsonc::parse_object(&patched).ok(),
                    ..state
                },
                &vue_project(),
                &ConfigSettings::default()
            )
            .is_empty()
        );
    }
}
