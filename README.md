# 插件名：Vue2

在 OpenIDEA 中适配 Vue 2 开发的插件。

## 能力边界

Vue 2 的高亮、补全、悬停与跳转等语言能力由 OpenIDEA 语言服务器的 **vtsls + vue-language-server**（hybrid 模式，`@vue/typescript-plugin`）提供。本插件**不实现**语法高亮或跳转，只负责检查并修复这两个语言服务读取的项目配置。

## 它会检查什么

运行 `Vue2: Diagnose Vue 2 Setup` 会打开右侧 **Vue2** 视图并给出一份具体报告（当前值 → 期望值），覆盖：

1. **`package.json`**：识别 vue@2 版本（从已安装版本或 `^2.6.14` / `>=2.6.0 <3` 等范围推断）。
2. **`jsconfig.json` / `tsconfig.json`**：
   - 顶层 `vueCompilerOptions`：Vue 2.7 为 `{"target": 2.7}`；Vue 2.6 及更旧为 `{"target": 2, "experimentalCompatMode": 2}`；升级到 2.7 时自动清理残留的 `experimentalCompatMode`。
   - `compilerOptions.strictFunctionTypes`（或 `strict`）：Vue 2.7 模板内 `this` 类型推断依赖它，否则跳转与悬停失效。
   - `allowJs`、`moduleResolution: "node"`、`@/*` → `src/*` 别名、`include`、`experimentalDecorators`。
3. **`.openidea/settings.toml`**（项目级 IDE 设置）：
   - `[toolDownloads] vueLanguageServerVersion`：应为 `3.0.11`（或 `3.0.x` / 其它 `3.0.N`）；`latest`、`3.1+` 等不支持 Vue 2。
   - `[languageServers.vtsls] enabled = true` 与 `[languageServers.vue-language-server] enabled = true`：Vue 2 hybrid 模式需要两者同时启用，项目级设置可覆盖全局关闭。
   - `[tools.vue-language-server] path`：若存在且指向非 3.0.x 版本会覆盖上面的版本设置，诊断会提示删除或改写；若项目未覆盖，则由 IDE 按版本自动解析。

插件还会检查项目内安装的 `@vue/language-server` 版本（`3.1+` 已移除 Vue 2 支持）。项目设置文件位于项目内，插件仅能读取项目文件；全局 `settings.toml` 不在项目内，插件不会读取或改写它。

## 怎么交互

- **编辑器内诊断与快速修复**：打开 `jsconfig.json`、`tsconfig.json` 或 `.openidea/settings.toml` 时，问题直接标在出错的键／值上，光标停在问题行按 `Alt+Enter` 即可单独修复该项。
- **侧边栏逐项修复**：Vue2 视图分区域展示「当前项目」「jsconfig.json」「.openidea/settings.toml」「版本提示」「Vue Language Server 运行文件」，点击任意一条带 ✗ 的诊断即只修复该项；点击运行文件区域可直接下载或设置路径。
- **工具栏一键修复**：
  - `Fix jsconfig`：只修复 `jsconfig.json` / `tsconfig.json`
  - `Fix Settings`：只补充／修复 `.openidea/settings.toml`（若 `tools.vue-language-server.path` 不兼容，会弹出选择：删除覆盖、改写版本、手动输入、跳过）
  - `Fix All`：同时修复以上两类
  - `Download`：按 `[toolDownloads] vueLanguageServerVersion` 调用 OpenIDEA 安装器下载对应版本
  - `Set Path`：设置 `tools.vue-language-server.path`（自动解析／跨平台候选／文件选择／手动输入）
  - `Copy TOML`：把推荐片段复制到剪贴板
- **命令面板**：
  - `Vue2: Diagnose Vue 2 Setup` — 生成完整报告并打开侧边栏
  - `Vue2: Fix Everything` / `Vue2: Fix .openidea/settings.toml` / `Vue2: Fix jsconfig.json for Vue 2`
  - `Vue2: Download Vue Language Server` — 先写版本，再调用 IDE 的 `tools.install` 下载
  - `Vue2: Set Vue Language Server Executable Path` — 选择自动或指定运行文件路径
  - `Vue2: Copy settings.toml Snippet` — 复制下方 TOML 片段
  - `Vue2: Pin Vue Language Server to 3.0.11`
  - `Vue2: Grant Optional Permissions` — 打开插件权限页
