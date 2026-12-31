//! Vue Language Server version checks for Vue 2 projects.

use crate::vue::{VueProject, parse_major_minor};

/// An installed Vue language server package and its version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerPackage {
    pub name: &'static str,
    pub version: String,
}

impl ServerPackage {
    pub fn vue_language_server(version: String) -> Self {
        Self {
            name: "@vue/language-server",
            version,
        }
    }

    pub fn volar_vue_language_server(version: String) -> Self {
        Self {
            name: "@volar/vue-language-server",
            version,
        }
    }
}

/// Compatibility of the resolved language server with a Vue 2 project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VersionStatus {
    /// A version known to support Vue 2 (`@vue/language-server` 3.0.x or Volar 1.x).
    Compatible(String),
    /// `@vue/language-server` 3.1+ dropped Vue 2 support.
    Unsupported(String),
    /// Older than the Volar 3 line; Vue 2.7 needs 3.0.x.
    TooOld(String),
    /// No project-local server package; the IDE manages its own copy.
    Unknown,
}

/// The default version line that supports Vue 2 in OpenIDEA (tests).
#[cfg(test)]
pub const DEFAULT_VUE2_VERSION: &str = crate::ide_settings::DEFAULT_VUE_LS_VERSION;

/// Evaluates the project-local language server (or its declared dependency spec).
pub fn evaluate(project: &VueProject, expected: &str) -> VersionStatus {
    if let Some(package) = &project.local_server {
        return classify(package.name, &package.version);
    }
    if let Some(spec) = &project.server_spec {
        return classify_expected_package(project, spec);
    }
    let _ = expected;
    VersionStatus::Unknown
}

/// Evaluates the companion `@vue/typescript-plugin` version, when installed locally.
pub fn ts_plugin_status(project: &VueProject) -> Option<VersionStatus> {
    project
        .local_ts_plugin
        .as_deref()
        .map(|version| classify("@vue/typescript-plugin", version))
}

fn classify_expected_package(project: &VueProject, spec: &str) -> VersionStatus {
    let name = if project
        .server_spec
        .as_deref()
        .is_some_and(|s| s.contains("volar"))
    {
        "@volar/vue-language-server"
    } else {
        "@vue/language-server"
    };
    let first = spec.split([' ', '|']).next().unwrap_or(spec);
    classify(name, first)
}

fn classify(name: &str, version: &str) -> VersionStatus {
    let Some((major, minor)) = parse_major_minor(version) else {
        return VersionStatus::Unknown;
    };
    match name {
        "@volar/vue-language-server" => {
            if major == 1 {
                VersionStatus::Compatible(version.to_owned())
            } else {
                VersionStatus::Unsupported(version.to_owned())
            }
        }
        "@vue/typescript-plugin" => {
            if major == 3 && minor == 0 {
                VersionStatus::Compatible(version.to_owned())
            } else if major > 3 || (major == 3 && minor >= 1) {
                VersionStatus::Unsupported(version.to_owned())
            } else {
                VersionStatus::TooOld(version.to_owned())
            }
        }
        _ => {
            if major > 3 || (major == 3 && minor >= 1) {
                VersionStatus::Unsupported(version.to_owned())
            } else if major == 3 && minor == 0 {
                VersionStatus::Compatible(version.to_owned())
            } else {
                VersionStatus::TooOld(version.to_owned())
            }
        }
    }
}

/// Human-readable guidance for the managed Vue Language Server version.
///
/// The IDE installs `@vue/language-server` itself; `toolDownloads.vueLanguageServerVersion`
/// accepts `latest`, `3.0.x` or an exact version (`3.0.8`), and an empty value auto-detects
/// from the project (`3.0.x` for Vue 2, `latest` otherwise). Any other value is rejected by
/// the settings field. Each release gets its own directory under
/// `tools/vue-language-server-versions/<release>` with its paired TypeScript, so switching
/// never touches a global npm install.
pub fn pin_guide(expected: &str, chinese: bool) -> String {
    if chinese {
        format!(
            "Vue 2 需要 @vue/language-server {expected}（3.1+ 已移除 Vue 2 支持）。\
             在 OpenIDEA 打开 Settings › Languages & Frameworks › Language Servers，\
             在 Vue Language Server 的 version 一栏填 {expected}（也可填具体版本如 3.0.8，或 latest）；\
             留空即自动：Vue 2 项目用 3.0.x，Vue 3 项目用最新版。\
             该版本会装到独立的 tools/vue-language-server-versions/<版本> 目录并自带配套 TypeScript，\
             不会改动全局 npm 安装。改完重启语言服务器。"
        )
    } else {
        format!(
            "Vue 2 needs @vue/language-server {expected} (3.1+ dropped Vue 2 support). \
             In OpenIDEA open Settings › Languages & Frameworks › Language Servers and set the \
             Vue Language Server version to {expected} (an exact version such as 3.0.8, or latest, \
             also works); leaving it empty auto-detects — 3.0.x for a Vue 2 project, the latest \
             release otherwise. The IDE installs that release into its own \
             tools/vue-language-server-versions/<version> directory with its paired TypeScript, \
             so a global npm install is never touched. Restart the language server afterwards."
        )
    }
}

/// The ready-to-paste `.openidea/settings.toml` snippet for a Vue 2 project.
pub fn pin_setting(expected: &str) -> String {
    crate::ide_settings::snippet(&crate::ide_settings::Expected::new(expected))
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

    fn project_with_server(version: Option<&str>) -> VueProject {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies": {"vue": "^2.7.16"}}"#.into(),
        );
        if let Some(version) = version {
            files.0.insert(
                "node_modules/@vue/language-server/package.json".into(),
                format!(r#"{{"version": "{version}"}}"#),
            );
        }
        crate::vue::detect(&files).unwrap()
    }

    #[test]
    fn vue_two_requires_three_zero_x() {
        assert_eq!(
            evaluate(&project_with_server(Some("3.0.8")), DEFAULT_VUE2_VERSION),
            VersionStatus::Compatible("3.0.8".into())
        );
        assert_eq!(
            evaluate(&project_with_server(Some("3.1.0")), DEFAULT_VUE2_VERSION),
            VersionStatus::Unsupported("3.1.0".into())
        );
        assert_eq!(
            evaluate(&project_with_server(Some("3.2.0")), DEFAULT_VUE2_VERSION),
            VersionStatus::Unsupported("3.2.0".into())
        );
        assert_eq!(
            evaluate(&project_with_server(Some("2.0.0")), DEFAULT_VUE2_VERSION),
            VersionStatus::TooOld("2.0.0".into())
        );
        assert_eq!(
            evaluate(&project_with_server(None), DEFAULT_VUE2_VERSION),
            VersionStatus::Unknown
        );
    }

    #[test]
    fn evaluates_declared_server_spec_when_not_installed() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies": {"vue": "^2.7.16"}, "devDependencies": {"@vue/language-server": "^3.2.0"}}"#.into(),
        );
        let project = crate::vue::detect(&files).unwrap();
        assert_eq!(
            evaluate(&project, DEFAULT_VUE2_VERSION),
            VersionStatus::Unsupported("^3.2.0".into())
        );
    }

    #[test]
    fn pin_setting_contains_vue_two_toml_sections() {
        let text = pin_setting("3.0.11");
        assert!(text.contains("[toolDownloads]\nvueLanguageServerVersion = \"3.0.11\""));
        assert!(text.contains("[languageServers.vtsls]\nenabled = true"));
        // The vue-language-server enabled flag does not exist and is not written.
        assert!(!text.contains("[languageServers.vue-language-server]"));
    }
}
