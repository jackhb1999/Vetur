//! Vue2 adapts OpenIDEA's `vtsls` + `vue-language-server` configuration for Vue 2.
//!
//! All language features (highlighting, completion, navigation) come from the IDE's
//! language servers. This plugin diagnoses and repairs everything they read:
//! `jsconfig.json` / `tsconfig.json` and `.openidea/settings.toml`.

mod config;
mod diagnostics;
mod editor;
mod ide_settings;
mod import_nav;
mod jsonc;
mod runtime;
mod server;
mod view;
mod vue;
mod vue_nav;

use config::{ConfigSettings, ConfigState};
use diagnostics::{Action, Diagnostic, Severity};
use openidea_plugin::views::{Body, Button, View, ViewEvent, Viewport, Views};
use openidea_plugin::{
    Context, Error, Event, EventKind, FileDialog, FileFilter, Invocation, NotificationAction,
    NotificationLevel, PickItem, Plugin, host, register_plugin,
};
use vue::ProjectFiles;

const VIEW: &str = "vetur";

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
    template_navigation: bool,
    import_navigation: bool,
    expected_version: String,
    executable_path: String,
    node_interpreter: String,
}

impl Settings {
    fn load() -> Self {
        let boolean = |key: &str, default: bool| {
            host::setting(key)
                .and_then(|raw| serde_json::from_str::<bool>(&raw).ok())
                .unwrap_or(default)
        };
        let string = |key: &str| {
            host::setting(key)
                .and_then(|raw| serde_json::from_str::<String>(&raw).ok())
                .unwrap_or_default()
        };
        let expected_version = host::setting("expectedVueLanguageServerVersion")
            .and_then(|raw| serde_json::from_str::<String>(&raw).ok())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| ide_settings::DEFAULT_VUE_LS_VERSION.to_owned());
        Self {
            auto_fix: boolean("autoFixJsconfig", false),
            config: ConfigSettings {
                strict_function_types: boolean("strictFunctionTypes", true),
                manage_alias: boolean("manageAlias", true),
                manage_vue_compiler_options: boolean("manageVueCompilerOptions", true),
            },
            check_version: boolean("checkServerVersion", true),
            template_navigation: boolean("templateNavigation", true),
            import_navigation: boolean("importNavigation", false),
            expected_version,
            executable_path: string("vueLanguageServerExecutablePath"),
            node_interpreter: string("nodeInterpreterPath"),
        }
    }

    /// What the plugin settings ask `.openidea/settings.toml` to contain.
    fn expected(&self) -> ide_settings::Expected<'_> {
        ide_settings::Expected {
            version: &self.expected_version,
            tool_path: self.configured_tool_path(),
            node_interpreter: self.configured_node_interpreter(),
        }
    }

    /// An explicit executable path configured in the plugin settings, if any.
    fn configured_tool_path(&self) -> Option<&str> {
        let path = self.executable_path.trim();
        (!path.is_empty()).then_some(path)
    }

    /// A Node interpreter configured in the plugin settings, if any.
    fn configured_node_interpreter(&self) -> Option<&str> {
        let path = self.node_interpreter.trim();
        (!path.is_empty()).then_some(path)
    }

    /// Best-effort managed runtime path for the current project and host OS.
    fn managed_path(&self, project_root: &str) -> Option<String> {
        runtime::candidates(&self.expected_version, project_root)
            .into_iter()
            .find(|c| c.primary)
            .and_then(|c| c.path)
    }
}

/// Root files that mark a Vue project: Vue CLI / webpack (`vue.config.js`,
/// `build/webpack.base.conf.js`), Vite (`vite.config.js` / `.ts`), Nuxt 2
/// (`nuxt.config.js`), a plain webpack config, or a Vite `jsconfig.json`; plus
/// `src/App.vue`, which Vue CLI / Vite templates have even when `vue.config.js`
/// and `jsconfig.json` are absent.
const WORKSPACE_MARKERS: &[&str] = &[
    "vue.config.js",
    "vite.config.js",
    "vite.config.ts",
    "src/App.vue",
    "nuxt.config.js",
    "build/webpack.base.conf.js",
    "webpack.config.js",
    "jsconfig.json",
];

/// `when` clause of the sidebar view and every command in `plugin.toml`: the
/// plugin only shows up in a project with `package.json` and one of the Vue
/// markers in [`WORKSPACE_MARKERS`].
pub const WORKSPACE_WHEN: &str = "workspaceContains:package.json && (workspaceContains:vue.config.js || workspaceContains:vite.config.js || workspaceContains:vite.config.ts || workspaceContains:src/App.vue || workspaceContains:nuxt.config.js || workspaceContains:build/webpack.base.conf.js || workspaceContains:webpack.config.js || workspaceContains:jsconfig.json)";

/// Whether the open project matches the activation markers in [`WORKSPACE_WHEN`].
/// Editor providers run whenever the IDE calls them, so this gates them too:
/// outside these projects the plugin stays inert even if its code was woken.
pub(crate) fn workspace_matches(project: &host::Project) -> bool {
    let has = |rel: &str| project.exists(rel).unwrap_or(false);
    has("package.json") && WORKSPACE_MARKERS.iter().any(|marker| has(marker))
}

fn current_project(ctx: Option<&Invocation>) -> Option<host::Project> {
    ctx.and_then(|c| c.project())
        .or_else(host::invoking_project)
        .or_else(|| host::projects().ok().and_then(|ps| ps.into_iter().next()))
}

fn project_root(project: &host::Project) -> String {
    project.root().unwrap_or_default()
}

