//! Combines Vue 2 configuration and language-server version diagnostics.

use crate::config::{self, ConfigIssue, ConfigSettings, ConfigState};
use crate::ide_settings::{self, IdeIssue};
use crate::server::{self, VersionStatus};
use crate::vue::ProjectFiles;

/// Severity shown in the Vue2 view and notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// An action a diagnostic can offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    FixJsconfig,
    FixSettings,
    FixVersion,
    OpenSettings,
}

/// One finding for the Vue2 side bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub key: String,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub action: Option<Action>,
}

/// Diagnoses a Vue 2 project; returns `None` when the project is not Vue 2.
pub fn diagnose(
    files: &dyn ProjectFiles,
    config_settings: &ConfigSettings,
    expected: &ide_settings::Expected,
    check_version: bool,
    chinese: bool,
) -> Option<Vec<Diagnostic>> {
    let project = crate::vue::detect(files)?;
    let expected_version = expected.version;
    let state = ConfigState::load(files);
    let mut out = Vec::new();
    for issue in config::analyze(&state, &project, config_settings) {
        out.push(from_config_issue(&state, &issue, chinese));
    }
    let ide_text = files.read(ide_settings::SETTINGS_PATH).unwrap_or_default();
    for issue in ide_settings::analyze(&ide_text, expected) {
        let (title, detail) = issue.describe(chinese);
        out.push(Diagnostic {
            key: issue.key().into(),
            severity: if issue.is_error() {
                Severity::Error
            } else {
                Severity::Warning
            },
            title,
            detail,
            action: Some(from_ide_issue(&issue)),
        });
    }
    if check_version {
        match server::evaluate(&project, expected_version) {
            VersionStatus::Compatible(_) => {}
            VersionStatus::Unsupported(version) => out.push(Diagnostic {
                key: "vue-ls-version".into(),
                severity: Severity::Error,
                title: if chinese {
                    format!("Vue Language Server {version} 不支持 Vue 2")
                } else {
                    format!("Vue Language Server {version} does not support Vue 2")
                },
                detail: server::pin_guide(expected_version, chinese),
                action: Some(Action::FixVersion),
            }),
            VersionStatus::TooOld(version) => out.push(Diagnostic {
                key: "vue-ls-version".into(),
                severity: Severity::Warning,
                title: if chinese {
                    format!("Vue Language Server {version} 版本过旧")
                } else {
                    format!("Vue Language Server {version} is too old for Vue 2.7")
                },
                detail: server::pin_guide(expected_version, chinese),
                action: Some(Action::FixVersion),
            }),
            VersionStatus::Unknown => out.push(Diagnostic {
                key: "vue-ls-version-guide".into(),
                severity: Severity::Info,
                title: if chinese {
                    format!("Vue 2 建议将 Vue Language Server 固定为 {expected_version}")
                } else {
                    format!("Pin Vue Language Server to {expected_version} for Vue 2")
                },
                detail: server::pin_guide(expected_version, chinese),
                action: Some(Action::FixVersion),
            }),
        }
        if let Some(status) = server::ts_plugin_status(&project)
            && matches!(status, VersionStatus::Unsupported(_))
        {
            out.push(Diagnostic {
                key: "vue-ts-plugin-version".into(),
                severity: Severity::Warning,
                title: if chinese {
                    "本地 @vue/typescript-plugin 与 Vue 2 不兼容".into()
                } else {
                    "Local @vue/typescript-plugin is incompatible with Vue 2".into()
                },
                detail: server::pin_guide(expected_version, chinese),
                action: Some(Action::FixVersion),
            });
        }
    }
    if project.minor < 7 {
        out.push(Diagnostic {
            key: "vue-2-6".into(),
            severity: Severity::Warning,
            title: if chinese {
                "Vue 2.6 缺少 2.7 内置类型支持".into()
            } else {
                "Vue 2.6 lacks the built-in TypeScript types of 2.7".into()
            },
            detail: if chinese {
                "OpenIDEA 的 vtsls + vue-language-server hybrid 模式面向 Vue 2.7；\
                 建议升级到 vue@2.7，或为旧项目使用 @volar/vue-language-server@1.x。"
                    .into()
            } else {
                "OpenIDEA's vtsls + vue-language-server hybrid mode targets Vue 2.7. \
                 Upgrade to vue@2.7, or use @volar/vue-language-server@1.x for older projects."
                    .into()
            },
            action: None,
        });
    }
    Some(out)
}

