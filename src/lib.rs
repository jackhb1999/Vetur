//! Vetur adapts OpenIDEA's `vtsls` + `vue-language-server` configuration for Vue 2.
//!
//! All language features (highlighting, completion, navigation) come from the IDE's
//! language servers. This plugin only diagnoses and fixes the configuration those
//! servers read (`jsconfig.json` / `tsconfig.json`) and checks the Vue Language
//! Server version (3.1+ dropped Vue 2).

mod config;
mod diagnostics;
mod jsonc;
mod server;
mod vue;

use config::{ConfigSettings, ConfigState};
use diagnostics::{Action, Diagnostic, Severity};
use openidea_plugin::views::{Body, Button, TreeItem, View, ViewEvent, Viewport, Views};
use openidea_plugin::{
    Context, Error, Event, EventKind, Invocation, NotificationAction, NotificationLevel, Plugin,
    StatusItem, StatusMenuEntry, host, register_plugin,
};
use vue::ProjectFiles;

const VIEW: &str = "vetur";
const STATUS_ID: &str = "vetur";

/// The plugin instance; state is a cache and can be rebuilt at any time.
#[derive(Default)]
pub struct Vetur {
    diagnostics: Vec<Diagnostic>,
    is_vue2: bool,
    chinese: bool,
}

/// Bridges the host's project file API to the pure configuration modules.
struct HostFiles<'a> {
    project: &'a host::Project,
}

impl ProjectFiles for HostFiles<'_> {
    fn read(&self, rel: &str) -> Option<String> {
        self.project.read_file(rel).ok()
    }
}

/// Effective plugin settings, falling back to the values declared in `settings/vetur.json`.
struct Settings {
    auto_fix: bool,
    config: ConfigSettings,
    check_version: bool,
    expected_version: String,
}

impl Settings {
    fn load() -> Self {
        let boolean = |key: &str, default: bool| {
            host::setting(key)
                .and_then(|raw| serde_json::from_str::<bool>(&raw).ok())
                .unwrap_or(default)
        };
        let expected_version = host::setting("expectedVueLanguageServerVersion")
            .and_then(|raw| serde_json::from_str::<String>(&raw).ok())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| server::DEFAULT_VUE2_VERSION.to_owned());
        Self {
            auto_fix: boolean("autoFixJsconfig", false),
            config: ConfigSettings {
                strict_function_types: boolean("strictFunctionTypes", true),
                manage_alias: boolean("manageAlias", true),
            },
            check_version: boolean("checkServerVersion", true),
            expected_version,
        }
    }
}

impl Vetur {
    /// Recomputes diagnostics and updates the status bar item.
    fn refresh(&mut self, ctx: Option<&Invocation>) -> Result<(), Error> {
        let project = ctx
            .and_then(|c| c.project())
            .or_else(host::invoking_project)
            .or_else(|| host::projects().ok().and_then(|ps| ps.into_iter().next()));
        self.chinese = host::locale().starts_with("zh");
        let Some(project) = project else {
            self.diagnostics.clear();
            self.is_vue2 = false;
            return Ok(());
        };
        let files = HostFiles { project: &project };
        let settings = Settings::load();
        self.diagnostics = diagnostics::diagnose(
            &files,
            &settings.config,
            &settings.expected_version,
            settings.check_version,
            self.chinese,
        )
        .unwrap_or_default();
        self.is_vue2 = vue::detect(&files).is_some();

        // Auto-fix only runs when the user opted in and there is an actual fixable problem.
        if settings.auto_fix
            && self
                .diagnostics
                .iter()
                .any(|d| d.action == Some(Action::FixJsconfig))
        {
            let _ = apply_fix(&project, &settings, false, self.chinese);
            self.diagnostics = diagnostics::diagnose(
                &files,
                &settings.config,
                &settings.expected_version,
                settings.check_version,
                self.chinese,
            )
            .unwrap_or_default();
        }
        self.update_status();
        Ok(())
    }

    fn update_status(&self) {
        if !self.is_vue2 {
            host::remove_status_item(STATUS_ID);
            return;
        }
        let (errors, warnings) = diagnostics::counts(&self.diagnostics);
        let text = if self.diagnostics.is_empty() {
            "Vetur: Vue 2 ✓".to_owned()
        } else {
            format!("Vetur: {errors} errors, {warnings} warnings")
        };
        let tooltip = if self.chinese {
            "Vue 2 配置适配（vtsls + vue-language-server）；点击查看诊断与修复"
        } else {
            "Vue 2 configuration adapter (vtsls + vue-language-server); click for diagnosis and fixes"
        };
        let item = StatusItem {
            text,
            tooltip: Some(tooltip.into()),
            command: Some("diagnose".into()),
        };
        let menu = vec![
            StatusMenuEntry::action("Diagnose Vue 2 Setup", "diagnose"),
            StatusMenuEntry::action("Fix jsconfig.json for Vue 2", "fix-jsconfig"),
            StatusMenuEntry::action("Pin Vue Language Server to 3.0.x", "fix-version"),
            StatusMenuEntry::Separator,
            StatusMenuEntry::action("Open Vetur Settings", "open-settings"),
        ];
        if let Err(err) = host::set_status_item_menu(STATUS_ID, &item, &menu) {
            host::log(
                openidea_plugin::LogLevel::Warn,
                &format!("Vetur status item: {err}"),
            );
        }
    }