impl Vetur {
    /// Recomputes diagnostics and updates the status bar item.
    fn refresh(&mut self, ctx: Option<&Invocation>) -> Result<(), Error> {
        let Some(project) = current_project(ctx) else {
            self.diagnostics.clear();
            self.is_vue2 = false;
            self.chinese = host::locale().starts_with("zh");
            return Ok(());
        };
        self.chinese = host::locale().starts_with("zh");
        if !workspace_matches(&project) {
            self.diagnostics.clear();
            self.is_vue2 = false;
            return Ok(());
        }
        let files = HostFiles { project: &project };
        let settings = Settings::load();
        self.diagnostics = diagnostics::diagnose(
            &files,
            &settings.config,
            &settings.expected(),
            settings.check_version,
            self.chinese,
        )
        .unwrap_or_default();
        self.is_vue2 = vue::detect(&files).is_some();

        // Auto-fix only runs when the user opted in and there is a fixable config problem.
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
                &settings.expected(),
                settings.check_version,
                self.chinese,
            )
            .unwrap_or_default();
        }
        Ok(())
    }

    /// Full, concrete report of the project's Vue 2 setup, with current vs expected values.
    fn report(&self, ctx: &Invocation) -> Result<String, Error> {
        let settings = Settings::load();
        let Some(project) = current_project(Some(ctx)) else {
            return Ok(if self.chinese {
                "当前没有打开的项目。".into()
            } else {
                "No open project.".into()
            });
        };
        let files = HostFiles { project: &project };
        let vue = vue::detect(&files);
        let config = ConfigState::load(&files);
        let ide_text = files.read(ide_settings::SETTINGS_PATH).unwrap_or_default();
        let config_issues = vue
            .as_ref()
            .map(|v| config::analyze(&config, v, &settings.config))
            .unwrap_or_default();
        let ide_issues = ide_settings::analyze(&ide_text, &settings.expected());
        let (errors, warnings) = diagnostics::counts(&self.diagnostics);
        let mut lines = Vec::new();
        let managed = settings.managed_path(&project_root(&project));

        if self.chinese {
            lines.push(format!("Vue2 项目诊断（{errors} 错误 / {warnings} 警告）"));
            match &vue {
                Some(v) => lines.push(format!(
                    "  package.json: vue {} (解析版本 {})",
                    v.vue_spec,
                    v.vue_version.as_deref().unwrap_or("未知")
                )),
                None => lines.push("  package.json: 未检测到 vue@2 依赖".into()),
            }
            lines.push(format!(
                "  {}（{}）: {}",
                config.name,
                if config.exists { "已存在" } else { "缺失" },
                if config_issues.is_empty() {
                    "✓ 已适配".into()
                } else {
                    format!("✗ {} 项需调整", config_issues.len())
                }
            ));
            for issue in &config_issues {
                let (_, title, detail) = diagnostics::describe(&config, issue, true);
                lines.push(format!("    - {title}"));
                lines.push(format!("      {detail}"));
            }
            lines.push(format!(
                "  .openidea/settings.toml（{}）: {}",
                if files.read(ide_settings::SETTINGS_PATH).is_some() {
                    "已存在"
                } else {
                    "缺失"
                },
                if ide_issues.is_empty() {
                    "✓ 已配置".into()
                } else {
                    format!("✗ {} 项需补充", ide_issues.len())
                }
            ));
            lines.push(format!(
                "    {}",
                ide_settings::status_line(
                    &ide_text,
                    "toolDownloads",
                    "vueLanguageServerVersion",
                    &settings.expected_version
                )
            ));
            lines.push(format!(
                "    {}",
                ide_settings::status_line(&ide_text, "languageServers.vtsls", "enabled", "true")
            ));
            match ide_settings::TomlDoc::parse(&ide_text).value("tools.vue-language-server", "path")
            {
                Some(path) => lines.push(format!(
                    "    {} [托管默认：{}]",
                    ide_settings::status_line(
                        &ide_text,
                        "tools.vue-language-server",
                        "path",
                        &path
                    ),
                    managed.as_deref().unwrap_or("按系统推断")
                )),
                None => lines.push(format!(
                    "    · [tools.vue-language-server] path 未覆盖（IDE 自动解析到 {}）",
                    managed.as_deref().unwrap_or("应用本地数据目录")
                )),
            }
            match ide_settings::TomlDoc::parse(&ide_text).value("languages.node", "interpreter") {
                Some(interpreter) => lines.push(format!(
                    "    {}",
                    ide_settings::status_line(
                        &ide_text,
                        "languages.node",
                        "interpreter",
                        &interpreter
                    )
                )),
                None => lines.push("    · [languages.node] interpreter 未设置（不检查）".into()),
            }
            lines.push("    · Vue 2 适配 Node 14–18".into());
            for issue in &ide_issues {
                let (title, detail) = issue.describe(true);
                lines.push(format!("    - {title}"));
                lines.push(format!("      {detail}"));
            }
            for d in &self.diagnostics {
                if d.key.starts_with("vue-ls-") || d.key.starts_with("vue-2-6") {
                    lines.push(format!("  - {}: {}", d.title, d.detail));
                }
            }
            lines.push(format!(
                "  Vue Language Server 运行文件：{}",
                managed
                    .as_deref()
                    .unwrap_or("由 OpenIDEA 应用本地数据目录自动解析")
            ));
            lines.push(
                "  建议：运行「Vue2: Fix Everything」或点击侧边栏中的单条诊断逐项修复；\
                 运行「Vue2: Set Vue Language Server Executable Path」设置运行文件路径。"
                    .into(),
            );
        } else {
            lines.push(format!(
                "Vue2 project diagnosis ({errors} errors / {warnings} warnings)"
            ));
            match &vue {
                Some(v) => lines.push(format!(
                    "  package.json: vue {} (resolved {})",
                    v.vue_spec,
                    v.vue_version.as_deref().unwrap_or("unknown")
                )),
                None => lines.push("  package.json: no vue@2 dependency found".into()),
            }
            lines.push(format!(
                "  {} ({}): {}",
                config.name,
                if config.exists { "present" } else { "missing" },
                if config_issues.is_empty() {
                    "✓ ready".into()
                } else {
                    format!("✗ {} issue(s)", config_issues.len())
                }
            ));
            for issue in &config_issues {
                let (_, title, detail) = diagnostics::describe(&config, issue, false);
                lines.push(format!("    - {title}"));
                lines.push(format!("      {detail}"));
            }
            lines.push(format!(
                "  .openidea/settings.toml ({}): {}",
                if files.read(ide_settings::SETTINGS_PATH).is_some() {
                    "present"
                } else {
                    "missing"
                },
                if ide_issues.is_empty() {
                    "✓ ready".into()
                } else {
                    format!("✗ {} issue(s)", ide_issues.len())
                }
            ));
            lines.push(format!(
                "    {}",
                ide_settings::status_line(
                    &ide_text,
                    "toolDownloads",
                    "vueLanguageServerVersion",
                    &settings.expected_version
                )
            ));
            lines.push(format!(
                "    {}",
                ide_settings::status_line(&ide_text, "languageServers.vtsls", "enabled", "true")
            ));
            match ide_settings::TomlDoc::parse(&ide_text).value("tools.vue-language-server", "path")
            {
                Some(path) => lines.push(format!(
                    "    {} [managed default: {}]",
                    ide_settings::status_line(
                        &ide_text,
                        "tools.vue-language-server",
                        "path",
                        &path
                    ),
                    managed.as_deref().unwrap_or("auto")
                )),
                None => lines.push(format!(
                    "    . [tools.vue-language-server] path not overridden (IDE resolves {})",
                    managed.as_deref().unwrap_or("the managed runtime")
                )),
            }
            match ide_settings::TomlDoc::parse(&ide_text).value("languages.node", "interpreter") {
                Some(interpreter) => lines.push(format!(
                    "    {}",
                    ide_settings::status_line(
                        &ide_text,
                        "languages.node",
                        "interpreter",
                        &interpreter
                    )
                )),
                None => {
                    lines.push("    . [languages.node] interpreter not set (not checked)".into())
                }
            }
            lines.push("    . Vue 2 targets Node 14-18".into());
            for issue in &ide_issues {
                let (title, detail) = issue.describe(false);
                lines.push(format!("    - {title}"));
                lines.push(format!("      {detail}"));
            }
            lines.push(format!(
                "  Vue Language Server runtime: {}",
                managed
                    .as_deref()
                    .unwrap_or("resolved by OpenIDEA's local application data directory")
            ));
            lines.push(
                "  Tip: run \"Vue2: Fix Everything\" or \"Vue2: Set Vue Language Server Executable Path\"."
                    .into(),
            );
        }
        let report = lines.join("\n");
        host::log(openidea_plugin::LogLevel::Info, &report);
        Ok(report)
    }

    fn diagnose_command(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        self.refresh(Some(ctx))?;
        host::reveal_view(VIEW)?;
        host::refresh_view(VIEW);
        let report = self.report(ctx)?;
        if !self.is_vue2 {
            host::notify(NotificationLevel::Info, "Vue2", &report);
            return Ok(Some(report));
        }
        if self.diagnostics.is_empty() {
            host::notify(NotificationLevel::Info, "Vue2", &report);
            return Ok(Some(report));
        }
        let actions = vec![
            NotificationAction::new(
                if self.chinese {
                    "一键修复全部"
                } else {
                    "Fix Everything"
                },
                "fix-all",
            ),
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
                    "修复项目设置"
                } else {
                    "Fix Project Settings"
                },
                "fix-settings",
            ),
        ];
        let _ = host::notify_with_actions(NotificationLevel::Warning, "Vue2", &report, &actions);
        Ok(Some(report))
    }

    fn fix_version_command(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        let settings = Settings::load();
        self.chinese = host::locale().starts_with("zh");
        let guide = server::pin_guide(&settings.expected_version, self.chinese);
        let snippet = server::pin_setting(&settings.expected_version);
        let _ = host::copy_to_clipboard(&snippet);
        let actions = vec![
            NotificationAction::new(
                if self.chinese {
                    "补充到 .openidea/settings.toml"
                } else {
                    "Patch .openidea/settings.toml"
                },
                "fix-settings",
            ),
            NotificationAction::new(
                if self.chinese {
                    "打开 IDE 设置"
                } else {
                    "Open IDE Settings"
                },
                "open-settings",
            ),
        ];
        let _ = host::notify_with_actions(NotificationLevel::Info, "Vue2", &guide, &actions);
        let _ = self.refresh(Some(ctx));
        host::refresh_view(VIEW);
        Ok(Some(snippet))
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
        let _ = host::notify_with_actions(NotificationLevel::Info, "Vue2", &body, &actions);
    }
    Ok(Some(state.name.to_owned()))
}

