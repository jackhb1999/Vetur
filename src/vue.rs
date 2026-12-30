//! Vue 2 project detection and manifest inspection.

use crate::jsonc;
use crate::server::ServerPackage;
use serde_json::{Value, json};

/// Reads root-relative files from the open project (implemented with the host API).
pub trait ProjectFiles {
    fn read(&self, rel: &str) -> Option<String>;
}

/// Facts gathered from a Vue 2 project's `package.json` and `node_modules`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VueProject {
    pub vue_spec: String,
    pub vue_version: Option<String>,
    pub major: u32,
    pub minor: u32,
    pub uses_decorators: bool,
    pub uses_alias: bool,
    pub server_spec: Option<String>,
    pub local_server: Option<ServerPackage>,
    pub local_ts_plugin: Option<String>,
}

impl VueProject {
    /// The `vueCompilerOptions` block `@vue/language-tools` needs for this Vue 2 version.
    ///
    /// Vue 2.7 ships its own type definitions and only needs `target: 2.7`; older
    /// Vue 2 releases need `target: 2` plus `experimentalCompatMode: 2` for the
    /// composition API shim.
    pub fn vue_compiler_options(&self) -> Value {
        if self.minor >= 7 {
            json!({"target": 2.7})
        } else {
            json!({"target": 2, "experimentalCompatMode": 2})
        }
    }
}

/// Detects whether `files` describes a Vue 2 project; returns `None` otherwise.
pub fn detect(files: &dyn ProjectFiles) -> Option<VueProject> {
    let manifest = parse_json(files.read("package.json")?)?;
    let spec = dependency(&manifest, "vue")?;
    let installed = installed_version(files, "vue");
    let effective = installed.or_else(|| inferred_version(&spec));
    let (major, minor) = match effective.as_deref().and_then(parse_major_minor) {
        Some(pair) => pair,
        None if is_vue_two_range(&spec) => (2, 7),
        None => return None,
    };
    if major != 2 {
        return None;
    }

    let server_spec = dependency(&manifest, "@vue/language-server")
        .or_else(|| dependency(&manifest, "@volar/vue-language-server"));
    let local_server = installed_version(files, "@vue/language-server")
        .map(ServerPackage::vue_language_server)
        .or_else(|| {
            installed_version(files, "@volar/vue-language-server")
                .map(ServerPackage::volar_vue_language_server)
        });

    Some(VueProject {
        vue_spec: spec,
        vue_version: effective,
        major,
        minor,
        uses_decorators: [
            "vue-class-component",
            "vue-property-decorator",
            "vue-class-decorator",
        ]
        .iter()
        .any(|name| dependency(&manifest, name).is_some()),
        uses_alias: ["@vue/cli-service", "vue-router", "webpack"]
            .iter()
            .any(|name| dependency(&manifest, name).is_some())
            || files.read("vue.config.js").is_some()
            || files.read("webpack.config.js").is_some()
            || files.read("build/webpack.base.conf.js").is_some(),
        server_spec,
        local_server,
        local_ts_plugin: installed_version(files, "@vue/typescript-plugin"),
    })
}

/// Returns a value from any dependency section of `package.json`.
fn dependency(manifest: &Value, name: &str) -> Option<String> {
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        if let Some(value) = manifest
            .get(section)
            .and_then(|s| s.get(name))
            .and_then(Value::as_str)
        {
            return Some(value.to_owned());
        }
    }
    None
}

/// Reads the `version` field of an installed package under `node_modules`.
fn installed_version(files: &dyn ProjectFiles, name: &str) -> Option<String> {
    let text = files.read(&format!("node_modules/{name}/package.json"))?;
    let manifest = parse_json(text)?;
    manifest.get("version")?.as_str().map(str::to_owned)
}

fn parse_json(text: String) -> Option<Value> {
    jsonc::parse(&text).ok().map(|node| node.value)
}

/// Extracts a concrete `major.minor` from an exact version or npm range.
pub fn parse_major_minor(version: &str) -> Option<(u32, u32)> {
    let trimmed = version.trim().trim_start_matches(['=', '^', '~', 'v']);
    let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts
        .next()
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(0);
    Some((major, minor))
}