    fn diagnose_command(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        self.refresh(Some(ctx))?;
        host::refresh_view(VIEW);
        if !self.is_vue2 {
            let body = if self.chinese {
                "当前项目未检测到 Vue 2 依赖，无需 Vetur 适配。"
            } else {
                "No Vue 2 dependency found in this project; no Vetur adaptation needed."
            };
            host::notify(NotificationLevel::Info, "Vetur", body);
            return Ok(Some(body.into()));
        }
        if self.diagnostics.is_empty() {
            let body = if self.chinese {
                "Vue 2 配置检查通过：vtsls 与 Vue Language Server 的配置适配正常。"
            } else {
                "Vue 2 setup is healthy: vtsls and Vue Language Server configuration looks good."
            };
            host::notify(NotificationLevel::Info, "Vetur", body);
            return Ok(Some(body.into()));
        }
        let (errors, warnings) = diagnostics::counts(&self.diagnostics);
        let body = if self.chinese {
            format!("发现 {errors} 个错误、{warnings} 个警告，详见 Vetur 侧边栏。")
        } else {
            format!("Found {errors} errors and {warnings} warnings; see the Vetur side bar.")
        };
        let actions = vec![
            NotificationAction::new(
                if self.chinese {
                    "修复 jsconfig.json"
                } else {
                    "Fix jsconfig.json"
                },
                "fix-jsconfig",
            ),
            NotificationAction::new(
                if self.chinese {
                    "版本建议"
                } else {
                    "Version Guide"
                },
                "fix-version",
            ),
        ];
        let _ = host::notify_with_actions(NotificationLevel::Warning, "Vetur", &body, &actions);
        Ok(Some(body))
    }

    fn fix_version_command(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        let settings = Settings::load();
        self.chinese = host::locale().starts_with("zh");
        let guide = server::pin_guide(&settings.expected_version, self.chinese);
        let setting = server::pin_setting(&settings.expected_version);
        let _ = host::copy_to_clipboard(&setting);
        let actions = vec![NotificationAction::new(
            if self.chinese {
                "打开插件设置"
            } else {
                "Open Vetur Settings"
            },
            "open-settings",
        )];
        let _ = host::notify_with_actions(NotificationLevel::Info, "Vetur", &guide, &actions);
        let _ = self.refresh(Some(ctx));
        host::refresh_view(VIEW);
        Ok(Some(setting))
    }
}

/// Applies the computed config fix to the project, keeping a `.vetur.bak` backup.
fn apply_fix(
    project: &host::Project,
    settings: &Settings,
    notify: bool,
    chinese: bool,
) -> Result<Option<String>, Error> {
    let files = HostFiles { project };
    let Some(vue) = vue::detect(&files) else {
        return Err(if chinese {
            "不是 Vue 2 项目".into()
        } else {
            "not a Vue 2 project".into()
        });
    };
    let state = ConfigState::load(&files);
    let issues = config::analyze(&state, &vue, &settings.config);
    if !issues.iter().any(|i| i.fixable()) {
        return Ok(None);
    }
    let patched = config::fix(&state, &vue, &settings.config).map_err(Error::from)?;
    if state.exists {
        let backup = format!("{}.vetur.bak", state.name);
        if !project.exists(&backup).unwrap_or(false) {
            project.write_file(&backup, &state.text)?;
        }
    }
    project.write_file(state.name, &patched)?;

    if notify {
        let body = if chinese {
            if state.exists {
                format!(
                    "已修复 {}（原文件备份为 {}.vetur.bak）。请重启语言服务器以生效。",
                    state.name, state.name
                )
            } else {
                "已创建适配 Vue 2 的 jsconfig.json。请重启语言服务器以生效。".to_owned()
            }
        } else if state.exists {
            format!(
                "Patched {} (backup at {}.vetur.bak). Restart the language server to apply.",
                state.name, state.name
            )
        } else {
            "Created jsconfig.json for Vue 2. Restart the language server to apply.".to_owned()
        };
        let actions = vec![
            NotificationAction::new(
                if chinese {
                    "打开配置"
                } else {
                    "Open Config"
                },
                "open-config",
            )
            .argument(state.name),
        ];
        let _ = host::notify_with_actions(NotificationLevel::Info, "Vetur", &body, &actions);
    }
    Ok(Some(state.name.to_owned()))
}