/// Applies a single config fix selected from the Vue2 view.
fn apply_single_issue(
    project: &host::Project,
    settings: &Settings,
    key: &str,
    chinese: bool,
) -> Result<Option<String>, Error> {
    let files = HostFiles { project };
    let Some(vue) = vue::detect(&files) else {
        return Ok(None);
    };
    let state = ConfigState::load(&files);
    let patched = config::fix_issue(&state, &vue, &settings.config, key)
        .map_err(Error::from)?
        .unwrap_or_default();
    if patched.is_empty() {
        return Ok(None);
    }
    if state.exists {
        let backup = format!("{}.vetur.bak", state.name);
        if !project.exists(&backup).unwrap_or(false) {
            project.write_file(&backup, &state.text)?;
        }
    }
    project.write_file(state.name, &patched)?;
    if chinese {
        host::notify(
            NotificationLevel::Info,
            "Vue2",
            &format!("已修复 {} 中的一项配置。", state.name),
        );
    } else {
        host::notify(
            NotificationLevel::Info,
            "Vue2",
            &format!("Fixed one issue in {}.", state.name),
        );
    }
    Ok(Some(state.name.to_owned()))
}

/// Patches `.openidea/settings.toml` in place.
///
/// `[tools.vue-language-server] path` and `[languages.node] interpreter` are
/// written from the plugin settings; when those are empty they are left alone.
fn apply_settings_fix(
    project: &host::Project,
    settings: &Settings,
    chinese: bool,
) -> Result<Option<String>, Error> {
    let text = project
        .read_file(ide_settings::SETTINGS_PATH)
        .unwrap_or_default();
    let expected = settings.expected();
    if ide_settings::analyze(&text, &expected).is_empty() {
        return Ok(None);
    }
    let patched = ide_settings::patch(&text, &expected);
    if write_settings_file(project, &text, &patched)? {
        notify_settings_patched(chinese);
        Ok(Some(ide_settings::SETTINGS_PATH.to_owned()))
    } else {
        Ok(None)
    }
}

/// Writes `.openidea/settings.toml` with a one-time `.vetur.bak` backup.
/// Returns `true` when the file changed.
fn write_settings_file(project: &host::Project, old: &str, new: &str) -> Result<bool, Error> {
    if old == new {
        return Ok(false);
    }
    let backup = format!("{}.vetur.bak", ide_settings::SETTINGS_PATH);
    if !project.exists(&backup).unwrap_or(false) {
        project.write_file(&backup, old)?;
    }
    project.write_file(ide_settings::SETTINGS_PATH, new)?;
    Ok(true)
}

fn notify_settings_patched(chinese: bool) {
    let actions = vec![
        NotificationAction::new(
            if chinese {
                "打开设置文件"
            } else {
                "Open Settings File"
            },
            "open-settings-file",
        ),
        NotificationAction::new(
            if chinese {
                "复制 TOML 片段"
            } else {
                "Copy TOML Snippet"
            },
            "copy-settings-snippet",
        ),
    ];
    let body = if chinese {
        "已补充 .openidea/settings.toml（备份为 .openidea/settings.toml.vetur.bak）。重启语言服务器以生效。"
    } else {
        "Patched .openidea/settings.toml (backup: .openidea/settings.toml.vetur.bak). Restart the language server to apply."
    };
    let _ = host::notify_with_actions(NotificationLevel::Info, "Vue2", body, &actions);
}

/// Lets the user choose how `tools.vue-language-server.path` is set:
/// auto-resolve (default), a cross-platform managed path, a file picker, or a
/// manually typed executable path.
fn set_path_command(vetur: &mut Vetur, ctx: &Invocation) -> Result<Option<String>, Error> {
    let settings = Settings::load();
    let chinese = host::locale().starts_with("zh");
    let project =
        current_project(Some(ctx)).ok_or_else(|| Error::NotFound("no open project".into()))?;
    let root = project_root(&project);
    let text = project
        .read_file(ide_settings::SETTINGS_PATH)
        .unwrap_or_default();
    let current = ide_settings::TomlDoc::parse(&text).value("tools.vue-language-server", "path");
    let candidates = runtime::candidates(&settings.expected_version, &root);
    let mut items = vec![PickItem::new(
        "auto",
        if chinese {
            "自动解析（推荐，不写 path）"
        } else {
            "Auto-resolve (recommended, no path override)"
        },
    )];
    for (index, candidate) in candidates.iter().enumerate() {
        if let Some(path) = &candidate.path {
            let key = format!("candidate-{index}");
            let label = if candidate.primary {
                format!(
                    "{} · {}",
                    candidate.platform.label(chinese),
                    if chinese {
                        "当前系统默认"
                    } else {
                        "detected OS default"
                    }
                )
            } else {
                format!(
                    "{} · {}",
                    candidate.platform.label(chinese),
                    if chinese { "其他系统" } else { "other OS" }
                )
            };
            items.push(PickItem::new(&key, &label).description(path));
        }
    }
    items.push(
        PickItem::new(
            "browse",
            if chinese {
                "用文件选择器选择 vue-language-server 可执行文件…"
            } else {
                "Choose the vue-language-server executable with the file dialog…"
            },
        )
        .description(if chinese {
            "要选到可执行文件本身（不是目录）：Windows 为 vue-language-server.cmd，macOS/Linux 为 vue-language-server，位于 tools/vue-language-server-versions/<版本>/node_modules/.bin/ 下"
        } else {
            "Pick the executable file itself (not a folder): vue-language-server.cmd on Windows, vue-language-server on macOS/Linux, under tools/vue-language-server-versions/<version>/node_modules/.bin/"
        }),
    );
    items.push(
        PickItem::new(
            "input",
            if chinese {
                "手动输入可执行文件路径…"
            } else {
                "Type the executable file path…"
            },
        )
        .description(if chinese {
            "同样要填可执行文件，例如 ...\\.bin\\vue-language-server.cmd 或 .../.bin/vue-language-server"
        } else {
            "Also the executable file, e.g. ...\\.bin\\vue-language-server.cmd or .../.bin/vue-language-server"
        }),
    );
    let choice = host::pick(
        if chinese {
            "设置 Vue Language Server 可执行文件路径"
        } else {
            "Set the Vue Language Server executable path"
        },
        &items,
    )?;
    let chosen = match choice.as_deref() {
        None => return Ok(None),
        Some("auto") => None,
        Some("browse") => host::pick_file(
            if chinese {
                "选择 vue-language-server 可执行文件（不是目录）"
            } else {
                "Choose the vue-language-server executable (not a folder)"
            },
            &vue_language_server_dialog(),
        )?,
        Some("input") => host::input(
            if chinese {
                "请输入 vue-language-server 可执行文件路径（留空为自动解析）"
            } else {
                "Enter the vue-language-server executable path (leave empty for auto)"
            },
            current.as_deref(),
        )?,
        Some(key) if key.starts_with("candidate-") => {
            let index: usize = key
                .trim_start_matches("candidate-")
                .parse()
                .unwrap_or(usize::MAX);
            candidates.get(index).and_then(|c| c.path.clone())
        }
        _ => None,
    };
    let selected = chosen.as_deref().map(str::trim).filter(|p| !p.is_empty());
    apply_tool_path(vetur, ctx, &project, selected, chinese)
}