/// The severity, title and detail of a config issue; the view and the editor share it.
pub fn describe(
    state: &ConfigState,
    issue: &ConfigIssue,
    chinese: bool,
) -> (Severity, String, String) {
    match issue {
        ConfigIssue::Missing => (
            Severity::Warning,
            if chinese {
                "缺少 jsconfig.json / tsconfig.json".into()
            } else {
                "No jsconfig.json / tsconfig.json".into()
            },
            if chinese {
                "vtsls 需要项目配置才能解析 Vue 2 组件、路径别名与模板跳转。点击修复可生成适配 Vue 2 的 jsconfig.json。"
                    .into()
            } else {
                "vtsls needs a project config to resolve Vue 2 components, path aliases and template navigation. \
                 Fix creates a Vue 2 oriented jsconfig.json."
                    .into()
            },
        ),
        ConfigIssue::InvalidJson => (
            Severity::Error,
            if chinese {
                "项目配置不是合法的 JSONC".into()
            } else {
                "Invalid JSONC in project config".into()
            },
            format!(
                "{} could not be parsed; fix it manually before vtsls can load it.",
                state.name
            ),
        ),
        ConfigIssue::Extends(base) => (
            Severity::Info,
            if chinese {
                format!("项目配置继承自 {base}")
            } else {
                format!("Project config extends {base}")
            },
            if chinese {
                "为避免覆盖基础配置，插件不会自动修改带 extends 的文件；请确认基础配置中已开启 strictFunctionTypes / strict。"
                    .into()
            } else {
                "To avoid overriding a shared base, this config is not patched automatically. \
                 Ensure strictFunctionTypes / strict is enabled in the base config."
                    .into()
            },
        ),
        ConfigIssue::Option {
            key,
            expected,
            actual,
            detail,
            ..
        } => {
            let severity = if *key == "strictFunctionTypes" {
                Severity::Error
            } else {
                Severity::Warning
            };
            let title = match *key {
                "strictFunctionTypes" => {
                    if chinese {
                        "strictFunctionTypes 未开启，模板跳转会失效"
                    } else {
                        "strictFunctionTypes is off — template navigation breaks"
                    }
                }
                "allowJs" => {
                    if chinese {
                        "allowJs 未开启"
                    } else {
                        "allowJs is off"
                    }
                }
                "moduleResolution" => {
                    if chinese {
                        "moduleResolution 不适配 Vue 2"
                    } else {
                        "moduleResolution is not Vue 2 compatible"
                    }
                }
                "experimentalDecorators" => {
                    if chinese {
                        "experimentalDecorators 未开启"
                    } else {
                        "experimentalDecorators is off"
                    }
                }
                "include" => {
                    if chinese {
                        "include 未覆盖 src"
                    } else {
                        "include does not cover src"
                    }
                }
                other => other,
            };
            (
                severity,
                title.into(),
                format!("{}: {expected} (current: {actual}). {}", state.name, detail),
            )
        }
        ConfigIssue::VueCompilerOptions {
            expected,
            actual,
            missing,
        } => {
            let target = expected
                .get("target")
                .map_or_else(|| "2.7".to_owned(), ToString::to_string);
            let expected_text = if expected.get("experimentalCompatMode").is_some() {
                format!("target {target} + experimentalCompatMode 2")
            } else {
                format!("target {target}")
            };
            (
                if *missing {
                    Severity::Warning
                } else {
                    Severity::Error
                },
                if *missing {
                    if chinese {
                        "缺少 vueCompilerOptions.target".to_owned()
                    } else {
                        "Missing vueCompilerOptions.target".to_owned()
                    }
                } else if chinese {
                    "vueCompilerOptions.target 与 Vue 2 版本不匹配".to_owned()
                } else {
                    "vueCompilerOptions.target does not match the Vue 2 version".to_owned()
                },
                if chinese {
                    format!(
                        "Vue 2.7 需要在 jsconfig.json / tsconfig.json 顶层声明 \"vueCompilerOptions\": {{\"target\": 2.7}}；\
                         Vue 2.6 及更旧版本需要 {{\"target\": 2, \"experimentalCompatMode\": 2}}。\
                         缺失或写成 target: 3 时 @vue/language-tools 会按 Vue 3 解析，模板类型检查与跳转随之失效。\
                         期望 {expected_text}，当前 {actual}。"
                    )
                } else {
                    format!(
                        "Vue 2.7 needs a top-level \"vueCompilerOptions\": {{\"target\": 2.7}}; \
                         Vue 2.6 and older need {{\"target\": 2, \"experimentalCompatMode\": 2}}. \
                         Missing (or target: 3) makes @vue/language-tools parse the project as Vue 3, \
                         breaking template type-checking and navigation. Expected {expected_text}, found {actual}."
                    )
                },
            )
        }
        ConfigIssue::Alias => (
            Severity::Warning,
            if chinese {
                "缺少 @/* 路径别名映射".into()
            } else {
                "Missing @/* path alias".into()
            },
            if chinese {
                "vtsls 只读取 jsconfig.json / tsconfig.json 的 paths；添加 @/* → src/* 以解析 @/ 开头的 import。"
                    .into()
            } else {
                "vtsls resolves @/ imports through compilerOptions.paths; map @/* to src/*.".into()
            },
        ),
    }
}