impl Plugin for Vetur {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        for kind in [
            EventKind::FileSaved,
            EventKind::FilesChanged,
            EventKind::FileOpened,
            EventKind::SettingsChanged,
        ] {
            host::subscribe(kind)?;
        }
        self.refresh(None)
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        let relevant = events.iter().any(|e| match e {
            Event::FileSaved(_) | Event::FilesChanged(_) | Event::FileOpened(_) => true,
            Event::Other { kind, .. } => kind == "settings-changed",
            _ => false,
        });
        if !relevant {
            return;
        }
        if self.refresh(Some(ctx)).is_ok() {
            host::refresh_view(VIEW);
        }
    }

    fn run_command(
        &mut self,
        id: &str,
        ctx: &Invocation,
        arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            "diagnose" => self.diagnose_command(ctx),
            "fix-jsconfig" => {
                let settings = Settings::load();
                let chinese = host::locale().starts_with("zh");
                let project = ctx
                    .project()
                    .or_else(host::invoking_project)
                    .or_else(|| host::projects().ok().and_then(|ps| ps.into_iter().next()))
                    .ok_or_else(|| Error::NotFound("no open project".into()))?;
                let result = apply_fix(&project, &settings, true, chinese)?;
                let _ = self.refresh(Some(ctx));
                host::refresh_view(VIEW);
                Ok(result)
            }
            "fix-version" => self.fix_version_command(ctx),
            "open-config" => {
                let name = arg.unwrap_or("jsconfig.json");
                let project = ctx
                    .project()
                    .or_else(host::invoking_project)
                    .or_else(|| host::projects().ok().and_then(|ps| ps.into_iter().next()))
                    .ok_or_else(|| Error::NotFound("no open project".into()))?;
                let root = project.root()?;
                host::open_editor(&format!("{root}/{name}"), None)?;
                Ok(None)
            }
            "open-view" => {
                self.refresh(Some(ctx))?;
                host::reveal_view(VIEW)?;
                host::refresh_view(VIEW);
                Ok(None)
            }
            "open-settings" => {
                host::open_settings(Some("vue2"))?;
                Ok(None)
            }
            other => Err(Error::Invalid(format!("unknown command {other}"))),
        }
    }
}

fn diagnostic_item(diagnostic: &Diagnostic, parent: Option<&str>) -> TreeItem {
    let mut item = TreeItem::new(&format!("diag:{}", diagnostic.key), &diagnostic.title)
        .detail(&diagnostic.detail)
        .icon(match diagnostic.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        });
    if let Some(parent) = parent {
        item = item.parent(parent);
    }
    item
}

impl Views for Vetur {
    fn render(
        &mut self,
        _view: &str,
        _viewport: Option<Viewport>,
        ctx: &Invocation,
    ) -> Result<View, Error> {
        self.refresh(Some(ctx))?;
        let mut items = Vec::new();
        if !self.is_vue2 {
            items.push(
                TreeItem::new(
                    "not-vue2",
                    if self.chinese { "当前项目不是 Vue 2 项目" } else { "Not a Vue 2 project" },
                )
                .detail(if self.chinese {
                    "未检测到 vue@2 依赖；高亮与跳转由 OpenIDEA 的 vtsls + vue-language-server 提供。"
                } else {
                    "No vue@2 dependency found. Highlighting and navigation come from OpenIDEA's vtsls + vue-language-server."
                })
                .icon("info"),
            );
        } else if self.diagnostics.is_empty() {
            items.push(
                TreeItem::new(
                    "healthy",
                    if self.chinese { "Vue 2 配置适配正常" } else { "Vue 2 configuration is ready" },
                )
                .detail(if self.chinese {
                    "jsconfig.json / tsconfig.json 与 Vue Language Server 版本均适配 Vue 2。"
                } else {
                    "jsconfig.json / tsconfig.json and the Vue Language Server version support Vue 2."
                })
                .icon("check"),
            );
        } else {
            let mut groups: Vec<(Action, Vec<&Diagnostic>)> = Vec::new();
            let mut standalone = Vec::new();
            for diagnostic in &self.diagnostics {
                if let Some(action) = diagnostic.action {
                    if let Some((_, list)) = groups.iter_mut().find(|(a, _)| *a == action) {
                        list.push(diagnostic);
                    } else {
                        groups.push((action, vec![diagnostic]));
                    }
                } else {
                    standalone.push(diagnostic);
                }
            }
            for (action, list) in groups {
                let parent = format!("action:{}", action.command());
                let label = match action {
                    Action::FixJsconfig => {
                        if self.chinese {
                            "修复 jsconfig.json"
                        } else {
                            "Fix jsconfig.json"
                        }
                    }
                    Action::FixVersion => {
                        if self.chinese {
                            "查看版本固定建议"
                        } else {
                            "Show version guide"
                        }
                    }
                    Action::OpenSettings => {
                        if self.chinese {
                            "打开插件设置"
                        } else {
                            "Open Vetur settings"
                        }
                    }
                };
                items.push(
                    TreeItem::new(&parent, label)
                        .icon("run")
                        .detail(if self.chinese {
                            "点击执行"
                        } else {
                            "Activate to run"
                        })
                        .expandable(true),
                );
                for diagnostic in list {
                    items.push(diagnostic_item(diagnostic, Some(&parent)));
                }
            }
            for diagnostic in standalone {
                items.push(diagnostic_item(diagnostic, None));
            }
        }
        let status = if self.is_vue2 {
            let (errors, warnings) = diagnostics::counts(&self.diagnostics);
            format!("Vue 2 · {errors} errors · {warnings} warnings")
        } else {
            "Vue 2 not detected".into()
        };
        Ok(View::new(Body::Tree(items))
            .button(Button::new("diagnose", "Refresh").icon("refresh"))
            .button(Button::new("fix-jsconfig", "Fix jsconfig").icon("check"))
            .button(Button::new("fix-version", "Version Guide").icon("info"))
            .status(&status))
    }