/// Writes `[tools.vue-language-server] path` (or removes it when `selected` is
/// `None`) and notifies the user.
fn apply_tool_path(
    vetur: &mut Vetur,
    ctx: &Invocation,
    project: &host::Project,
    selected: Option<&str>,
    chinese: bool,
) -> Result<Option<String>, Error> {
    let text = project
        .read_file(ide_settings::SETTINGS_PATH)
        .unwrap_or_default();
    let patched = ide_settings::set_tool_path(&text, selected);
    write_settings_file(project, &text, &patched).map_err(|err| write_error(err, chinese))?;

    let incompatible = selected.is_some_and(|path| !ide_settings::tool_path_ok(path));
    let settings = Settings::load();
    let configured = settings.configured_tool_path();
    let conflicts =
        configured.is_some_and(|c| selected.map(str::trim).filter(|v| !v.is_empty()) != Some(c));
    let mut body = if chinese {
        match selected {
            Some(path) if incompatible => format!(
                "已写入 [tools.vue-language-server] path = {path}，但该路径不是 Vue 2 兼容的 vue-language-server。"
            ),
            Some(path) => {
                format!("已写入 [tools.vue-language-server] path = {path}。重启语言服务器以生效。")
            }
            None => {
                "已移除 path 覆盖，OpenIDEA 将按 vueLanguageServerVersion 自动选择托管运行文件。"
                    .into()
            }
        }
    } else {
        match selected {
            Some(path) if incompatible => format!(
                "Set [tools.vue-language-server] path = {path}, but it is not a Vue 2 compatible vue-language-server."
            ),
            Some(path) => format!(
                "Set [tools.vue-language-server] path = {path}. Restart the language server to apply."
            ),
            None => "Removed the path override; OpenIDEA now resolves the managed runtime from vueLanguageServerVersion.".into(),
        }
    };
    if incompatible {
        body.push_str(if chinese {
            " 注意：要选到可执行文件本身（Windows 为 vue-language-server.cmd，macOS/Linux 为 vue-language-server）。"
        } else {
            " Note: pick the executable file itself (vue-language-server.cmd on Windows, vue-language-server on macOS/Linux)."
        });
    }
    if let Some(configured) = configured
        && conflicts
    {
        body.push_str(&if chinese {
            format!(
                " 注意：插件设置 vueLanguageServerExecutablePath = {configured}，与刚写入的值不同，诊断会继续提示不一致；请同步修改插件设置或清空该项。"
            )
        } else {
            format!(
                " Note: the plugin setting vueLanguageServerExecutablePath is {configured}, which differs from what was written, so the mismatch stays reported; update or clear that setting."
            )
        });
    }
    let level = if incompatible || conflicts {
        NotificationLevel::Warning
    } else {
        NotificationLevel::Info
    };
    let actions = vec![NotificationAction::new(
        if chinese {
            "打开设置文件"
        } else {
            "Open Settings File"
        },
        "open-settings-file",
    )];
    let _ = host::notify_with_actions(level, "Vue2", &body, &actions);
    let _ = vetur.refresh(Some(ctx));
    host::refresh_view(VIEW);
    Ok(Some(body))
}

/// Lets the user pick the Node interpreter with the OS file dialog (or type it)
/// and writes it into `.openidea/settings.toml` as `[languages.node] interpreter`.
fn set_node_interpreter_command(
    vetur: &mut Vetur,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let chinese = host::locale().starts_with("zh");
    let project =
        current_project(Some(ctx)).ok_or_else(|| Error::NotFound("no open project".into()))?;
    let text = project
        .read_file(ide_settings::SETTINGS_PATH)
        .unwrap_or_default();
    let current = ide_settings::TomlDoc::parse(&text).value("languages.node", "interpreter");
    let items = vec![
        PickItem::new(
            "browse",
            if chinese {
                "用文件选择器选择 node 可执行文件（推荐）"
            } else {
                "Choose the node executable with the file dialog (recommended)"
            },
        )
        .description(if chinese {
            "要选到可执行文件本身（不是安装目录）：Windows 为 node.exe，macOS/Linux 为 bin/node；Vue 2 适配 Node 14–18"
        } else {
            "Pick the executable file itself (not the install folder): node.exe on Windows, bin/node on macOS/Linux; Vue 2 targets Node 14–18"
        }),
        PickItem::new(
            "input",
            if chinese {
                "手动输入 node 可执行文件路径…"
            } else {
                "Type the node executable path…"
            },
        )
        .description(if chinese {
            "同样要填可执行文件，例如 C:\\Program Files\\nodejs\\node.exe 或 /usr/local/bin/node"
        } else {
            "Also the executable file, e.g. C:\\Program Files\\nodejs\\node.exe or /usr/local/bin/node"
        }),
        PickItem::new(
            "clear",
            if chinese {
                "清除（不写 interpreter，不检查）"
            } else {
                "Clear (do not set or check the interpreter)"
            },
        ),
    ];
    let choice = host::pick(
        if chinese {
            "设置 [languages.node] interpreter（Vue 2 适配 Node 14–18）"
        } else {
            "Set [languages.node] interpreter (Vue 2 targets Node 14–18)"
        },
        &items,
    )?;
    let chosen = match choice.as_deref() {
        None => return Ok(None),
        Some("browse") => host::pick_file(
            if chinese {
                "选择 node 可执行文件（不是目录；Windows 为 node.exe，macOS/Linux 为 node）"
            } else {
                "Choose the node executable (not a folder; node.exe on Windows, node on macOS/Linux)"
            },
            &node_dialog(),
        )?,
        Some("input") => host::input(
            if chinese {
                "请输入 node 可执行文件路径（留空则清除）"
            } else {
                "Enter the node executable path (empty clears it)"
            },
            current.as_deref(),
        )?,
        _ => None,
    };
    let selected = chosen.as_deref().map(str::trim).filter(|p| !p.is_empty());
    apply_node_interpreter(vetur, ctx, &project, selected, chinese)
}

/// Writes `[languages.node] interpreter` (or removes it when `selected` is
/// `None`) and notifies the user.
fn apply_node_interpreter(
    vetur: &mut Vetur,
    ctx: &Invocation,
    project: &host::Project,
    selected: Option<&str>,
    chinese: bool,
) -> Result<Option<String>, Error> {
    let text = project
        .read_file(ide_settings::SETTINGS_PATH)
        .unwrap_or_default();
    let patched = ide_settings::set_node_interpreter(&text, selected);
    write_settings_file(project, &text, &patched).map_err(|err| write_error(err, chinese))?;

    let not_executable = selected.is_some_and(|path| !runtime::looks_like_node(path));
    let settings = Settings::load();
    let configured = settings.configured_node_interpreter();
    let conflicts =
        configured.is_some_and(|c| selected.map(str::trim).filter(|v| !v.is_empty()) != Some(c));
    let mut body = if chinese {
        match selected {
            Some(path) => format!(
                "已写入 [languages.node] interpreter = {path}。Vue 2 适配 Node 14–18；重启语言服务器以生效。"
            ),
            None => "已清除 [languages.node] interpreter。".into(),
        }
    } else {
        match selected {
            Some(path) => format!(
                "Set [languages.node] interpreter = {path}. Vue 2 targets Node 14–18; restart the language server to apply."
            ),
            None => "Cleared [languages.node] interpreter.".into(),
        }
    };
    if not_executable {
        body.push_str(if chinese {
            " 注意：选中的不是 node 可执行文件（应为 Windows 的 node.exe 或 macOS/Linux 的 node）。"
        } else {
            " Note: the chosen file is not a node executable (expected node.exe on Windows, node on macOS/Linux)."
        });
    }
    if let Some(configured) = configured
        && conflicts
    {
        body.push_str(&if chinese {
            format!(
                " 注意：插件设置 nodeInterpreterPath = {configured}，与刚写入的值不同，诊断会继续提示不一致；请同步修改插件设置或清空该项。"
            )
        } else {
            format!(
                " Note: the plugin setting nodeInterpreterPath is {configured}, which differs from what was written, so the mismatch stays reported; update or clear that setting."
            )
        });
    }
    let level = if not_executable || conflicts {
        NotificationLevel::Warning
    } else {
        NotificationLevel::Info
    };
    let actions = vec![NotificationAction::new(
        if chinese {
            "打开设置文件"
        } else {
            "Open Settings File"
        },
        "open-settings-file",
    )];
    let _ = host::notify_with_actions(level, "Vue2", &body, &actions);
    let _ = vetur.refresh(Some(ctx));
    host::refresh_view(VIEW);
    Ok(Some(body))
}

/// The file dialog for picking a `vue-language-server` executable.
fn vue_language_server_dialog() -> FileDialog {
    FileDialog {
        save: false,
        name: None,
        filters: vec![FileFilter {
            name: "vue-language-server".into(),
            extensions: vec!["cmd".into(), "exe".into(), "sh".into(), "".into()],
        }],
    }
}

/// The file dialog for picking a `node` executable.
fn node_dialog() -> FileDialog {
    FileDialog {
        save: false,
        name: None,
        filters: vec![FileFilter {
            name: "node".into(),
            extensions: vec!["exe".into(), "".into()],
        }],
    }
}

