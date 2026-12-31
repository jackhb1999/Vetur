# 插件名：Vue2

在 OpenIDEA 中适配 Vue 2 开发的插件。

## 能力边界

Vue 2 的高亮、补全、悬停与跳转等语言能力由 OpenIDEA 语言服务器的 **vtsls + vue-language-server**（hybrid 模式，`@vue/typescript-plugin`）提供。本插件不实现语法高亮；主要负责检查并修复这两个语言服务读取的项目配置，并在语言服务器识别不到 `<template>` 中成员时提供**跳转回退**。

## 它会检查什么

运行 `Vue2: Diagnose Vue 2 Setup` 会打开右侧 **Vue2** 视图并给出一份具体报告（当前值 → 期望值），覆盖：

1. **`package.json`**：识别 vue@2 版本（从已安装版本或 `^2.6.14` / `>=2.6.0 <3` 等范围推断）。
2. **`jsconfig.json` / `tsconfig.json`**：
   - 顶层 `vueCompilerOptions`：Vue 2.7 为 `{"target": 2.7}`；Vue 2.6 及更旧为 `{"target": 2, "experimentalCompatMode": 2}`；升级到 2.7 时自动清理残留的 `experimentalCompatMode`。
   - `compilerOptions.strictFunctionTypes`（或 `strict`）：Vue 2.7 模板内 `this` 类型推断依赖它，否则跳转与悬停失效。
   - `allowJs`、`moduleResolution: "node"`、`@/*` → `src/*` 别名、`include`、`experimentalDecorators`。
3. **`.openidea/settings.toml`**（项目级 IDE 设置）：
   - `[toolDownloads] vueLanguageServerVersion`：应为 `3.0.11`（或 `3.0.x` / 其它 `3.0.N`）；`latest`、`3.1+` 等不支持 Vue 2。
   - `[languageServers.vtsls] enabled = true`：Vue 2 hybrid 模式需要 vtsls 启用，项目级设置可覆盖全局关闭。
   - `[tools.vue-language-server] path`：**仅当插件设置 `vueLanguageServerExecutablePath` 填了路径时检查**，并按其写入；留空不检查、不改动项目原有值。
   - `[languages.node] interpreter`：**仅当插件设置 `nodeInterpreterPath` 填了路径时检查**，并按其写入（缺失时补 `packageManager = "npm"`、`runtime = "node"`）；留空不检查。

插件还会检查项目内安装的 `@vue/language-server` 版本（`3.1+` 已移除 Vue 2 支持）。项目设置文件位于项目内，插件仅能读取项目文件；全局 `settings.toml` 不在项目内，插件不会读取或改写它。**Vue 2 适配 Node 14–18**，系统 Node 较新时建议在插件设置里固定较旧的 Node 解释器。

## 怎么交互

- **模板跳转（回退）**：`.vue` 的 `<template>` 里，事件（`@click`、`@click.stop`、`v-on:input`）、绑定（`:title`、`v-bind:*`）、指令（`v-if` / `v-for` / `v-model` 等 `v-*`）与插值（`{{ … }}`）中的标识符，按跳转会到同一文件 `<script>` 中的声明：
  - `methods` / `computed` / `watch`：`x() {}`、`async x() {}`、`x: function () {}`、`x: () => {}`、`'x'() {}`、`"x": …`、简写 `{ x }`
  - `data`：`data() { return { x: … } }`、`data: function () { … }`、`data: () => ({ … })`
  - `props: ['x']` / `props: { x: … }`、`setup() { return { x } }`
  - `<script setup>`：顶层 `function x() {}` / `const x = …`
  - 只在光标位于模板表达式内、且标识符在本文件脚本里有对应成员时才返回结果；`v-for` 作用域变量、mixin、导入的函数、`this.xxx` 成员等仍由语言服务器处理。插件结果与语言服务器结果合并显示，语言服务器能解析时不冲突。
- **编辑器内诊断与快速修复**：打开 `jsconfig.json`、`tsconfig.json` 或 `.openidea/settings.toml` 时，问题直接标在出错的键／值上，光标停在问题行按 `Alt+Enter` 即可单独修复该项。
- **侧边栏逐项修复**：Vue2 视图分区域展示「当前项目」「jsconfig.json」「.openidea/settings.toml」「版本提示」「Vue Language Server 运行文件」，点击任意一条带 ✗ 的诊断即只修复该项；点击运行文件区域可用文件选择器设置路径。
- **工具栏一键修复**：
  - `Fix jsconfig`：只修复 `jsconfig.json` / `tsconfig.json`
  - `Fix Settings`：只补充／修复 `.openidea/settings.toml`（`path` / `interpreter` 按插件设置写入）
  - `Fix All`：同时修复以上两类
  - `Set Path`：设置 `tools.vue-language-server.path`（自动解析／跨平台候选／文件选择／手动输入）
  - `Copy TOML`：把推荐片段复制到剪贴板
