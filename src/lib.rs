//! Vue2 adapts OpenIDEA's `vtsls` + `vue-language-server` configuration for Vue 2.
//!
//! All language features (highlighting, completion, navigation) come from the IDE's
//! language servers. This plugin diagnoses and repairs everything they read:
//! `jsconfig.json` / `tsconfig.json` and `.openidea/settings.toml`.

mod config;
mod diagnostics;
mod editor;
mod ide_settings;
mod jsonc;
mod runtime;
mod server;
mod vue;
mod vue_nav;

use config::{ConfigSettings, ConfigState};
use diagnostics::{Action, Diagnostic, Severity};
use openidea_plugin::views::{Body, Button, TreeItem, View, ViewEvent, Viewport, Views};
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
                    "    {} [插件设置 nodeInterpreterPath：{}]",
                    ide_settings::status_line(
                        &ide_text,
                        "languages.node",
                        "interpreter",
                        &interpreter
                    ),
                    settings
                        .configured_node_interpreter()
                        .unwrap_or("未设置，不检查")
                )),
                None => lines.push(format!(
                    "    · [languages.node] interpreter 未设置（插件设置 nodeInterpreterPath：{}）",
                    settings
                        .configured_node_interpreter()
                        .unwrap_or("未设置，不检查")
                )),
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
            match ide_settings::TomlDoc::parse(&ide_text).value("languages.node", "interpreter")
            {
                Some(interpreter) => lines.push(format!(
                    "    {} [plugin setting nodeInterpreterPath: {}]",
                    ide_settings::status_line(
                        &ide_text,
                        "languages.node",
                        "interpreter",
                        &interpreter
                    ),
                    settings
                        .configured_node_interpreter()
                        .unwrap_or("unset, not checked")
                )),
                None => lines.push(format!(
                    "    . [languages.node] interpreter not set (plugin setting nodeInterpreterPath: {})",
                    settings
                        .configured_node_interpreter()
                        .unwrap_or("unset, not checked")
                )),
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
            &FileDialog {
                save: false,
                name: None,
                filters: vec![FileFilter {
                    name: "vue-language-server".into(),
                    extensions: vec!["cmd".into(), "exe".into(), "sh".into(), "".into()],
                }],
            },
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
    let mut patched = match selected {
        Some(path) => ide_settings::upsert(
            &text,
            "tools.vue-language-server",
            "path",
            &ide_settings::toml_string(path),
        ),
        None => ide_settings::remove_entry(&text, "tools.vue-language-server", "path"),
    };
    let expected = ide_settings::Expected {
        tool_path: selected,
        ..settings.expected()
    };
    patched = ide_settings::patch(&patched, &expected);
    write_settings_file(&project, &text, &patched).map_err(|err| write_error(err, chinese))?;

    let incompatible = selected.is_some_and(|path| !ide_settings::tool_path_ok(path));
    let not_executable =
        selected.is_some_and(|path| !runtime::looks_like_vue_language_server(path));
    let configured = settings.configured_tool_path();
    let conflicts = configured.is_some_and(|c| selected != Some(c));
    let mut body = if chinese {
        match selected {
            Some(path) if incompatible => format!(
                "已写入 [tools.vue-language-server] path = {path}，但该路径未指向 3.0.x，可能被诊断标记为不兼容。"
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
                "Set [tools.vue-language-server] path = {path}, but it does not appear to target 3.0.x and may be flagged as incompatible."
            ),
            Some(path) => format!("Set [tools.vue-language-server] path = {path}. Restart the language server to apply."),
            None => "Removed the path override; OpenIDEA now resolves the managed runtime from vueLanguageServerVersion.".into(),
        }
    };
    if not_executable {
        body.push_str(if chinese {
            " 注意：选中的不是 vue-language-server 可执行文件（应为 Windows 的 vue-language-server.cmd 或 macOS/Linux 的 vue-language-server）。"
        } else {
            " Note: the chosen file is not a vue-language-server executable (expected vue-language-server.cmd on Windows, vue-language-server on macOS/Linux)."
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
    let level = if incompatible || not_executable || conflicts {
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
    let settings = Settings::load();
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
            &FileDialog {
                save: false,
                name: None,
                filters: vec![FileFilter {
                    name: "node".into(),
                    extensions: vec!["exe".into(), "".into()],
                }],
            },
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
    let expected = ide_settings::Expected {
        node_interpreter: selected,
        ..settings.expected()
    };
    // `patch` writes the interpreter and the packageManager/runtime defaults;
    // clearing removes the key and leaves the rest of the section alone.
    let patched = match selected {
        Some(_) => ide_settings::patch(&text, &expected),
        None => {
            let cleared = ide_settings::remove_entry(&text, "languages.node", "interpreter");
            ide_settings::patch(&cleared, &expected)
        }
    };
    write_settings_file(&project, &text, &patched).map_err(|err| write_error(err, chinese))?;

    let configured = settings.configured_node_interpreter();
    let conflicts = configured.is_some_and(|c| selected != Some(c));
    let not_executable = selected.is_some_and(|path| !runtime::looks_like_node(path));
    let mut body = if chinese {
        match selected {
            Some(path) => format!(
                "已写入 [languages.node] interpreter = {path}。Vue 2 适配 Node 14–18；重启语言服务器以生效。"
            ),
            None => "已清除 [languages.node] interpreter，插件不再检查该项。".into(),
        }
    } else {
        match selected {
            Some(path) => format!(
                "Set [languages.node] interpreter = {path}. Vue 2 targets Node 14–18; restart the language server to apply."
            ),
            None => "Cleared [languages.node] interpreter; the plugin no longer checks it.".into(),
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
    let level = if conflicts || not_executable {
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
        let settings = Settings::load();
        let mut items = Vec::new();
        if !self.is_vue2 {
            items.push(
                TreeItem::new(
                    "not-vue2",
                    if self.chinese {
                        "当前项目不是 Vue 2 项目"
                    } else {
                        "Not a Vue 2 project"
                    },
                )
                .detail(if self.chinese {
                    "未检测到 vue@2 依赖；高亮与跳转由 OpenIDEA 的 vtsls + vue-language-server 提供。"
                } else {
                    "No vue@2 dependency found. Highlighting and navigation come from OpenIDEA's vtsls + vue-language-server."
                })
                .icon("info"),
            );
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

            let overview_title = if self.chinese {
                format!("当前项目 · vue {vue_spec}")
            } else {
                format!("Current project · vue {vue_spec}")
            };
            items.push(
                TreeItem::new("overview", &overview_title)
                    .detail(if self.chinese {
                        "高亮、补全与跳转由 vtsls + vue-language-server 提供；本插件负责配置适配。点击单条诊断即可修复，或点工具栏一键修复。"
                    } else {
                        "Highlighting and navigation come from vtsls + vue-language-server. Activate any issue to fix it, or use Fix All."
                    })
                    .icon("info"),
            );
            items.push(
                TreeItem::new("about", if self.chinese { "插件说明" } else { "About" })
                    .detail(if self.chinese {
                        "Vue2 只适配配置，不实现语法高亮或跳转。检查项：jsconfig.json / tsconfig.json 的 vueCompilerOptions 与编译选项；.openidea/settings.toml 的 Vue Language Server 版本、vtsls 启用项；以及在插件设置中指定时的 tools.vue-language-server.path 与 [languages.node] interpreter（未设置不检查）。Vue 2 适配 Node 14–18。"
                    } else {
                        "Vue2 adapts configuration only; it does not implement highlighting or navigation. It checks jsconfig.json / tsconfig.json (vueCompilerOptions and compiler options), .openidea/settings.toml (Vue Language Server version, vtsls enabled), and — only when configured in the plugin settings — tools.vue-language-server.path and [languages.node] interpreter. Vue 2 targets Node 14–18."
                    })
                    .icon("help"),
            );

            // Section 1: jsconfig.json / tsconfig.json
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
            let config_summary = if config_issues_empty(&config_diagnostics) {
                if self.chinese {
                    format!("✓ {config_name} 已适配")
                } else {
                    format!("✓ {config_name} is ready")
                }
            } else if self.chinese {
                format!("✗ {config_name}：{} 项需调整", config_diagnostics.len())
            } else {
                format!("✗ {config_name}: {} issue(s)", config_diagnostics.len())
            };
            items.push(
                TreeItem::new("group-config", &config_summary)
                    .icon(if config_issues_empty(&config_diagnostics) {
                        "check"
                    } else {
                        "warning"
                    })
                    .expandable(true),
            );
            for d in &config_diagnostics {
                items.push(diagnostic_item(d, Some("group-config")));
            }
            if self.chinese {
                items.push(
                    TreeItem::new("hint-config", "点击单条问题可单独修复，不影响其它配置")
                        .parent("group-config")
                        .icon("info"),
                );
            } else {
                items.push(
                    TreeItem::new("hint-config", "Activate an issue to fix only that setting")
                        .parent("group-config")
                        .icon("info"),
                );
            }

            // Section 2: .openidea/settings.toml, with exact current value lines
            let settings_summary = if ide_issues.is_empty() {
                if self.chinese {
                    "✓ .openidea/settings.toml 已配置".to_owned()
                } else {
                    "✓ .openidea/settings.toml is ready".to_owned()
                }
            } else if self.chinese {
                format!("✗ .openidea/settings.toml：{} 项需补充", ide_issues.len())
            } else {
                format!("✗ .openidea/settings.toml: {} issue(s)", ide_issues.len())
            };
            items.push(
                TreeItem::new("group-ide-settings", &settings_summary)
                    .icon(if ide_issues.is_empty() {
                        "check"
                    } else {
                        "warning"
                    })
                    .expandable(true),
            );
            for (section, key, expected) in [
                (
                    "toolDownloads",
                    "vueLanguageServerVersion",
                    settings.expected_version.as_str(),
                ),
                ("languageServers.vtsls", "enabled", "true"),
            ] {
                let line = ide_settings::status_line(&ide_text, section, key, expected);
                items.push(
                    TreeItem::new(&format!("status:{section}.{key}"), &line)
                        .parent("group-ide-settings")
                        .icon(if line.starts_with('✓') {
                            "check"
                        } else {
                            "warning"
                        }),
                );
            }
            for issue in &ide_issues {
                let (title, detail) = issue.describe(self.chinese);
                items.push(
                    TreeItem::new(&format!("diag:{}", issue.key()), &title)
                        .parent("group-ide-settings")
                        .detail(&detail)
                        .icon("error"),
                );
            }
            // The remaining two settings are only checked when the plugin
            // settings name a target; otherwise the project value is left alone.
            let doc = ide_settings::TomlDoc::parse(&ide_text);
            let opted_in = settings.configured_tool_path().is_some()
                || settings.configured_node_interpreter().is_some();
            if let Some(configured) = settings.configured_tool_path() {
                let actual = doc.value("tools.vue-language-server", "path");
                let ok = actual.as_deref() == Some(configured);
                let line = format!(
                    "[tools.vue-language-server] path = {}",
                    actual.as_deref().unwrap_or("(missing)")
                );
                let detail = if ok {
                    "✓ matches plugin setting vueLanguageServerExecutablePath".to_owned()
                } else {
                    format!("✗ plugin setting vueLanguageServerExecutablePath = {configured}")
                };
                items.push(
                    TreeItem::new("status:tools.vue-language-server.path", &line)
                        .parent("group-ide-settings")
                        .detail(&detail)
                        .icon(if ok { "check" } else { "warning" }),
                );
            }
            if let Some(configured) = settings.configured_node_interpreter() {
                let actual = doc.value("languages.node", "interpreter");
                let ok = actual.as_deref() == Some(configured);
                let line = format!(
                    "[languages.node] interpreter = {}",
                    actual.as_deref().unwrap_or("(missing)")
                );
                let detail = if ok {
                    "✓ matches plugin setting nodeInterpreterPath".to_owned()
                } else {
                    format!("✗ plugin setting nodeInterpreterPath = {configured}")
                };
                items.push(
                    TreeItem::new("status:languages.node.interpreter", &line)
                        .parent("group-ide-settings")
                        .detail(&detail)
                        .icon(if ok { "check" } else { "warning" }),
                );
            }
            items.push(
                TreeItem::new(
                    "action:set-node-path",
                    if self.chinese {
                        "用文件选择器选择 node 可执行文件…"
                    } else {
                        "Choose the node executable with the file dialog…"
                    },
                )
                .parent("group-ide-settings")
                .detail(if self.chinese {
                    "要选到可执行文件本身：Windows 为 node.exe，macOS/Linux 为 bin/node；写入 [languages.node] interpreter，Vue 2 适配 Node 14–18"
                } else {
                    "Pick the executable file itself: node.exe on Windows, bin/node on macOS/Linux; writes [languages.node] interpreter; Vue 2 targets Node 14–18"
                })
                .icon("file-config"),
            );
            if !opted_in {
                items.push(
                    TreeItem::new(
                        "hint-optional-settings",
                        if self.chinese {
                            "插件设置未指定 path / Node 解释器，因此不检查这两项"
                        } else {
                            "No path / Node interpreter set in the plugin settings, so those are not checked"
                        },
                    )
                    .parent("group-ide-settings")
                    .detail(if self.chinese {
                        "在 Settings › Plugins 的 Vue2 设置页填写 vueLanguageServerExecutablePath / nodeInterpreterPath 后，插件会按设置值检查并补全 .openidea/settings.toml。Vue 2 适配 Node 14–18。"
                    } else {
                        "Fill vueLanguageServerExecutablePath / nodeInterpreterPath on the Vue2 plugin settings page and these get checked and written into .openidea/settings.toml. Vue 2 targets Node 14–18."
                    })
                    .icon("info"),
                );
            }

            // Section 3: server version & other guidance
            let other: Vec<&Diagnostic> = self
                .diagnostics
                .iter()
                .filter(|d| d.key.starts_with("vue-ls-") || d.key == "vue-2-6")
                .collect();
            if !other.is_empty() {
                items.push(
                    TreeItem::new(
                        "group-version",
                        if self.chinese {
                            "Vue Language Server 版本与提示"
                        } else {
                            "Vue Language Server version & notes"
                        },
                    )
                    .icon("info")
                    .expandable(true),
                );
                for d in other {
                    items.push(diagnostic_item(d, Some("group-version")));
                }
            }

            // Section 4: runtime executable path
            let root = p.as_ref().map(project_root).unwrap_or_default();
            let managed = settings.managed_path(&root);
            let current_path =
                ide_settings::TomlDoc::parse(&ide_text).value("tools.vue-language-server", "path");
            let runtime_title = if self.chinese {
                "Vue Language Server 运行文件（路径设置）"
            } else {
                "Vue Language Server runtime (executable path)"
            };
            items.push(
                TreeItem::new("group-runtime", runtime_title)
                    .icon("package")
                    .expandable(true),
            );
            let path_label = if self.chinese {
                "选择 vue-language-server 可执行文件（文件选择器 / 跨平台候选 / 自动）"
            } else {
                "Choose the vue-language-server executable (file dialog / cross-platform / auto)"
            };
            let path_detail = match (&current_path, &managed) {
                (Some(path), Some(default)) => format!(
                    "{} 当前 path = {path}；托管默认 = {default}",
                    if self.chinese {
                        "当前："
                    } else {
                        "Current: "
                    }
                ),
                (Some(path), None) => format!("path = {path}"),
                (None, Some(default)) => format!(
                    "{}；托管默认 = {default}",
                    if self.chinese {
                        "未覆盖，由 IDE 自动解析"
                    } else {
                        "not overridden; IDE resolves automatically"
                    }
                ),
                (None, None) => {
                    if self.chinese {
                        "未覆盖，由 IDE 自动解析".into()
                    } else {
                        "not overridden; IDE resolves automatically".into()
                    }
                }
            };
            items.push(
                TreeItem::new("action:set-path", path_label)
                    .parent("group-runtime")
                    .detail(&path_detail)
                    .icon("file-config"),
            );
        }
        let status = if self.is_vue2 {
            let (errors, warnings) = diagnostics::counts(&self.diagnostics);
            format!("Vue 2 · {errors} errors · {warnings} warnings")
        } else {
            "Vue 2 not detected".into()
        };
        Ok(View::new(Body::Tree(items))
            .button(Button::new("diagnose", "Refresh").icon("refresh"))
            .button(Button::new("fix-jsconfig", "Fix jsconfig").icon("edit"))
            .button(Button::new("fix-settings", "Fix Settings").icon("sliders"))
            .button(Button::new("fix-all", "Fix All").icon("bulb-fix"))
            .button(Button::new("set-vue-language-server-path", "Set Path").icon("file-config"))
            .button(Button::new("copy-settings-snippet", "Copy TOML").icon("copy"))
            .status(&status))
    }

    fn handle(&mut self, _view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        match event {
            ViewEvent::Button(id) => {
                self.run_command(&id, ctx, None)?;
            }
            ViewEvent::Activate(key) | ViewEvent::Select(key) => {
                if let Some(issue_key) = key.strip_prefix("diag:") {
                    if issue_key.starts_with("vue-ls-") {
                        self.run_command("fix-version", ctx, None)?;
                    } else {
                        self.run_command("fix-issue", ctx, Some(issue_key))?;
                    }
                } else if key == "action:set-path" {
                    self.run_command("set-vue-language-server-path", ctx, None)?;
                } else if key == "action:set-node-path" {
                    self.run_command("set-node-interpreter-path", ctx, None)?;
                }
            }
            _ => return Ok(()),
        }
        host::refresh_view(VIEW);
        Ok(())
    }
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
    fn fix_settings_writes_the_path_from_the_plugin_setting() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(
            ide_settings::SETTINGS_PATH,
            "[toolDownloads]
vueLanguageServerVersion = \"3.0.11\"

[languageServers.vtsls]
enabled = true

[tools.vue-language-server]
path = \"C:/tools/vue-language-server-versions/3.2.0/node_modules/.bin/vue-language-server.cmd\"
",
        );
        let wanted = "C:/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd";
        host.set_setting("vueLanguageServerExecutablePath", &format!("\"{wanted}\""));
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        plugin
            .run_command("fix-settings", &invocation, None)
            .unwrap();
        let patched = host::invoking_project()
            .unwrap()
            .read_file(ide_settings::SETTINGS_PATH)
            .unwrap();
        assert!(patched.contains(wanted), "{patched}");
        let expected = ide_settings::Expected {
            tool_path: Some(wanted),
            ..ide_settings::Expected::new(ide_settings::DEFAULT_VUE_LS_VERSION)
        };
        assert!(
            ide_settings::analyze(&patched, &expected).is_empty(),
            "{patched}"
        );
    }

    #[test]
    fn fix_settings_leaves_the_tool_path_alone_when_not_configured() {
        let host = MockHost::install().with_capabilities(GRANTED);
        host.set_project_root(Some("/project"));
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file(
            ide_settings::SETTINGS_PATH,
            "[toolDownloads]
vueLanguageServerVersion = \"3.0.11\"

[languageServers.vtsls]
enabled = true

[tools.vue-language-server]
path = \"C:/tools/vue-language-server-versions/3.2.0/node_modules/.bin/vue-language-server.cmd\"
",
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
            patched.contains("vue-language-server-versions/3.2.0"),
            "the path is not touched when the plugin setting is empty: {patched}"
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
            serde_json::json!({"target": 2, "experimentalCompatMode": 2}),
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
    fn render_shows_diagnostics_and_actions() {
        let host = MockHost::install();
        host.add_file("package.json", r#"{"dependencies": {"vue": "^2.7.16"}}"#);
        host.add_file("jsconfig.json", r#"{"compilerOptions": {}}"#);
        let invocation = host.invocation();
        let mut plugin = Vetur::default();
        let view = plugin.render(VIEW, None, &invocation).unwrap();
        assert_eq!(view.toolbar.len(), 6);
        let Body::Tree(items) = view.body else {
            panic!("expected a tree")
        };
        assert!(items.iter().any(|i| i.key == "group-config"));
        assert!(items.iter().any(|i| i.key == "group-ide-settings"));
        assert!(items.iter().any(|i| i.key == "group-runtime"));
        assert!(items.iter().any(|i| i.key == "action:set-path"));
        assert!(items.iter().any(|i| i.key == "action:set-node-path"));
        assert!(items.iter().any(|i| i.key == "diag:strict-function-types"));
        assert!(items.iter().any(|i| i.key == "diag:settings-vue-version"));
    }

    #[test]
    fn activating_a_diagnostic_fixes_only_that_issue() {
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
                ViewEvent::Activate("diag:settings-vtsls".into()),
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
            !settings.contains("[tools.vue-language-server]"),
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
}