/// Opens the OS file dialog directly and writes the chosen vue-language-server
/// path into `.openidea/settings.toml` (used by the settings page action).
fn browse_tool_path_command(vetur: &mut Vetur, ctx: &Invocation) -> Result<Option<String>, Error> {
    let chinese = host::locale().starts_with("zh");
    let project =
        current_project(Some(ctx)).ok_or_else(|| Error::NotFound("no open project".into()))?;
    let chosen = host::pick_file(
        if chinese {
            "选择 vue-language-server 可执行文件（不是目录）"
        } else {
            "Choose the vue-language-server executable (not a folder)"
        },
        &vue_language_server_dialog(),
    )?;
    let Some(path) = chosen else {
        return Ok(None);
    };
    let selected = path.trim();
    if selected.is_empty() {
        return Ok(None);
    }
    apply_tool_path(vetur, ctx, &project, Some(selected), chinese)
}

/// Opens the OS file dialog directly and writes the chosen node interpreter
/// into `.openidea/settings.toml` (used by the settings page action).
fn browse_node_interpreter_command(
    vetur: &mut Vetur,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let chinese = host::locale().starts_with("zh");
    let project =
        current_project(Some(ctx)).ok_or_else(|| Error::NotFound("no open project".into()))?;
    let chosen = host::pick_file(
        if chinese {
            "选择 node 可执行文件（不是目录；Windows 为 node.exe，macOS/Linux 为 node）"
        } else {
            "Choose the node executable (not a folder; node.exe on Windows, node on macOS/Linux)"
        },
        &node_dialog(),
    )?;
    let Some(path) = chosen else {
        return Ok(None);
    };
    let selected = path.trim();
    if selected.is_empty() {
        return Ok(None);
    }
    apply_node_interpreter(vetur, ctx, &project, Some(selected), chinese)
}