- **命令面板**：
  - `Vue2: Diagnose Vue 2 Setup` — 生成完整报告并打开侧边栏
  - `Vue2: Fix Everything` / `Vue2: Fix .openidea/settings.toml` / `Vue2: Fix jsconfig.json for Vue 2`
  - `Vue2: Set Vue Language Server Executable Path` — 选择自动／跨平台候选／文件选择器／手动输入设置 `[tools.vue-language-server] path`
  - `Vue2: Set Node Interpreter Path` — 用文件选择器选 Node 解释器，写入 `[languages.node] interpreter`
  - `Vue2: Copy settings.toml Snippet` — 复制下方 TOML 片段
  - `Vue2: Pin Vue Language Server to 3.0.11`
  - `Vue2: Grant Optional Permissions` — 打开插件权限页

写入时保留原文件的注释与格式，并生成 `.vetur.bak` 备份。`project.write`、`clipboard` 均为**可选**权限：诊断与 quick fix 不需要它们，只有真正写文件或复制 TOML 时才申请。

## 推荐的 `.openidea/settings.toml`

```toml
[toolDownloads]
vueLanguageServerVersion = "3.0.11"

[languageServers.vtsls]
enabled = true

# 仅当在插件设置里填了 vueLanguageServerExecutablePath 时才会写入：
# [tools.vue-language-server]
# path = "<IDE 数据目录>/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd"

# 仅当在插件设置里填了 nodeInterpreterPath 时才会写入（Vue 2 适配 Node 14–18）：
# [languages.node]
# interpreter = "<Node 14–18 的 node.exe>"
# packageManager = "npm"
# runtime = "node"
```

`vueLanguageServerVersion` 在 OpenIDEA 设置页对应 **Settings › Languages & Frameworks › Language Servers › Vue Language Server › version**，允许 `latest`、`3.0.x` 或精确的 `x.y.z`。IDE 会把该版本安装到独立的 `tools/vue-language-server-versions/<版本>` 目录并配套 TypeScript，不会改动全局 npm 安装；修改后重启语言服务器生效。

## 插件设置（自动中英文）

插件设置页 **Vue 2 Adaptation** 位于 Settings › Plugins › Vue2，所有标题与说明会随 IDE 语言自动切换中英文（由 `locales/zh-CN.json` 提供）。几个关键项：

| 设置 | 作用 |
| --- | --- |
| `expectedVueLanguageServerVersion` | 要固定的 Vue Language Server 版本（默认 `3.0.11`） |
| `vueLanguageServerExecutablePath` | 填了才检查并按它写 `[tools.vue-language-server] path`；留空不检查 |
| `nodeInterpreterPath` | 填了才检查并按它写 `[languages.node] interpreter`；留空不检查 |
| `autoFixJsconfig` | 打开 Vue 2 项目／保存配置时自动修复 `jsconfig.json` |

## 运行文件路径与跨平台默认值

Vue Language Server 由 OpenIDEA 按 `vueLanguageServerVersion` 安装与启动；插件不负责下载，只帮助设置和检查运行文件路径。运行文件默认位于 OpenIDEA 的应用本地数据目录（与 `dirs::data_local_dir()` + `ai.l0ng.openidea` 一致）：

| 系统 | 默认运行文件路径 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\ai.l0ng.openidea\tools\vue-language-server-versions\3.0.11\node_modules\.bin\vue-language-server.cmd`（例如 `C:/Users/jackH/AppData/Local/...`） |
| macOS | `~/Library/Application Support/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server` |
| Linux | `$XDG_DATA_HOME/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server`（未设置时 `~/.local/share/...`） |

插件运行在 WASI 沙箱中，无法直接读取宿主的 `OPENIDEA_LOCAL_DATA_DIR` / `openidea.properties` 等环境变量，因此上面的默认路径由项目根目录推断；实际路径不同时，用文件选择器直接选中可执行文件即可。

要指定可执行文件：

- **文件选择器**：`Vue2: Set Vue Language Server Executable Path` 和 `Vue2: Set Node Interpreter Path` 会打开系统的文件选择对话框（插件 API `host::pick_file`），选中的路径直接写入 `.openidea/settings.toml`。也可以在 Vue2 视图里点对应的「用文件选择器选择…」条目。
- **手动输入**：同一命令也提供手动输入路径的选项。
- **设置页**：`vueLanguageServerExecutablePath` / `nodeInterpreterPath` 是文本字段——IDE 的插件设置 schema 只有 boolean/string/number/array/object，没有「文件选择」类型，所以设置页本身无法放浏览按钮；这两个字段的作用是声明期望值，插件按它检查并补全 `.openidea/settings.toml`。

**两个路径都要选到可执行文件本身，不是目录**：

| 目标 | Windows | macOS / Linux |
| --- | --- | --- |
| Vue Language Server | `...	oolsue-language-server-versions\<版本>
ode_modules\.binue-language-server.cmd` | `.../tools/vue-language-server-versions/<版本>/node_modules/.bin/vue-language-server` |
| Node 解释器 | `node.exe`（如 `C:\Program Files
odejs
ode.exe` 或 nvm 目录下的 `node.exe`） | `.../bin/node`（如 `/usr/local/bin/node`） |

选错文件（例如选到 `node_modules/@vue/language-server` 目录或 `npm`/`npx`）时，命令仍会写入但会给出警告提示。Vue 2 适配 Node 14–18。

保持为空时，OpenIDEA 会根据 `vueLanguageServerVersion` 自动解析托管运行文件（推荐）。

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
