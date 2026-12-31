//! The Vue2 side bar page, rendered as an HTML body.
//!
//! The page shows the same three groups as before (info, configuration,
//! actions) plus the executable-path settings: two text inputs with file-dialog
//! buttons. The plugin cannot write its own settings, so the paths live in
//! `.openidea/settings.toml`; the page posts `{op: …}` messages and the plugin
//! re-renders it with the current values, which is how a picked path is echoed.

/// One finding shown in the page.
pub struct Issue {
    pub key: String,
    pub title: String,
    pub detail: String,
    /// `error`, `warning` or `info`.
    pub severity: &'static str,
    /// Whether activating it runs a fix.
    pub fixable: bool,
}

/// One current-value line of `.openidea/settings.toml`.
pub struct StatusLine {
    pub text: String,
    pub ok: bool,
}

/// Everything the page renders.
pub struct Sidebar {
    pub chinese: bool,
    pub vue2: bool,
    pub overview_title: String,
    pub overview_detail: String,
    pub about: String,
    pub notes: Vec<Issue>,
    pub config_name: String,
    pub config_ready: bool,
    pub config_issues: Vec<Issue>,
    pub settings_ready: bool,
    pub settings_lines: Vec<StatusLine>,
    pub settings_issues: Vec<Issue>,
    pub vls_path: Option<String>,
    pub vls_ok: bool,
    pub node_path: Option<String>,
    pub node_ok: bool,
    pub managed_default: Option<String>,
}

/// Escapes text for HTML attributes and text nodes.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn issue_html(issue: &Issue) -> String {
    let body = format!(
        "<div class=\"title\">{}</div><div class=\"detail\">{}</div>",
        escape(&issue.title),
        escape(&issue.detail)
    );
    if issue.fixable {
        format!(
            "<div class=\"issue {} clickable\" data-issue=\"{}\" title=\"{}\">{body}</div>",
            issue.severity,
            escape(&issue.key),
            escape("点击修复")
        )
    } else {
        format!("<div class=\"issue {}\">{body}</div>", issue.severity)
    }
}

fn section(title: &str, body: &str) -> String {
    format!(
        "<section class=\"group\"><h3>{}</h3>{body}</section>",
        escape(title)
    )
}

fn path_row(
    chinese: bool,
    which: &str,
    label: &str,
    hint: &str,
    value: Option<&str>,
    ok: bool,
    placeholder: &str,
) -> String {
    let current = value.unwrap_or("");
    let status = match value {
        Some(_) if ok => {
            if chinese {
                "<div class=\"hint ok\">✓ 已设置</div>".to_owned()
            } else {
                "<div class=\"hint ok\">✓ set</div>".to_owned()
            }
        }
        Some(_) => {
            if chinese {
                "<div class=\"hint bad\">✗ 不是正确的可执行文件</div>".to_owned()
            } else {
                "<div class=\"hint bad\">✗ not the expected executable</div>".to_owned()
            }
        }
        None => String::new(),
    };
    format!(
        "<div class=\"path-row\">\
           <label for=\"path-{which}\">{label}</label>\
           <div class=\"row\">\
             <input class=\"path\" id=\"path-{which}\" data-which=\"{which}\" type=\"text\" spellcheck=\"false\" \
                    value=\"{value}\" placeholder=\"{placeholder}\"/>\
             <button type=\"button\" data-browse=\"{which}\">{browse}</button>\
             <button type=\"button\" data-clear=\"{which}\">{clear}</button>\
           </div>\
           {status}\
           <div class=\"hint\">{hint}</div>\
         </div>",
        label = escape(label),
        which = which,
        value = escape(current),
        placeholder = escape(placeholder),
        browse = escape(if chinese { "浏览…" } else { "Browse…" }),
        clear = escape(if chinese { "清除" } else { "Clear" }),
        status = status,
        hint = escape(hint),
    )
}

fn action_button(id: &str, label: &str) -> String {
    format!(
        "<button type=\"button\" data-cmd=\"{}\">{}</button>",
        escape(id),
        escape(label)
    )
}