/// Turns a denied write into a message that names the permission to allow.
fn write_error(err: Error, chinese: bool) -> Error {
    match err {
        Error::Denied(cap) => Error::Invalid(if chinese {
            format!("写入配置需要 {cap} 权限；请在权限提示中允许后重试。")
        } else {
            format!(
                "Writing the config needs the {cap} permission; allow it in the prompt and retry."
            )
        }),
        other => other,
    }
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
        let settings = Settings::load();
        let chinese = host::locale().starts_with("zh");
        let project =
            || current_project(Some(ctx)).ok_or_else(|| Error::NotFound("no open project".into()));
        match id {
            "diagnose" => self.diagnose_command(ctx),
            "fix-jsconfig" => {
                let result = apply_fix(&project()?, &settings, true, chinese)
                    .map_err(|err| write_error(err, chinese))?;
                let _ = self.refresh(Some(ctx));
                host::refresh_view(VIEW);
                Ok(result)
            }
            "fix-issue" => {
                let key = arg.unwrap_or_default();
                let result = if key.starts_with("settings-") {
                    apply_settings_fix(&project()?, &settings, chinese)
                        .map_err(|err| write_error(err, chinese))?
                } else {
                    apply_single_issue(&project()?, &settings, key, chinese)
                        .map_err(|err| write_error(err, chinese))?
                };
                let _ = self.refresh(Some(ctx));
                host::refresh_view(VIEW);
                Ok(result)
            }
            "fix-settings" => {
                let result = apply_settings_fix(&project()?, &settings, chinese)
                    .map_err(|err| write_error(err, chinese))?;
                let _ = self.refresh(Some(ctx));
                host::refresh_view(VIEW);
                Ok(result)
            }
            "fix-all" => {
                let p = project()?;
                let mut done = Vec::new();
                if vue::detect(&HostFiles { project: &p }).is_some()
                    && let Some(name) = apply_fix(&p, &settings, false, chinese)
                        .map_err(|err| write_error(err, chinese))?
                {
                    done.push(name);
                }
                if let Some(name) = apply_settings_fix(&p, &settings, chinese)
                    .map_err(|err| write_error(err, chinese))?
                {
                    done.push(name);
                }
                let body = if done.is_empty() {
                    if chinese {
                        "Vue 2 配置已是最新，无需修复。".into()
                    } else {
                        "Vue 2 configuration is already up to date.".into()
                    }
                } else if chinese {
                    format!("已修复：{}。重启语言服务器以生效。", done.join("、"))
                } else {
                    format!(
                        "Patched: {}. Restart the language server to apply.",
                        done.join(", ")
                    )
                };
                host::notify(NotificationLevel::Info, "Vue2", &body);
                let _ = self.refresh(Some(ctx));
                host::refresh_view(VIEW);
                Ok(Some(body))
            }
            "copy-settings-snippet" => {
                let snippet = ide_settings::snippet(&settings.expected());
                let _ = host::copy_to_clipboard(&snippet);
                let actions = vec![NotificationAction::new(
                    if chinese {
                        "一键补充到项目设置"
                    } else {
                        "Patch Project Settings"
                    },
                    "fix-settings",
                )];
                let body = if chinese {
                    format!(
                        "已复制 .openidea/settings.toml 推荐片段（Vue Language Server {}）。",
                        settings.expected_version
                    )
                } else {
                    format!(
                        "Copied the recommended .openidea/settings.toml snippet (Vue Language Server {}).",
                        settings.expected_version
                    )
                };
                let _ = host::notify_with_actions(NotificationLevel::Info, "Vue2", &body, &actions);
                Ok(Some(snippet))
            }
            "fix-version" => self.fix_version_command(ctx),
            "set-vue-language-server-path" => set_path_command(self, ctx),
            "set-node-interpreter-path" => set_node_interpreter_command(self, ctx),
            "browse-vue-language-server-path" => browse_tool_path_command(self, ctx),
            "browse-node-interpreter-path" => browse_node_interpreter_command(self, ctx),
            "open-permissions" => {
                host::open_permissions()?;
                Ok(None)
            }
            "open-config" => {
                let name = arg.unwrap_or("jsconfig.json");
                let p = project()?;
                let root = p.root()?;
                host::open_editor(&format!("{root}/{name}"), None)?;
                Ok(None)
            }
            "open-settings-file" => {
                let p = project()?;
                let root = p.root()?;
                host::open_editor(&format!("{root}/{}", ide_settings::SETTINGS_PATH), None)?;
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

impl Views for Vetur {
    fn render(
        &mut self,
        _view: &str,
        _viewport: Option<Viewport>,
        ctx: &Invocation,
    ) -> Result<View, Error> {
        self.refresh(Some(ctx))?;
        let settings = Settings::load();
        let zh = self.chinese;
        let sidebar = if !self.is_vue2 {
            view::Sidebar {
                chinese: zh,
                vue2: false,
                overview_title: String::new(),
                overview_detail: String::new(),
                about: String::new(),
                notes: Vec::new(),
                config_name: "jsconfig.json".into(),
                config_ready: true,
                config_issues: Vec::new(),
                settings_ready: true,
                settings_lines: Vec::new(),
                settings_issues: Vec::new(),
                vls_path: None,
                vls_ok: true,
                node_path: None,
                node_ok: true,
                managed_default: None,
            }
        } else {
            let p = current_project(Some(ctx));
            let files = p.as_ref().map(|p| HostFiles { project: p });
            let ide_text = files
                .as_ref()
                .and_then(|f| f.read(ide_settings::SETTINGS_PATH))
                .unwrap_or_default();
            let config = files.as_ref().map(|f| ConfigState::load(f));
            let ide_issues = ide_settings::analyze(&ide_text, &settings.expected());
            let vue_spec = files
                .as_ref()
                .and_then(|f| vue::detect(f))
                .map(|v| {
                    format!(
                        "{} → {}",
                        v.vue_spec,
                        v.vue_version.unwrap_or_else(|| "?".into())
                    )
                })
                .unwrap_or_default();
            let config_diagnostics: Vec<&Diagnostic> = self
                .diagnostics
                .iter()
                .filter(|d| {
                    !d.key.starts_with("settings-")
                        && !d.key.starts_with("vue-ls-")
                        && d.key != "vue-2-6"
                })
                .collect();
            let config_name = config.as_ref().map_or("jsconfig.json", |c| c.name);
            let config_ready = config_issues_empty(&config_diagnostics);
            let notes: Vec<view::Issue> = self
                .diagnostics
                .iter()
                .filter(|d| d.key.starts_with("vue-ls-") || d.key == "vue-2-6")
                .map(issue_from_diagnostic)
                .collect();
            let root = p.as_ref().map(project_root).unwrap_or_default();
            let managed = settings.managed_path(&root);
            let doc = ide_settings::TomlDoc::parse(&ide_text);
            let vls_path = doc.value("tools.vue-language-server", "path");
            let node_path = doc.value("languages.node", "interpreter");
            let mut settings_lines: Vec<view::StatusLine> = Vec::new();
            for (section, key, expected) in [
                (
                    "toolDownloads",
                    "vueLanguageServerVersion",
                    settings.expected_version.as_str(),
                ),
                ("languageServers.vtsls", "enabled", "true"),
            ] {
                let text = ide_settings::status_line(&ide_text, section, key, expected);
                let ok = text.starts_with('✓');
                settings_lines.push(view::StatusLine { text, ok });
            }
            view::Sidebar {
                chinese: zh,
                vue2: true,
                overview_title: if zh {
                    format!("当前项目 · vue {vue_spec}")
                } else {
                    format!("Current project · vue {vue_spec}")
                },
                overview_detail: if zh {
                    "高亮、补全与跳转由 vtsls + vue-language-server 提供；本插件负责配置适配。"
                        .into()
                } else {
                    "Highlighting and navigation come from vtsls + vue-language-server; this plugin adapts the configuration.".into()
                },
                about: if zh {
                    "Vue2插件不实现语法高亮，主要负责配置适配：检查 jsconfig.json / tsconfig.json 的 vueCompilerOptions 与编译选项；.openidea/settings.toml 的 Vue Language Server 版本、vtsls 启用项，以及下方「路径设置」里的可执行文件路径。支持跳转：由于相关 LSP 衔接工作存在问题，方法跳转可能不被支持，插件提供一定程度的跳转支持（可在插件设置 templateNavigation 关闭）；省略扩展名的 import 跳转可在插件设置 importNavigation 开启（默认关闭）。Vue 2 适配 Node 14–18。".into()
                } else {
                    "Vue2 does not implement highlighting; it mainly adapts the configuration: jsconfig.json / tsconfig.json (vueCompilerOptions and compiler options), .openidea/settings.toml (Vue Language Server version, vtsls enabled) and the executable paths below. Navigation support: because the related LSP integration can have issues, method go-to-definition may not be supported; the plugin provides a degree of navigation support (turn it off with the templateNavigation setting). Extension-less import navigation is a separate setting, importNavigation (off by default). Vue 2 targets Node 14–18.".into()
                },
                notes,
                config_name: config_name.to_owned(),
                config_ready,
                config_issues: config_diagnostics
                    .iter()
                    .map(|d| issue_from_diagnostic(d))
                    .collect(),
                settings_ready: ide_issues.is_empty(),
                settings_lines,
                settings_issues: ide_issues
                    .iter()
                    .map(|issue| {
                        let (title, detail) = issue.describe(zh);
                        view::Issue {
                            key: issue.key().into(),
                            title,
                            detail,
                            severity: if issue.is_error() { "error" } else { "warning" },
                            fixable: true,
                        }
                    })
                    .collect(),
                vls_path: vls_path.clone(),
                vls_ok: vls_path.as_deref().is_some_and(ide_settings::tool_path_ok),
                node_path: node_path.clone(),
                node_ok: node_path.as_deref().is_some_and(runtime::looks_like_node),
                managed_default: managed,
            }
        };
        let html = view::page(&sidebar);
        let status = if self.is_vue2 {
            let (errors, warnings) = diagnostics::counts(&self.diagnostics);
            format!("Vue 2 · {errors} errors · {warnings} warnings")
        } else {
            "Vue 2 not detected".into()
        };
        let enabled = self.is_vue2;
        Ok(View::new(Body::Html(html))
            .button(
                Button::new("diagnose", "Refresh")
                    .icon("refresh")
                    .enabled(enabled),
            )
            .button(
                Button::new("fix-jsconfig", "Fix jsconfig")
                    .icon("edit")
                    .enabled(enabled),
            )
            .button(
                Button::new("fix-settings", "Fix Settings")
                    .icon("sliders")
                    .enabled(enabled),
            )
            .button(
                Button::new("fix-all", "Fix All")
                    .icon("bulb-fix")
                    .enabled(enabled),
            )
            .button(
                Button::new("copy-settings-snippet", "Copy TOML")
                    .icon("copy")
                    .enabled(enabled),
            )
            .status(&status))
    }

    fn handle(&mut self, _view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        match event {
            ViewEvent::Button(id) => {
                self.run_command(&id, ctx, None)?;
            }
            ViewEvent::Message(text) => {
                handle_view_message(self, &text, ctx)?;
            }
            _ => return Ok(()),
        }
        host::refresh_view(VIEW);
        Ok(())
    }
}

fn issue_from_diagnostic(diagnostic: &Diagnostic) -> view::Issue {
    view::Issue {
        key: diagnostic.key.clone(),
        title: diagnostic.title.clone(),
        detail: diagnostic.detail.clone(),
        severity: match diagnostic.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        },
        fixable: diagnostic.action.is_some(),
    }
}

/// Commands the HTML page may run (`{op: "command", id: …}`).
const PAGE_COMMANDS: &[&str] = &[
    "fix-all",
    "fix-jsconfig",
    "fix-settings",
    "copy-settings-snippet",
    "open-settings",
    "diagnose",
];

/// Handles a message posted by the side bar page.
fn handle_view_message(vetur: &mut Vetur, text: &str, ctx: &Invocation) -> Result<(), Error> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return Ok(());
    };
    let field = |name: &str| value.get(name).and_then(serde_json::Value::as_str);
    match field("op") {
        Some("command") => {
            if let Some(id) = field("id")
                && PAGE_COMMANDS.contains(&id)
            {
                let _ = vetur.run_command(id, ctx, None)?;
            }
        }
        Some("fix-issue") => {
            if let Some(key) = field("key") {
                if key.starts_with("vue-ls-") {
                    let _ = vetur.run_command("fix-version", ctx, None)?;
                } else {
                    let _ = vetur.run_command("fix-issue", ctx, Some(key))?;
                }
            }
        }
        Some("browse") => {
            let id = match field("which") {
                Some("vls") => "browse-vue-language-server-path",
                Some("node") => "browse-node-interpreter-path",
                _ => return Ok(()),
            };
            let _ = vetur.run_command(id, ctx, None)?;
        }
        Some("set-path") => {
            let which = field("which").unwrap_or_default();
            let value = field("value").unwrap_or_default();
            let selected = Some(str::trim(value)).filter(|v| !v.is_empty());
            let chinese = host::locale().starts_with("zh");
            let project = current_project(Some(ctx))
                .ok_or_else(|| Error::NotFound("no open project".into()))?;
            match which {
                "vls" => {
                    let _ = apply_tool_path(vetur, ctx, &project, selected, chinese)?;
                }
                "node" => {
                    let _ = apply_node_interpreter(vetur, ctx, &project, selected, chinese)?;
                }
                _ => {}
            }
        }
        _ => {}
    }
    Ok(())
}
fn config_issues_empty(issues: &[&Diagnostic]) -> bool {
    issues.is_empty()
}

