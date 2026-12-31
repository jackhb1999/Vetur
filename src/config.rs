//! Diagnosis and repair of `jsconfig.json` / `tsconfig.json` for Vue 2 + vtsls.

use crate::jsonc::{self, Entry, Node};
use crate::vue::{ProjectFiles, VueProject, default_jsconfig};
use serde_json::{Value, json};

/// Settings that control which fixes are proposed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigSettings {
    pub strict_function_types: bool,
    pub manage_alias: bool,
    pub manage_vue_compiler_options: bool,
}

impl Default for ConfigSettings {
    fn default() -> Self {
        Self {
            strict_function_types: true,
            manage_alias: true,
            manage_vue_compiler_options: true,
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

    /// The unsaved text the editor is showing, for live diagnostics and quick fixes.
    pub fn from_text(name: &'static str, text: &str) -> Self {
        Self {
            name,
            text: text.to_owned(),
            exists: true,
            parsed: jsonc::parse_object(text).ok(),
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
    /// `vueCompilerOptions` is missing or does not match the project's Vue 2 version.
    VueCompilerOptions {
        /// The block this Vue version requires.
        expected: Value,
        actual: String,
        /// `true` when the block is absent; a wrong value is an error, a missing
        /// block only a warning.
        missing: bool,
    },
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
            Self::VueCompilerOptions { .. } => "vue-compiler-options",
        }
    }

    /// Whether `fix` can repair this issue.
    pub fn fixable(&self) -> bool {
        match self {
            Self::Option { fixable, .. } => *fixable,
            Self::Missing | Self::Alias | Self::VueCompilerOptions { .. } => true,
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

    // `@vue/language-tools` reads `vueCompilerOptions` from this same file and
    // otherwise assumes Vue 3, which breaks template types for a Vue 2 project.
    if settings.manage_vue_compiler_options && !vue_compiler_options_ok(state, project) {
        let member = state
            .parsed
            .as_ref()
            .and_then(|root| root.member("vueCompilerOptions"));
        issues.push(ConfigIssue::VueCompilerOptions {
            actual: member
                .map_or_else(|| "missing".to_owned(), |m| json_value_text(&m.value.value)),
            missing: member.is_none(),
            expected: project.vue_compiler_options(),
        });
    }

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
    let state = patchable(state)?;
    let patch = required_patch(&state, project, settings);
    apply_patch(&state, &patch)
}

/// Computes the patched text that resolves only the issue with this stable key,
/// so a quick fix changes one setting instead of every finding at once.
pub fn fix_issue(
    state: &ConfigState,
    project: &VueProject,
    settings: &ConfigSettings,
    key: &str,
) -> Result<Option<String>, String> {
    let wanted = entries_for_issue(key);
    if wanted.is_empty() {
        return Ok(None);
    }
    let state = patchable(state)?;
    let full = required_patch(&state, project, settings);
    let entries: Vec<Entry> = full
        .entries
        .into_iter()
        .filter(|entry| wanted.contains(&entry.key))
        .collect();
    let removals = if key == "vue-compiler-options" {
        full.removals
    } else {
        Vec::new()
    };
    if entries.is_empty() && removals.is_empty() {
        return Ok(None);
    }
    apply_patch(&state, &Patch { entries, removals }).map(Some)
}

/// The entries to write and the incompatible keys to delete.
#[derive(Default)]
struct Patch {
    entries: Vec<Entry>,
    /// `(section, keys)`: delete `keys` from `section`.
    removals: Vec<(&'static str, &'static [&'static str])>,
}

/// The entries that resolve the issue with this stable key.
fn entries_for_issue(key: &str) -> &'static [&'static str] {
    match key {
        "strict-function-types" => &["strictFunctionTypes"],
        "allow-js" => &["allowJs"],
        "module-resolution" => &["moduleResolution"],
        "experimental-decorators" => &["experimentalDecorators"],
        "path-alias" => &["baseUrl", "paths"],
        "include" => &["include"],
        "vue-compiler-options" => &["vueCompilerOptions"],
        _ => &[],
    }
}

/// The state to patch: an existing file as it is, a missing one as the Vue 2 template.
fn patchable(state: &ConfigState) -> Result<ConfigState, String> {
    // A project without a config starts from the Vue 2 template and then follows
    // the same patch path as an existing file.
    let state = if state.exists {
        state.clone()
    } else {
        let text = default_jsconfig();
        ConfigState {
            name: "jsconfig.json",
            parsed: jsonc::parse_object(&text).ok(),
            text,
            exists: true,
        }
    };
    if state.parsed.is_none() || state.extends().is_some() {
        return Err("cannot safely patch an unparsable or `extends` config".into());
    }
    Ok(state)
}

fn apply_patch(state: &ConfigState, patch: &Patch) -> Result<String, String> {
    let text = jsonc::patch_object(
        &state.text,
        Some("compilerOptions"),
        &compiler_entries(&patch.entries),
    )
    .and_then(|text| patch_root_entries(&text, &root_entries(&patch.entries)))?;
    let mut text = text;
    for (section, keys) in &patch.removals {
        text = jsonc::remove_members(&text, Some(section), keys)?;
    }
    Ok(text)
}

fn compiler_entries(entries: &[Entry]) -> Vec<Entry> {
    entries
        .iter()
        .filter(|e| !is_root_entry(e.key))
        .cloned()
        .collect()
}

fn root_entries(entries: &[Entry]) -> Vec<Entry> {
    entries
        .iter()
        .filter(|e| is_root_entry(e.key))
        .cloned()
        .collect()
}

/// Keys that live at the top level of the config instead of under `compilerOptions`.
fn is_root_entry(key: &str) -> bool {
    matches!(key, "include" | "vueCompilerOptions")
}

fn required_patch(state: &ConfigState, project: &VueProject, settings: &ConfigSettings) -> Patch {
    let mut patch = Patch::default();
    let options = state.options();
    if settings.manage_vue_compiler_options && !vue_compiler_options_ok(state, project) {
        patch.entries.push(Entry::merge(
            "vueCompilerOptions",
            project.vue_compiler_options(),
        ));
        let incompatible = incompatible_vue_compiler_options(project);
        if !incompatible.is_empty() {
            patch.removals.push(("vueCompilerOptions", incompatible));
        }
    }
    if settings.strict_function_types
        && !is_true(options, "strictFunctionTypes")
        && !is_true(options, "strict")
    {
        patch
            .entries
            .push(Entry::new("strictFunctionTypes", json!(true)));
    }
    if state.name == "tsconfig.json" && !is_true(options, "allowJs") {
        patch.entries.push(Entry::new("allowJs", json!(true)));
    }
    if let Some(value) = option_text(options, "moduleResolution")
        && ["\"bundler\"", "\"node16\"", "\"nodenext\""].contains(&value.as_str())
    {
        patch
            .entries
            .push(Entry::new("moduleResolution", json!("node")));
    }
    if project.uses_decorators && !is_true(options, "experimentalDecorators") {
        patch
            .entries
            .push(Entry::new("experimentalDecorators", json!(true)));
    }
    if settings.manage_alias && project.uses_alias && !has_at_alias(options) {
        if option_text(options, "baseUrl").is_none() {
            patch.entries.push(Entry::new("baseUrl", json!(".")));
        }
        patch
            .entries
            .push(Entry::merge("paths", json!({"@/*": ["src/*"]})));
    }
    if state
        .parsed
        .as_ref()
        .and_then(|r| r.member("include"))
        .is_none()
    {
        patch
            .entries
            .push(Entry::new("include", json!(["src/**/*"])));
    }
    patch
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

/// `vueCompilerOptions` keys that contradict the project's Vue 2 version.
///
/// `experimentalCompatMode` is the composition-API shim for Vue < 2.7; on 2.7
/// it changes how `@vue/language-tools` resolves types and must be removed.
fn incompatible_vue_compiler_options(project: &VueProject) -> &'static [&'static str] {
    if project.minor >= 7 {
        &["experimentalCompatMode"]
    } else {
        &[]
    }
}

/// Whether the config's `vueCompilerOptions` satisfies the project's Vue version.
fn vue_compiler_options_ok(state: &ConfigState, project: &VueProject) -> bool {
    let expected = project.vue_compiler_options();
    let forbidden = incompatible_vue_compiler_options(project);
    state.parsed.as_ref().is_some_and(|root| {
        root.member("vueCompilerOptions").is_some_and(|m| {
            matches_vue_compiler_options(&m.value.value, &expected)
                && !forbidden.iter().any(|key| m.value.value.get(key).is_some())
        })
    })
}

/// Whether `actual` carries every expected `vueCompilerOptions` key; extra keys
/// such as `plugins` or `extensions` are allowed.
fn matches_vue_compiler_options(actual: &Value, expected: &Value) -> bool {
    actual.as_object().is_some_and(|actual| {
        expected.as_object().is_some_and(|expected| {
            expected
                .iter()
                .all(|(key, value)| actual.get(key) == Some(value))
        })
    })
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
        files.0.insert("jsconfig.json".into(), r#"{"compilerOptions": {"strict": true, "allowJs": true, "baseUrl": ".", "paths": {"@/*": ["src/*"]}}, "include": ["src/**/*"], "vueCompilerOptions": {"target": 2.7}}"#.into());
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
    fn requires_vue_compiler_options_target_for_vue_2_7() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"strict": true, "allowJs": true, "baseUrl": ".", "paths": {"@/*": ["src/*"]}}, "include": ["src/**/*"]}"#.into(),
        );
        let state = ConfigState::load(&files);
        let issue = analyze(&state, &vue_project(), &ConfigSettings::default())
            .into_iter()
            .find(|i| i.key() == "vue-compiler-options")
            .expect("missing vueCompilerOptions should be reported");
        assert_eq!(
            issue,
            ConfigIssue::VueCompilerOptions {
                expected: json!({"target": 2.7}),
                actual: "missing".into(),
                missing: true,
            }
        );

        let patched = fix(&state, &vue_project(), &ConfigSettings::default()).unwrap();
        assert_eq!(
            jsonc::parse_object(&patched)
                .unwrap()
                .member("vueCompilerOptions")
                .unwrap()
                .value
                .value,
            json!({"target": 2.7})
        );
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
    fn older_vue_two_needs_target_two_and_keeps_other_keys() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies": {"vue": "2.6.14"}}"#.into(),
        );
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"strict": true}, "include": ["src/**/*"], "vueCompilerOptions": {"target": 3, "plugins": ["my-plugin"]}}"#.into(),
        );
        let project = crate::vue::detect(&files).unwrap();
        assert_eq!((project.major, project.minor), (2, 6));
        let state = ConfigState::load(&files);
        let issue = analyze(&state, &project, &ConfigSettings::default())
            .into_iter()
            .find(|i| i.key() == "vue-compiler-options")
            .expect("a wrong target should be reported");
        assert!(matches!(
            issue,
            ConfigIssue::VueCompilerOptions { missing: false, .. }
        ));

        let patched = fix(&state, &project, &ConfigSettings::default()).unwrap();
        assert_eq!(
            jsonc::parse_object(&patched)
                .unwrap()
                .member("vueCompilerOptions")
                .unwrap()
                .value
                .value,
            json!({"target": 2, "plugins": ["my-plugin"]}),
            "experimentalCompatMode is not added"
        );
    }

    #[test]
    fn experimental_compat_mode_is_optional_for_older_vue_two() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies": {"vue": "2.6.14"}}"#.into(),
        );
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"strict": true}, "include": ["src/**/*"], "vueCompilerOptions": {"target": 2}}"#.into(),
        );
        let project = crate::vue::detect(&files).unwrap();
        let state = ConfigState::load(&files);
        assert!(
            analyze(&state, &project, &ConfigSettings::default()).is_empty(),
            "target: 2 alone is enough on Vue 2.6"
        );

        // An existing experimentalCompatMode stays valid and is kept.
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"strict": true}, "include": ["src/**/*"], "vueCompilerOptions": {"target": 2, "experimentalCompatMode": 2}}"#.into(),
        );
        let state = ConfigState::load(&files);
        assert!(
            analyze(&state, &project, &ConfigSettings::default()).is_empty(),
            "an existing experimentalCompatMode stays valid"
        );
    }

    #[test]
    fn vue_two_seven_drops_stale_experimental_compat_mode() {
        let text = r#"{
  // Vue CLI
  "compilerOptions": {"strict": true},
  "include": ["src/**/*"],
  "vueCompilerOptions": {
    "target": 2.7,
    // only needed before 2.7
    "experimentalCompatMode": 2,
    "plugins": ["my-plugin"]
  }
}"#;
        let mut files = MemoryFiles::default();
        files.0.insert("jsconfig.json".into(), text.into());
        let state = ConfigState::load(&files);
        let settings = ConfigSettings::default();
        assert!(
            analyze(&state, &vue_project(), &settings)
                .iter()
                .any(|i| i.key() == "vue-compiler-options"),
            "stale experimentalCompatMode must be reported on Vue 2.7"
        );

        for patched in [
            fix(&state, &vue_project(), &settings).unwrap(),
            fix_issue(&state, &vue_project(), &settings, "vue-compiler-options")
                .unwrap()
                .unwrap(),
        ] {
            assert!(patched.contains("// Vue CLI"));
            assert!(patched.contains("// only needed before 2.7"));
            assert_eq!(
                jsonc::parse_object(&patched)
                    .unwrap()
                    .member("vueCompilerOptions")
                    .unwrap()
                    .value
                    .value,
                json!({"target": 2.7, "plugins": ["my-plugin"]})
            );
            let fixed = ConfigState {
                text: patched.clone(),
                exists: true,
                parsed: jsonc::parse_object(&patched).ok(),
                ..state.clone()
            };
            assert!(
                analyze(&fixed, &vue_project(), &settings)
                    .iter()
                    .all(|i| i.key() != "vue-compiler-options"),
                "{patched}"
            );
        }
    }

    #[test]
    fn can_leave_vue_compiler_options_alone() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"strict": true}, "include": ["src/**/*"]}"#.into(),
        );
        let state = ConfigState::load(&files);
        let settings = ConfigSettings {
            manage_vue_compiler_options: false,
            ..ConfigSettings::default()
        };
        assert!(
            !analyze(&state, &vue_project(), &settings)
                .iter()
                .any(|i| i.key() == "vue-compiler-options")
        );
        assert!(
            !fix(&state, &vue_project(), &settings)
                .unwrap()
                .contains("vueCompilerOptions")
        );
    }

    #[test]
    fn creates_jsconfig_when_missing() {
        let files = MemoryFiles::default();
        let state = ConfigState::load(&files);
        assert_eq!(state.name, "jsconfig.json");
        let patched = fix(&state, &vue_project(), &ConfigSettings::default()).unwrap();
        assert_eq!(
            jsonc::parse_object(&patched)
                .unwrap()
                .member("vueCompilerOptions")
                .unwrap()
                .value
                .value,
            json!({"target": 2.7})
        );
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