/// Infers a Vue version from an npm range in `package.json` when `node_modules`
/// is not installed: `^2.6.14` / `~2.6.0` / `>=2.6.0 <3` / `2.6.x` → `2.6`,
/// which decides whether `vueCompilerOptions` needs `experimentalCompatMode`.
/// Ranges without a minor (`2`, `2.x`, `2 || 3`) return `None` so detection can
/// fall back to the 2.7 default (the line Volar 3.0.x serves).
fn inferred_version(spec: &str) -> Option<String> {
    let spec = spec.trim();
    let spec = spec.strip_prefix("npm:vue@").unwrap_or(spec);
    let spec = spec.strip_prefix("workspace:").unwrap_or(spec);
    let first = spec.split("||").next()?.trim();
    let first = first
        .trim_start_matches(['>', '<', '=', '^', '~', 'v', ' '])
        .split([' ', '<', '>', '|', '-', '+'])
        .next()?;
    let mut parts = first.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?;
    if major != 2 {
        return None;
    }
    let minor_digits = minor
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>();
    (!minor_digits.is_empty()).then(|| format!("2.{minor_digits}"))
}

/// Whether an npm version range only resolves to Vue 2 (2.7 is what Volar serves).
pub fn is_vue_two_range(value: &str) -> bool {
    let value = value.trim();
    let value = value.strip_prefix("npm:vue@").unwrap_or(value);
    let value = value.strip_prefix("workspace:").unwrap_or(value);
    let major_two = |version: &str| {
        let version = version
            .trim()
            .trim_start_matches(['=', '^', '~', 'v'])
            .trim();
        version == "2" || version.starts_with("2.")
    };
    if let Some((_, limit)) = value.split_once('<') {
        let limit = limit.trim();
        if let Some(inclusive) = limit.strip_prefix('=') {
            if inclusive.split_whitespace().next().is_some_and(major_two) {
                return true;
            }
        } else if matches!(
            limit.split_whitespace().next(),
            Some("3" | "3.0" | "3.0.0" | "3.0.0-0")
        ) {
            return true;
        }
    }
    if let Some((minimum, maximum)) = value.split_once(" - ") {
        return major_two(minimum) && major_two(maximum);
    }
    let parts: Vec<&str> = value.split("||").collect();
    !parts.is_empty() && parts.iter().all(|part| major_two(part))
}