/// Renders the whole page.
pub fn page(s: &Sidebar) -> String {
    let zh = s.chinese;
    let mut body = String::new();
    if !s.vue2 {
        body.push_str(&format!(
            "<div class=\"item\"><div class=\"title\">{}</div></div>",
            escape(if zh {
                "当前项目不是 Vue 2 项目"
            } else {
                "Not a Vue 2 project"
            })
        ));
        return shell(&body);
    }

    // ---------- 说明 ----------
    let mut info = format!(
        "<div class=\"item\"><div class=\"title\">{}</div><div class=\"detail\">{}</div></div>",
        escape(&s.overview_title),
        escape(&s.overview_detail)
    );
    info.push_str(&format!(
        "<div class=\"item\"><div class=\"title\">{}</div><div class=\"detail\">{}</div></div>",
        escape(if zh { "插件说明" } else { "About" }),
        escape(&s.about)
    ));
    for note in &s.notes {
        info.push_str(&issue_html(note));
    }
    body.push_str(&section(if zh { "说明" } else { "Info" }, &info));

    // ---------- 配置 ----------
    let mut config = format!(
        "<h4 class=\"sub {}\">{}</h4>",
        if s.config_ready { "ok" } else { "bad" },
        escape(&format!(
            "{} {}",
            if s.config_ready { "✓" } else { "✗" },
            if zh {
                format!("{} 已适配", s.config_name)
            } else if s.config_ready {
                format!("{} is ready", s.config_name)
            } else {
                format!("{} needs changes", s.config_name)
            }
        ))
    );
    for issue in &s.config_issues {
        config.push_str(&issue_html(issue));
    }
    config.push_str(&format!(
        "<h4 class=\"sub {}\">{}</h4>",
        if s.settings_ready { "ok" } else { "bad" },
        escape(&format!(
            "{} .openidea/settings.toml",
            if s.settings_ready { "✓" } else { "✗" }
        ))
    ));
    for line in &s.settings_lines {
        config.push_str(&format!(
            "<div class=\"item\"><div class=\"detail {}\">{}</div></div>",
            if line.ok { "ok" } else { "bad" },
            escape(&line.text)
        ));
    }
    for issue in &s.settings_issues {
        config.push_str(&issue_html(issue));
    }
    body.push_str(&section(if zh { "配置" } else { "Configuration" }, &config));

    // ---------- 路径设置 ----------
    let mut paths = String::new();
    paths.push_str(&path_row(
        zh,
        "vls",
        if zh {
            "Vue Language Server 可执行文件"
        } else {
            "Vue Language Server executable"
        },
        if zh {
            "要选到可执行文件本身（不是目录）：Windows 为 vue-language-server.cmd，macOS/Linux 为 vue-language-server，位于 tools/vue-language-server-versions/<版本>/node_modules/.bin/ 下"
        } else {
            "Pick the executable file itself (not a folder): vue-language-server.cmd on Windows, vue-language-server on macOS/Linux, under tools/vue-language-server-versions/<version>/node_modules/.bin/"
        },
        s.vls_path.as_deref(),
        s.vls_ok,
        if zh {
            "留空由 IDE 自动解析"
        } else {
            "empty = resolved by the IDE"
        },
    ));
    paths.push_str(&path_row(
        zh,
        "node",
        if zh {
            "Node 解释器（Vue 2 适配 Node 14–18）"
        } else {
            "Node interpreter (Vue 2 targets Node 14–18)"
        },
        if zh {
            "要选到可执行文件本身：Windows 为 node.exe，macOS/Linux 为 bin/node"
        } else {
            "Pick the executable file itself: node.exe on Windows, bin/node on macOS/Linux"
        },
        s.node_path.as_deref(),
        s.node_ok,
        if zh {
            "留空不设置"
        } else {
            "empty = not set"
        },
    ));
    if let Some(managed) = &s.managed_default {
        paths.push_str(&format!(
            "<div class=\"hint\">{}</div>",
            escape(&format!(
                "{}{managed}",
                if zh {
                    "IDE 托管默认运行文件："
                } else {
                    "IDE managed default runtime: "
                }
            ))
        ));
    }
    body.push_str(&section(
        if zh {
            "路径设置"
        } else {
            "Executable paths"
        },
        &paths,
    ));

    // ---------- 操作 ----------
    let actions = [
        (
            "fix-all",
            if zh {
                "一键修复全部"
            } else {
                "Fix everything"
            },
        ),
        (
            "fix-jsconfig",
            if zh {
                "修复 jsconfig.json"
            } else {
                "Fix jsconfig.json"
            },
        ),
        (
            "fix-settings",
            if zh {
                "修复 .openidea/settings.toml"
            } else {
                "Fix .openidea/settings.toml"
            },
        ),
        (
            "copy-settings-snippet",
            if zh {
                "复制 settings.toml 片段"
            } else {
                "Copy settings.toml snippet"
            },
        ),
        (
            "open-settings",
            if zh {
                "打开插件设置"
            } else {
                "Open plugin settings"
            },
        ),
    ];
    let buttons: Vec<String> = actions
        .iter()
        .map(|(id, label)| action_button(id, label))
        .collect();
    body.push_str(&section(
        if zh { "操作" } else { "Actions" },
        &format!("<div class=\"actions\">{}</div>", buttons.join("")),
    ));

    shell(&body)
}