fn from_config_issue(state: &ConfigState, issue: &ConfigIssue, chinese: bool) -> Diagnostic {
    let action = if issue.fixable() {
        Some(Action::FixJsconfig)
    } else if matches!(issue, ConfigIssue::Extends(_)) {
        Some(Action::OpenSettings)
    } else {
        None
    };
    let (severity, title, detail) = describe(state, issue, chinese);
    Diagnostic {
        key: issue.key().into(),
        severity,
        title,
        detail,
        action,
    }
}

fn from_ide_issue(_issue: &IdeIssue) -> Action {
    Action::FixSettings
}

/// Counts errors and warnings for status bar summaries.
pub fn counts(diagnostics: &[Diagnostic]) -> (usize, usize) {
    (
        diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count(),
        diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count(),
    )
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

    #[test]
    fn ignores_non_vue_two_projects() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies":{"vue":"^3.5.0"}}"#.into(),
        );
        assert!(
            diagnose(
                &files,
                &ConfigSettings::default(),
                &ide_settings::Expected::new(server::DEFAULT_VUE2_VERSION),
                true,
                false
            )
            .is_none()
        );
    }

    #[test]
    fn reports_strict_and_version_problems() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies":{"vue":"^2.7.16"}}"#.into(),
        );
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"allowJs": true}, "include": ["src/**/*"]}"#.into(),
        );
        files.0.insert(
            "node_modules/@vue/language-server/package.json".into(),
            r#"{"version":"3.2.0"}"#.into(),
        );
        let found = diagnose(
            &files,
            &ConfigSettings::default(),
            &ide_settings::Expected::new(server::DEFAULT_VUE2_VERSION),
            true,
            false,
        )
        .unwrap();
        assert!(
            found
                .iter()
                .any(|d| d.key == "strict-function-types" && d.severity == Severity::Error)
        );
        assert!(
            found
                .iter()
                .any(|d| d.key == "vue-ls-version" && d.severity == Severity::Error)
        );
    }

    #[test]
    fn reports_vue_compiler_options_target_problems() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies":{"vue":"^2.7.16"}}"#.into(),
        );
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"strictFunctionTypes": true}, "include": ["src/**/*"]}"#.into(),
        );
        let found = diagnose(
            &files,
            &ConfigSettings::default(),
            &ide_settings::Expected::new(server::DEFAULT_VUE2_VERSION),
            false,
            false,
        )
        .unwrap();
        let missing = found
            .iter()
            .find(|d| d.key == "vue-compiler-options")
            .expect("missing vueCompilerOptions should be reported");
        assert_eq!(missing.severity, Severity::Warning);
        assert_eq!(missing.action, Some(Action::FixJsconfig));

        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"strictFunctionTypes": true}, "include": ["src/**/*"], "vueCompilerOptions": {"target": 3}}"#.into(),
        );
        let found = diagnose(
            &files,
            &ConfigSettings::default(),
            &ide_settings::Expected::new(server::DEFAULT_VUE2_VERSION),
            false,
            false,
        )
        .unwrap();
        assert!(
            found.iter().any(|d| d.key == "vue-compiler-options"
                && d.severity == Severity::Error
                && d.detail.contains("target 2.7")),
            "{found:?}"
        );
    }

    #[test]
    fn healthy_vue_two_project_has_no_errors() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies":{"vue":"^2.7.16"}}"#.into(),
        );
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"strictFunctionTypes": true}, "include": ["src/**/*"], "vueCompilerOptions": {"target": 2.7}}"#.into(),
        );
        files.0.insert(
            "node_modules/@vue/language-server/package.json".into(),
            r#"{"version":"3.0.8"}"#.into(),
        );
        files.0.insert(
            ide_settings::SETTINGS_PATH.into(),
            ide_settings::snippet(&ide_settings::Expected::new(server::DEFAULT_VUE2_VERSION)),
        );
        let found = diagnose(
            &files,
            &ConfigSettings::default(),
            &ide_settings::Expected::new(server::DEFAULT_VUE2_VERSION),
            true,
            false,
        )
        .unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn reports_missing_ide_settings() {
        let mut files = MemoryFiles::default();
        files.0.insert(
            "package.json".into(),
            r#"{"dependencies":{"vue":"^2.7.16"}}"#.into(),
        );
        files.0.insert(
            "jsconfig.json".into(),
            r#"{"compilerOptions": {"strictFunctionTypes": true}, "include": ["src/**/*"], "vueCompilerOptions": {"target": 2.7}}"#.into(),
        );
        let found = diagnose(
            &files,
            &ConfigSettings::default(),
            &ide_settings::Expected::new(server::DEFAULT_VUE2_VERSION),
            false,
            false,
        )
        .unwrap();
        for key in ["settings-vue-version", "settings-vtsls"] {
            assert!(
                found.iter().any(|d| d.key == key),
                "missing {key}: {found:?}"
            );
        }
        assert!(found.iter().all(|d| d.action == Some(Action::FixSettings)));
    }
}