/// A Vue 2 oriented `jsconfig.json` created when the project has no config.
pub fn default_jsconfig() -> String {
    concat!(
        "{\n",
        "  \"compilerOptions\": {\n",
        "    \"target\": \"esnext\",\n",
        "    \"module\": \"esnext\",\n",
        "    \"moduleResolution\": \"node\",\n",
        "    \"allowJs\": true,\n",
        "    \"strictFunctionTypes\": true,\n",
        "    \"baseUrl\": \".\",\n",
        "    \"paths\": {\n",
        "      \"@/*\": [\"src/*\"]\n",
        "    }\n",
        "  },\n",
        "  \"include\": [\"src/**/*\"],\n",
        "  \"exclude\": [\"node_modules\", \"dist\"]\n",
        "}\n",
    )
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MemoryFiles(BTreeMap<String, String>);

    impl MemoryFiles {
        fn insert(&mut self, path: &str, text: &str) {
            self.0.insert(path.to_owned(), text.to_owned());
        }
    }

    impl ProjectFiles for MemoryFiles {
        fn read(&self, rel: &str) -> Option<String> {
            self.0.get(rel).cloned()
        }
    }

    #[test]
    fn recognizes_vue_two_ranges() {
        for spec in [
            "^2.7.16",
            "~2.7.0",
            "2.7",
            "2.x",
            "2.*",
            "2",
            "v2.7.16",
            ">=2.6.0 <3",
            "<=2.7.x",
        ] {
            assert!(is_vue_two_range(spec), "{spec}");
        }
        for spec in [
            "^3.5.13",
            "3",
            "~3.0.0",
            "latest",
            "workspace:*",
            "*",
            "^2.7.16 || ^3.4.0",
        ] {
            assert!(!is_vue_two_range(spec), "{spec}");
        }
    }

    #[test]
    fn detects_vue_two_project_from_package_json() {
        let mut files = MemoryFiles::default();
        files.insert(
            "package.json",
            r#"{"dependencies": {"vue": "^2.7.16", "vue-property-decorator": "^9.1.2"}}"#,
        );
        files.insert("vue.config.js", "module.exports = {};");
        let project = detect(&files).unwrap();
        assert_eq!((project.major, project.minor), (2, 7));
        assert!(project.uses_decorators);
        assert!(project.uses_alias);
    }

    #[test]
    fn uses_installed_version_for_ambiguous_spec() {
        let mut files = MemoryFiles::default();
        files.insert(
            "package.json",
            r#"{"dependencies": {"vue": "workspace:*"}}"#,
        );
        files.insert("node_modules/vue/package.json", r#"{"version": "2.7.16"}"#);
        let project = detect(&files).unwrap();
        assert_eq!(project.vue_version.as_deref(), Some("2.7.16"));
    }

    #[test]
    fn ignores_vue_three_projects() {
        let mut files = MemoryFiles::default();
        files.insert("package.json", r#"{"dependencies": {"vue": "^3.5.13"}}"#);
        assert!(detect(&files).is_none());
    }

    #[test]
    fn reads_installed_language_server_version() {
        let mut files = MemoryFiles::default();
        files.insert(
            "package.json",
            r#"{"devDependencies": {"vue": "^2.7.16", "@vue/language-server": "3.2.0"}}"#,
        );
        files.insert(
            "node_modules/@vue/language-server/package.json",
            r#"{"version": "3.2.0"}"#,
        );
        let project = detect(&files).unwrap();
        assert_eq!(project.server_spec.as_deref(), Some("3.2.0"));
        assert_eq!(project.local_server.as_ref().unwrap().version, "3.2.0");
        assert_eq!(
            project.local_server.as_ref().unwrap().name,
            "@vue/language-server"
        );
    }

    #[test]
    fn chooses_vue_compiler_options_by_vue_version() {
        let seven = {
            let mut files = MemoryFiles::default();
            files.insert("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
            detect(&files).unwrap()
        };
        assert_eq!(
            seven.vue_compiler_options(),
            json!({"target": 2.7}),
            "Vue 2.7 only needs target: 2.7"
        );

        let six = {
            let mut files = MemoryFiles::default();
            files.insert("package.json", r#"{"dependencies": {"vue": "2.6.14"}}"#);
            detect(&files).unwrap()
        };
        assert_eq!(six.minor, 6, "expected a Vue 2.6 project");
        assert_eq!(
            six.vue_compiler_options(),
            json!({"target": 2, "experimentalCompatMode": 2}),
            "older Vue 2 needs target: 2 and experimentalCompatMode: 2"
        );

        // Real projects normally use ranges, not pinned versions.
        for spec in [
            "^2.6.14",
            "~2.6.0",
            ">=2.6.0 <3",
            "2.6.x",
            "2.6 - 2.7",
            "npm:vue@^2.6.14",
        ] {
            let mut files = MemoryFiles::default();
            files.insert(
                "package.json",
                &format!(r#"{{"dependencies": {{"vue": "{spec}"}}}}"#),
            );
            let project = detect(&files).unwrap_or_else(|| panic!("{spec}"));
            assert_eq!(project.minor, 6, "{spec}");
            assert_eq!(
                project.vue_compiler_options(),
                json!({"target": 2, "experimentalCompatMode": 2}),
                "{spec}"
            );
        }
        for spec in ["^2.7.16", "~2.7.0", ">=2.7.0 <3", "2.7.x"] {
            let mut files = MemoryFiles::default();
            files.insert(
                "package.json",
                &format!(r#"{{"dependencies": {{"vue": "{spec}"}}}}"#),
            );
            assert_eq!(
                detect(&files).unwrap().vue_compiler_options(),
                json!({"target": 2.7}),
                "{spec}"
            );
        }
    }

    #[test]
    fn default_jsconfig_is_valid_jsonc() {
        assert!(jsonc::parse_object(&default_jsconfig()).is_ok());
    }
}