fn shell(body: &str) -> String {
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><style>{Css}</style></head><body><div class="page">{body}</div><script>{Js}</script></body></html>"#,
        Css = CSS,
        body = body,
        Js = JS,
    )
}

const CSS: &str = r#"
body { margin: 0; }
.page { padding: 8px 10px 16px; display: flex; flex-direction: column; gap: 14px;
  font: 12px/1.5 var(--openidea-font, system-ui, sans-serif); color: var(--openidea-fg, inherit); }
.group { display: flex; flex-direction: column; gap: 4px; }
h3 { margin: 0 0 2px; font-size: 11px; font-weight: 600; letter-spacing: .04em;
  text-transform: uppercase; color: var(--openidea-fg-muted, #888); }
h4.sub { margin: 8px 0 2px; font-size: 12px; font-weight: 600; }
.item { margin: 2px 0; }
.title { font-weight: 600; }
.detail { color: var(--openidea-fg-muted, #888); white-space: pre-wrap; overflow-wrap: anywhere; }
.issue { margin: 3px 0; padding-left: 8px; border-left: 2px solid transparent; }
.issue.error { border-color: var(--openidea-danger, #d55); }
.issue.warning { border-color: var(--openidea-warning, #c90); }
.issue.info { border-color: var(--openidea-fg-muted, #888); }
.issue.clickable { cursor: pointer; }
.issue.clickable:hover .title { text-decoration: underline; }
.ok { color: var(--openidea-success, #3a3); }
.bad { color: var(--openidea-danger, #d55); }
.path-row { display: flex; flex-direction: column; gap: 3px; margin: 6px 0; }
.path-row label { color: var(--openidea-fg-muted, #888); }
.row { display: flex; gap: 6px; align-items: center; }
input.path { flex: 1; min-width: 0; padding: 3px 6px; box-sizing: border-box;
  font: 11px var(--openidea-font-mono, ui-monospace, monospace); color: inherit;
  background: var(--openidea-bg-input, transparent); border: 1px solid var(--openidea-border, #6664);
  border-radius: 4px; }
input.path:focus { outline: none; border-color: var(--openidea-accent, #6af); }
button { font: inherit; color: inherit; padding: 3px 8px; cursor: pointer;
  background: var(--openidea-bg-input, transparent); border: 1px solid var(--openidea-border, #6664);
  border-radius: 4px; }
button:hover { border-color: var(--openidea-accent, #6af); }
.hint { font-size: 11px; color: var(--openidea-fg-muted, #888); }
.actions { display: flex; flex-wrap: wrap; gap: 6px; }
"#;

const JS: &str = r#"
(function () {
  var post = function (m) {
    if (window.openidea && openidea.postMessage) openidea.postMessage(JSON.stringify(m));
  };
  document.querySelectorAll('[data-cmd]').forEach(function (b) {
    b.addEventListener('click', function () { post({ op: 'command', id: b.dataset.cmd }); });
  });
  document.querySelectorAll('[data-issue]').forEach(function (el) {
    el.addEventListener('click', function () { post({ op: 'fix-issue', key: el.dataset.issue }); });
  });
  document.querySelectorAll('[data-browse]').forEach(function (b) {
    b.addEventListener('click', function () { post({ op: 'browse', which: b.dataset.browse }); });
  });
  document.querySelectorAll('[data-clear]').forEach(function (b) {
    b.addEventListener('click', function () {
      var input = document.getElementById('path-' + b.dataset.clear);
      if (input) input.value = '';
      post({ op: 'set-path', which: b.dataset.clear, value: '' });
    });
  });
  document.querySelectorAll('input.path').forEach(function (i) {
    var commit = function () { post({ op: 'set-path', which: i.dataset.which, value: i.value }); };
    i.addEventListener('change', commit);
    i.addEventListener('keydown', function (e) {
      if (e.key === 'Enter') { e.preventDefault(); i.blur(); }
    });
  });
})();
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Sidebar {
        Sidebar {
            chinese: false,
            vue2: true,
            overview_title: "Current project · vue ^2.7.16 → 2.7.16".into(),
            overview_detail: "Highlighting comes from vtsls.".into(),
            about: "Vue2 adapts configuration only.".into(),
            notes: vec![Issue {
                key: "vue-ls-version".into(),
                title: "Vue Language Server 3.2.0 does not support Vue 2".into(),
                detail: "Pin 3.0.11.".into(),
                severity: "error",
                fixable: true,
            }],
            config_name: "jsconfig.json".into(),
            config_ready: false,
            config_issues: vec![Issue {
                key: "strict-function-types".into(),
                title: "strictFunctionTypes is off".into(),
                detail: "Set it to true.".into(),
                severity: "error",
                fixable: true,
            }],
            settings_ready: false,
            settings_lines: vec![StatusLine {
                text: "✗ [toolDownloads] vueLanguageServerVersion 缺失".into(),
                ok: false,
            }],
            settings_issues: vec![Issue {
                key: "settings-vue-version".into(),
                title: "Vue Language Server version should be 3.0.11".into(),
                detail: "Set it.".into(),
                severity: "warning",
                fixable: true,
            }],
            vls_path: Some("C:/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd".into()),
            vls_ok: true,
            node_path: Some("C:/Program Files/nodejs/node.exe".into()),
            node_ok: true,
            managed_default: Some("C:/managed/vue-language-server.cmd".into()),
        }
    }

    #[test]
    fn renders_three_groups_and_the_path_inputs() {
        let html = page(&sample());
        assert!(html.contains("<h3>Info</h3>"));
        assert!(html.contains("<h3>Configuration</h3>"));
        assert!(html.contains("<h3>Executable paths</h3>"));
        assert!(html.contains("<h3>Actions</h3>"));
        // The inputs carry the current values (echo).
        assert!(html.contains(r#"value="C:/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd""#));
        assert!(html.contains(r#"value="C:/Program Files/nodejs/node.exe""#));
        // Buttons post the expected messages.
        assert!(html.contains("data-browse=\"vls\""));
        assert!(html.contains("data-browse=\"node\""));
        assert!(html.contains("data-cmd=\"fix-all\""));
        assert!(html.contains("data-issue=\"strict-function-types\""));
        assert!(html.contains("openidea.postMessage"));
    }

    #[test]
    fn escapes_values_and_text() {
        let mut s = sample();
        s.vls_path = Some("C:/a\"b<script>.exe".into());
        s.config_issues[0].title = "a & b <c>".into();
        let html = page(&s);
        assert!(html.contains("value=\"C:/a&quot;b&lt;script&gt;.exe\""));
        assert!(html.contains("a &amp; b &lt;c&gt;"));
        assert!(!html.contains("<script>.exe"));
    }

    #[test]
    fn non_vue_two_shows_only_the_message() {
        let mut s = sample();
        s.vue2 = false;
        s.chinese = true;
        let html = page(&s);
        assert!(html.contains("当前项目不是 Vue 2 项目"));
        assert!(!html.contains("<h3>配置</h3>"));
        assert!(!html.contains("data-cmd=\""));
    }
}
