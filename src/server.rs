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

/// The default version line that supports Vue 2 in OpenIDEA.
pub const DEFAULT_VUE2_VERSION: &str = "3.0.x";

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

/// Human-readable guidance for pinning the IDE-managed Vue Language Server.
pub fn pin_guide(expected: &str, chinese: bool) -> String {
    if chinese {
        format!(
            "Vue 2 请使用 @vue/language-server {}（3.1+ 已移除 Vue 2 支持）。\
             在 OpenIDEA 中打开 Settings › Language Servers › Vue Language Server version，\
             填入 {}；若项目 node_modules 中存在新版 @vue/language-server，请一并降级。\
             配置后重启语言服务器。",
            expected, expected
        )
    } else {
        format!(
            "Vue 2 needs @vue/language-server {} (3.1+ dropped Vue 2 support). \
             In OpenIDEA set Settings › Language Servers › Vue Language Server version to {}, \
             and downgrade any project-local @vue/language-server. Restart the language server afterwards.",
            expected, expected
        )
    }
}

/// The exact IDE setting key and value to copy to the clipboard.
pub fn pin_setting(expected: &str) -> String {
    format!(r#"{{"toolDownloads": {{"vueLanguageServerVersion": "{expected}"}}}}"#)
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
    fn pin_setting_is_valid_json() {
        let text = pin_setting("3.0.x");
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["toolDownloads"]["vueLanguageServerVersion"], "3.0.x");
    }
}