- **右键菜单**：编辑器或项目视图中右键 → **Vue2: Fix Everything**（项目含 `package.json` 时出现）。
- **状态栏**：显示错误／警告数量与快捷菜单。

写入时保留原文件的注释与格式，并生成 `.vetur.bak` 备份。`project.write`、`clipboard`、`ide.commands` 均为**可选**权限：诊断与 quick fix 不需要它们；`ide.commands` 仅在点击「Download」时用于触发 IDE 自己的安装器，未授权时会给出路径说明与授权入口，不会自行执行外部程序。

## 推荐的 `.openidea/settings.toml`

```toml
[toolDownloads]
vueLanguageServerVersion = "3.0.11"

[languageServers.vtsls]
enabled = true

[languageServers.vue-language-server]
enabled = true

# 仅当全局 settings.toml 的 path 指向 3.1+ 时才需要覆盖：
# [tools.vue-language-server]
# path = "<IDE 数据目录>/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd"
```

`vueLanguageServerVersion` 在 OpenIDEA 设置页对应 **Settings › Languages & Frameworks › Language Servers › Vue Language Server › version**，允许 `latest`、`3.0.x` 或精确的 `x.y.z`。IDE 会把该版本安装到独立的 `tools/vue-language-server-versions/<版本>` 目录并配套 TypeScript，不会改动全局 npm 安装；修改后重启语言服务器生效。

## 运行文件下载与跨平台默认路径

点击 `Vue2: Download Vue Language Server` 时，插件会先确保项目 `.openidea/settings.toml` 中的版本为 `expectedVueLanguageServerVersion`（默认 `3.0.11`），再调用 OpenIDEA 自身的 `tools.install` 下载。运行文件默认位于 OpenIDEA 的应用本地数据目录（与 `dirs::data_local_dir()` + `ai.l0ng.openidea` 一致）：

| 系统 | 默认运行文件路径 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\ai.l0ng.openidea\tools\vue-language-server-versions\3.0.11\node_modules\.bin\vue-language-server.cmd`（例如 `C:/Users/jackH/AppData/Local/...`） |
| macOS | `~/Library/Application Support/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server` |
| Linux | `$XDG_DATA_HOME/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server`（未设置时 `~/.local/share/...`） |

插件运行在 WASI 沙箱中，无法直接读取宿主的 `OPENIDEA_LOCAL_DATA_DIR` / `openidea.properties` 等环境变量，因此路径由项目根目录推断。若你的 OpenIDEA 使用了自定义本地数据目录，请在插件设置页填写 `vueLanguageServerLocalDataDir`（支持 `~`、`%LOCALAPPDATA%`、`$HOME`、`$XDG_DATA_HOME` 与绝对路径）；需要强制指定可执行文件时可填写 `vueLanguageServerExecutablePath`，或用 `Vue2: Set Vue Language Server Executable Path` 在当前系统／其他系统候选路径、文件选择器和手动输入之间选择。保持两者为空时，OpenIDEA 会根据 `vueLanguageServerVersion` 自动解析托管运行文件（推荐）。

# 代码规范：
https://google.github.io/styleguide/rustguide.html

# 插件api：
https://openidea.sh/zh/plugins/versioning

## 构建与验证

```sh
cargo fmt
cargo test
openidea-plugin build .
openidea-plugin check .
openidea-plugin link .
```

`cargo test` 使用 SDK 的 `MockHost`，不需要 IDE 或真实 Vue 项目。

`openidea-plugin build` 会把产物写到 `dist/plugin.wasm`。**改动代码后必须重新 build 再 check**，
否则 `check` 校验的是上一次的产物。


## TODO
* 去除右键菜单和状态栏
* 去除 .openidea/settings.toml 中 
[languageServers.vue-language-server]
enabled = true
的检查，没有这个设置
* 将 [tools.vue-language-server] 的 path 检查移到 .openidea/settings.toml 中
[tools.vue-language-server]
path = "C:/Users/jackH/AppData/Local/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd"
在 Vue2 插件的设置中可设置这个路径，后续按设置路径补全
* 增加 node 相关指定