    fn handle(&mut self, _view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        match event {
            ViewEvent::Button(id) => {
                self.run_command(&id, ctx, None)?;
            }
            ViewEvent::Activate(key) | ViewEvent::Select(key) => {
                if let Some(command) = key.strip_prefix("action:") {
                    self.run_command(command, ctx, None)?;
                }
            }
            _ => return Ok(()),
        }
        host::refresh_view(VIEW);
        Ok(())
    }
}

register_plugin!(Vetur, views);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    #[test]
    fn diagnose_fixes_jsconfig_for_vue_two_project() {
        let host = MockHost::install();
        host.set_project_root(Some("/project"));
        host.add_file(
            "package.json",
            r#"{"dependencies": {"vue": "^2.7.16", "@vue/cli-service": "^5.0.0"}}"#,
        );
        host.add_file("jsconfig.json", "{\n  // keep this comment\n  \"compilerOptions\": {\n    \"allowJs\": true,\n  },\n  \"include\": [\"src/**/*\"],\n}");
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin.run_command("diagnose", &invocation, None).unwrap();
        assert!(plugin.is_vue2);
        assert!(
            plugin
                .diagnostics
                .iter()
                .any(|d| d.key == "strict-function-types")
        );
        assert!(host.status_items().contains_key(STATUS_ID));
        assert!(!host.status_menu(STATUS_ID).is_empty());

        plugin
            .run_command("fix-jsconfig", &invocation, None)
            .unwrap();
        let project = host::invoking_project().unwrap();
        let patched = project.read_file("jsconfig.json").unwrap();
        assert!(patched.contains("// keep this comment"));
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
            serde_json::json!(true)
        );
        assert!(project.read_file("jsconfig.json.vetur.bak").is_ok());
        assert!(
            !plugin
                .diagnostics
                .iter()
                .any(|d| d.severity != Severity::Info),
            "{:?}",
            plugin.diagnostics
        );
    }

    #[test]
    fn fix_version_command_reports_pin_setting() {
        let host = MockHost::install();
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let out = plugin
            .run_command("fix-version", &invocation, None)
            .unwrap();
        assert_eq!(
            out.as_deref(),
            Some(r#"{"toolDownloads": {"vueLanguageServerVersion": "3.0.x"}}"#)
        );
        assert_eq!(
            host.clipboard().as_deref(),
            Some(r#"{"toolDownloads": {"vueLanguageServerVersion": "3.0.x"}}"#)
        );
    }

    #[test]
    fn render_shows_diagnostics_and_actions() {
        let host = MockHost::install();
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file("jsconfig.json", r#"{"compilerOptions": {}}"#);
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let view = plugin.render(VIEW, None, &invocation).unwrap();
        assert_eq!(view.toolbar.len(), 3);
        let Body::Tree(items) = view.body else {
            panic!("expected a tree")
        };
        assert!(items.iter().any(|i| i.key == "action:fix-jsconfig"));
        assert!(items.iter().any(|i| i.key == "diag:strict-function-types"));
    }
}