register_plugin!(Vetur, providers, diagnostics, views);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    /// The capabilities the plugin declares; `project.write` is optional and granted here.
    const GRANTED: &[&str] = &["project.read", "project.write", "events", "clipboard"];

    fn healthy_settings() -> String {
        ide_settings::snippet(&ide_settings::Expected::new(
            ide_settings::DEFAULT_VUE_LS_VERSION,
        ))
    }

    #[test]
    fn diagnose_fixes_jsconfig_for_vue_two_project() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file(
            "package.json",
            r#"{"dependencies": {"vue": "^2.7.16", "@vue/cli-service": "^5.0.0"}}"#,
        );
        host.add_file("vue.config.js", "module.exports = {};");
        host.add_file("jsconfig.json", "{\n  // keep this comment\n  \"compilerOptions\": {\n    \"allowJs\": true,\n  },\n  \"include\": [\"src/**/*\"],\n}");
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let report = plugin
            .run_command("diagnose", &invocation, None)
            .unwrap()
            .unwrap();
        assert!(report.contains("^2.7.16"));
        assert!(report.contains("jsconfig.json"));
        assert!(report.contains(".openidea/settings.toml"));
        assert_eq!(host.revealed_views(), vec![VIEW.to_owned()]);
        assert!(plugin.is_vue2);
        assert!(
            plugin
                .diagnostics
                .iter()
                .any(|d| d.key == "strict-function-types")
        );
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
    fn fix_settings_patches_all_required_sections() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(
            ide_settings::SETTINGS_PATH,
            "# keep\n[toolDownloads]\nvueLanguageServerVersion = \"latest\"\n",
        );
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .run_command("fix-settings", &invocation, None)
            .unwrap();
        let patched = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(patched.contains("# keep"));
        assert!(
            ide_settings::analyze(
                &patched,
                &ide_settings::Expected::new(ide_settings::DEFAULT_VUE_LS_VERSION)
            )
            .is_empty(),
            "{patched}"
        );
        assert!(
            host::invoking_project()
                .unwrap()
                .read_file(".openidea/settings.toml.vetur.bak")
                .is_ok()
        );
    }

    #[test]
    fn fix_settings_removes_an_invalid_tool_path() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(
            ide_settings::SETTINGS_PATH,
            "[toolDownloads]\nvueLanguageServerVersion = \"3.0.11\"\n\n[languageServers.vtsls]\nenabled = true\n\n[tools.vue-language-server]\npath = \"C:/tools/vue-language-server-versions/3.2.0/node_modules/.bin/vue-language-server.cmd\"\n",
        );
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .run_command("fix-settings", &invocation, None)
            .unwrap();
        let patched = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(
            !patched.contains("[tools.vue-language-server]"),
            "the invalid path is removed: {patched}"
        );
        assert!(
            ide_settings::analyze(
                &patched,
                &ide_settings::Expected::new(ide_settings::DEFAULT_VUE_LS_VERSION)
            )
            .is_empty(),
            "{patched}"
        );
    }
    #[test]
    fn fix_settings_keeps_a_valid_tool_path() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(
            ide_settings::SETTINGS_PATH,
            "[toolDownloads]\nvueLanguageServerVersion = \"3.0.11\"\n\n[languageServers.vtsls]\nenabled = true\n\n[tools.vue-language-server]\npath = \"C:/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd\"\n",
        );
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .run_command("fix-settings", &invocation, None)
            .unwrap();
        let patched = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(
            patched.contains("vue-language-server-versions/3.0.11"),
            "a valid path is untouched: {patched}"
        );
    }
    #[test]
    fn fix_all_repairs_config_and_project_settings() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.6.14"}}"#);
        host.add_file(
            "jsconfig.json",
            r#"{"compilerOptions": {"strict": true}, "include": ["src/**/*"]}"#,
        );
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin.run_command("fix-all", &invocation, None).unwrap();
        let project = host::invoking_project().unwrap();
        let config = project.read_file("jsconfig.json").unwrap();
        let settings = project.read_file(ide_settings::SETTINGS_PATH).unwrap();
        assert_eq!(
            jsonc::parse_object(&config)
                .unwrap()
                .member("vueCompilerOptions")
                .unwrap()
                .value
                .value,
            serde_json::json!({"target": 2}),
            "{config}"
        );
        assert!(
            ide_settings::analyze(
                &settings,
                &ide_settings::Expected::new(ide_settings::DEFAULT_VUE_LS_VERSION)
            )
            .is_empty()
        );
    }

    #[test]
    fn copy_settings_snippet_uses_toml() {
        let host = MockHost::install().with_capabilities(GRANTED);
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let snippet = plugin
            .run_command("copy-settings-snippet", &invocation, None)
            .unwrap()
            .unwrap();
        assert!(snippet.contains("[toolDownloads]"));
        assert!(snippet.contains("vueLanguageServerVersion = \"3.0.11\""));
        assert_eq!(host.clipboard().as_deref(), Some(snippet.as_str()));
    }

    #[test]
    fn a_denied_write_names_the_permission() {
        let host = MockHost::install().with_capabilities(&["project.read", "events"]);
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file("jsconfig.json", r#"{"compilerOptions": {}}"#);
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let err = plugin
            .run_command("fix-jsconfig", &invocation, None)
            .unwrap_err();
        assert!(
            matches!(&err, Error::Invalid(message) if message.contains("project.write")),
            "{err:?}"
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
            out,
            Some(ide_settings::snippet(&ide_settings::Expected::new(
                ide_settings::DEFAULT_VUE_LS_VERSION
            )))
        );
        assert_eq!(host.clipboard(), out);
    }

    #[test]
    fn render_shows_the_sections_and_path_inputs() {
        let host = MockHost::install();
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file("vue.config.js", "module.exports = {};");
        host.add_file("jsconfig.json", r#"{"compilerOptions": {}}"#);
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let view = plugin.render(VIEW, None, &invocation).unwrap();
        assert_eq!(view.toolbar.len(), 5);
        assert!(
            !view
                .toolbar
                .iter()
                .any(|b| b.id == "set-vue-language-server-path"),
            "the path picker lives in the page, not the toolbar"
        );
        let Body::Html(html) = view.body else {
            panic!("expected an html body")
        };
        for heading in ["Info", "Configuration", "Executable paths", "Actions"] {
            assert!(html.contains(&format!("<h3>{heading}</h3>")), "{heading}");
        }
        assert!(html.contains("data-issue=\"strict-function-types\""));
        assert!(html.contains("data-issue=\"settings-vue-version\""));
        for cmd in [
            "fix-all",
            "fix-jsconfig",
            "fix-settings",
            "copy-settings-snippet",
            "open-settings",
        ] {
            assert!(html.contains(&format!("data-cmd=\"{cmd}\"")), "{cmd}");
        }
        assert!(html.contains("data-browse=\"vls\""));
        assert!(html.contains("data-browse=\"node\""));
        assert!(html.contains("openidea.postMessage"));
    }
    #[test]
    fn non_vue_two_project_disables_the_toolbar_and_has_no_stack_hint() {
        let host = MockHost::install();
        host.add_file(
            "package.json",
            r#"{"dependencies": {"spring-boot": "3.0.0"}}"#,
        );
        host.add_file("vue.config.js", "module.exports = {};");
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let view = plugin.render(VIEW, None, &invocation).unwrap();
        assert!(!plugin.is_vue2);
        assert!(
            view.toolbar.iter().all(|b| !b.enabled),
            "every button is disabled for a non-Vue-2 project: {:?}",
            view.toolbar
        );
        let Body::Html(html) = view.body else {
            panic!("expected an html body")
        };
        assert!(html.contains("Not a Vue 2 project"), "{html}");
        assert!(!html.contains("<h3>Configuration</h3>"), "{html}");
        assert!(!html.contains("data-cmd=\""), "{html}");
    }
    #[test]
    fn vue_two_project_enables_the_toolbar() {
        let host = MockHost::install();
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file("vue.config.js", "module.exports = {};");
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let view = plugin.render(VIEW, None, &invocation).unwrap();
        assert!(view.toolbar.iter().all(|b| b.enabled), "{:?}", view.toolbar);
    }

    #[test]
    fn a_page_command_message_runs_its_command() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(
            "jsconfig.json",
            r#"{"compilerOptions": {}, "include": ["src/**/*"]}"#,
        );
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .handle(
                VIEW,
                ViewEvent::Message(r#"{"op":"command","id":"fix-jsconfig"}"#.into()),
                &invocation,
            )
            .unwrap();
        let patched = host::invoking_project()
            .unwrap()
            .read_file("jsconfig.json")
            .unwrap();
        assert!(patched.contains("strictFunctionTypes"), "{patched}");
    }

    #[test]
    fn a_page_set_path_message_writes_the_path_and_echoes_it() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file("vue.config.js", "module.exports = {};");
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let picked = "C:/Program Files/nodejs/node.exe";
        plugin
            .handle(
                VIEW,
                ViewEvent::Message(format!(
                    r#"{{"op":"set-path","which":"node","value":"{picked}"}}"#
                )),
                &invocation,
            )
            .unwrap();
        let settings = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(
            settings.contains(&format!(r#"interpreter = "{picked}""#)),
            "{settings}"
        );
        // The re-rendered page carries the value in the input (echo).
        let view = plugin.render(VIEW, None, &invocation).unwrap();
        let Body::Html(html) = view.body else {
            panic!("expected an html body")
        };
        assert!(html.contains(&format!(r#"value="{picked}""#)), "{html}");
    }

    #[test]
    fn a_page_browse_message_opens_the_file_dialog() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file("vue.config.js", "module.exports = {};");
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        host.answer_next_prompt(Some(&["C:/tools/vue-language-server.cmd"]));
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .handle(
                VIEW,
                ViewEvent::Message(r#"{"op":"browse","which":"vls"}"#.into()),
                &invocation,
            )
            .unwrap();
        let settings = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(settings.contains("vue-language-server.cmd"), "{settings}");
        let view = plugin.render(VIEW, None, &invocation).unwrap();
        let Body::Html(html) = view.body else {
            panic!("expected an html body")
        };
        assert!(
            html.contains(r#"value="C:/tools/vue-language-server.cmd""#),
            "{html}"
        );
    }
    #[test]
    fn a_page_fix_issue_message_fixes_only_that_issue() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(
            "jsconfig.json",
            r#"{"compilerOptions": {}, "include": ["src/**/*"]}"#,
        );
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .handle(
                VIEW,
                ViewEvent::Message(r#"{"op":"fix-issue","key":"settings-vtsls"}"#.into()),
                &invocation,
            )
            .unwrap();
        let patched = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(patched.contains("[languageServers.vtsls]\nenabled = true"));
        assert!(
            !host::invoking_project()
                .unwrap()
                .read_file("jsconfig.json")
                .unwrap()
                .contains("strictFunctionTypes")
        );
    }
    #[test]
    fn set_path_command_writes_cross_platform_managed_candidate() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("C:/Users/jackH/Work/Vetur"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        host.answer_next_prompt(Some(&["candidate-0"]));
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .run_command("set-vue-language-server-path", &invocation, None)
            .unwrap();
        let settings = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(settings.contains(
            "path = \"C:/Users/jackH/AppData/Local/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd\""
        ), "{settings}");
        assert!(
            ide_settings::analyze(
                &settings,
                &ide_settings::Expected::new(ide_settings::DEFAULT_VUE_LS_VERSION)
            )
            .is_empty(),
            "{settings}"
        );
    }

    #[test]
    fn browse_vue_language_server_command_writes_the_picked_file() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        host.answer_next_prompt(Some(&["C:/tools/vue-language-server.cmd"]));
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .run_command("browse-vue-language-server-path", &invocation, None)
            .unwrap();
        let settings = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(
            settings.contains(r#"path = "C:/tools/vue-language-server.cmd""#),
            "{settings}"
        );
    }

    #[test]
    fn browse_node_interpreter_command_writes_the_picked_file() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        host.answer_next_prompt(Some(&["C:/node-v16/node.exe"]));
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .run_command("browse-node-interpreter-path", &invocation, None)
            .unwrap();
        let settings = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(
            settings.contains(r#"interpreter = "C:/node-v16/node.exe""#),
            "{settings}"
        );
        assert!(settings.contains(r#"packageManager = "npm""#), "{settings}");
    }

    #[test]
    fn set_node_interpreter_command_uses_the_file_dialog() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("C:/Users/jackH/Work/Vetur"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        host.answer_next_prompt(Some(&["browse"]));
        host.answer_next_prompt(Some(&["C:/node-v16/node.exe"]));
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .run_command("set-node-interpreter-path", &invocation, None)
            .unwrap();
        let settings = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(
            settings.contains(r#"interpreter = "C:/node-v16/node.exe""#),
            "{settings}"
        );
        assert!(settings.contains(r#"packageManager = "npm""#), "{settings}");
        assert!(settings.contains(r#"runtime = "node""#), "{settings}");
    }

    #[test]
    fn set_node_interpreter_command_warns_for_a_non_executable() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(ide_settings::SETTINGS_PATH, &healthy_settings());
        host.answer_next_prompt(Some(&["browse"]));
        host.answer_next_prompt(Some(&["/usr/local/bin/npm"]));
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let out = plugin
            .run_command("set-node-interpreter-path", &invocation, None)
            .unwrap()
            .unwrap();
        assert!(out.contains("not a node executable"), "{out}");
    }

    #[test]
    fn set_path_command_auto_clears_incompatible_override() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/Users/jackH/Work/Vetur"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        let existing = ide_settings::upsert(
            &healthy_settings(),
            "tools.vue-language-server",
            "path",
            "\"C:/tools/vue-language-server-versions/3.2.0/node_modules/.bin/vue-language-server.cmd\"",
        );
        host.add_file(ide_settings::SETTINGS_PATH, &existing);
        host.answer_next_prompt(Some(&["auto"]));
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .run_command("set-vue-language-server-path", &invocation, None)
            .unwrap();
        let settings = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(
            !settings
                .lines()
                .any(|line| line.trim() == "[tools.vue-language-server]"),
            "{settings}"
        );
        assert!(
            ide_settings::analyze(
                &settings,
                &ide_settings::Expected::new(ide_settings::DEFAULT_VUE_LS_VERSION)
            )
            .is_empty(),
            "{settings}"
        );
    }

    #[test]
    fn manifest_gates_the_view_and_commands_on_the_vue_workspace_markers() {
        let manifest = include_str!("../plugin.toml");
        let expected = format!("when = \"{WORKSPACE_WHEN}\"");
        let gated = manifest
            .lines()
            .filter(|line| line.trim() == expected.as_str())
            .count();
        assert_eq!(
            gated, 17,
            "the view and all 16 commands share the activation when clause"
        );
        for removed in [
            "on-language:vue",
            "on-event:file-saved",
            "on-event:files-changed",
        ] {
            assert!(
                !manifest.contains(removed),
                "{removed} would activate the plugin outside the workspace markers"
            );
        }
        assert!(manifest.contains("\"on-view:vetur\""));
    }

    #[test]
    fn vue_workspace_markers_decide_whether_the_plugin_activates() {
        for marker in WORKSPACE_MARKERS {
            assert!(
                WORKSPACE_WHEN.contains(&format!("workspaceContains:{marker}")),
                "{marker} is in the runtime gate but not in WORKSPACE_WHEN"
            );
        }

        let host = MockHost::install();
        host.set_project_root(Some("/project"));
        let invocation = host.invocation();
        let mut plugin = Vetur::default();

        // A Java-like project without the Vue markers stays inactive.
        host.add_file("pom.xml", "<project/>");
        plugin.render(VIEW, None, &invocation).unwrap();
        assert!(!plugin.is_vue2);
        assert!(plugin.diagnostics.is_empty());

        // A plain JS project with only package.json is not enough either.
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        plugin.render(VIEW, None, &invocation).unwrap();
        assert!(!plugin.is_vue2);

        // Any single Vue marker turns the plugin on.
        for marker in WORKSPACE_MARKERS {
            let host = MockHost::install();
            host.set_project_root(Some("/marker"));
            host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
            host.add_file(
                marker,
                match *marker {
                    "src/App.vue" => "<template><div/></template>",
                    "jsconfig.json" => r#"{"compilerOptions": {}}"#,
                    _ => "module.exports = {};",
                },
            );
            let invocation = host.invocation();
            let mut plugin = Vetur::default();
            plugin.render(VIEW, None, &invocation).unwrap();
            assert!(plugin.is_vue2, "marker {marker} should activate the plugin");
        }

        // A Vue CLI project without vue.config.js (but with src/App.vue and a
        // jsconfig.json) still reports config diagnostics.
        let cli = MockHost::install();
        cli.set_project_root(Some("/cli"));
        cli.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        cli.add_file("src/App.vue", "<template><div/></template>");
        cli.add_file("jsconfig.json", r#"{"compilerOptions": {}}"#);
        let cli_invocation = cli.invocation();
        let mut cli_plugin = Vetur::default();
        cli_plugin.render(VIEW, None, &cli_invocation).unwrap();
        assert!(cli_plugin.is_vue2);
        assert!(
            cli_plugin
                .diagnostics
                .iter()
                .any(|d| d.key == "strict-function-types")
        );
    }
}
