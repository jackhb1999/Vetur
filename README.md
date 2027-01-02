# 插件名：Vue2

在 OpenIDEA 中适配 Vue 2 开发的插件。

## 能力边界

Vue 2 的高亮、补全、悬停与跳转等语言能力由 OpenIDEA 语言服务器的 **vtsls + vue-language-server**（hybrid 模式，`@vue/typescript-plugin`）提供。本插件不实现语法高亮；主要负责检查并修复这两个语言服务读取的项目配置，并提供**支持跳转**：由于相关 LSP 衔接工作存在问题，方法跳转可能不被支持，插件提供一定程度的跳转支持。另可按设置（`importNavigation`，默认关闭）解析省略扩展名的 `import`/`require` 到项目内的实际文件。

## 激活条件

插件只在满足以下 `when` 条件的项目中激活（Vue2 侧边栏视图与全部命令只在此时出现/可用；编辑器诊断、快速修复与跳转也只在这些项目中生效）：

```
workspaceContains:package.json && (workspaceContains:vue.config.js || workspaceContains:vite.config.js || workspaceContains:vite.config.ts || workspaceContains:src/App.vue || workspaceContains:nuxt.config.js || workspaceContains:build/webpack.base.conf.js || workspaceContains:webpack.config.js || workspaceContains:jsconfig.json)
```

即项目根目录需要有 `package.json`，并至少存在以下一个 Vue 项目标记文件：`vue.config.js`（Vue CLI）、`vite.config.js` / `vite.config.ts`（Vite）、`src/App.vue`（Vue CLI / Vite 模板常见入口，即使没有 `vue.config.js` 和 `jsconfig.json` 也能识别）、`nuxt.config.js`（Nuxt 2）、`build/webpack.base.conf.js`（老 vue-cli webpack 模板）、`webpack.config.js` 或 `jsconfig.json`。其它项目（如 Java 项目、未匹配上述结构的项目）中插件不显示入口，也不产生诊断或跳转结果；`plugin.toml` 的 `activation` 也收窄为 `on-view:vetur` 与 `on-command:*`，不再因打开 `.vue` 文件或保存文件而在无关项目中激活。

## 它会检查什么

运行 `Vue2: Diagnose Vue 2 Setup` 会打开右侧 **Vue2** 视图并给出一份具体报告（当前值 → 期望值），覆盖：

1. **`package.json`**：识别 vue@2 版本（从已安装版本或 `^2.6.14` / `>=2.6.0 <3` 等范围推断）。
2. **`jsconfig.json` / `tsconfig.json`**：
   - 顶层 `vueCompilerOptions`：Vue 2.7 为 `{"target": 2.7}`；Vue 2.6 及更旧为 `{"target": 2}`（`experimentalCompatMode` 为可选，不要求也不会自动添加）；升级到 2.7 时自动清理残留的 `experimentalCompatMode`。
   - `compilerOptions.strictFunctionTypes`（或 `strict`）：Vue 2.7 模板内 `this` 类型推断依赖它，否则跳转与悬停失效。
   - `allowJs`、`moduleResolution: "node"`、`@/*` → `src/*` 别名、`include`、`experimentalDecorators`。
3. **`.openidea/settings.toml`**（项目级 IDE 设置）：
   - `[toolDownloads] vueLanguageServerVersion`：应为 `3.0.11`（或 `3.0.x` / 其它 `3.0.N`）；`latest`、`3.1+` 等不支持 Vue 2。
   - `[languageServers.vtsls] enabled = true`：Vue 2 hybrid 模式需要 vtsls 启用，项目级设置可覆盖全局关闭。
   - `[tools.vue-language-server] path`：存在时检查是否指向 Vue 2 兼容的 `vue-language-server` 可执行文件（Windows 为 `vue-language-server.cmd`，macOS/Linux 为 `vue-language-server`；IDE 托管目录需为 `vue-language-server-versions/3.0.x/`）；未设置不检查。
   - `[languages.node] interpreter`：存在时检查是否指向 `node` 可执行文件（Windows 为 `node.exe`，macOS/Linux 为 `bin/node`）；未设置不检查。Vue 2 适配 Node 14–18。

插件还会检查项目内安装的 `@vue/language-server` 版本（`3.1+` 已移除 Vue 2 支持）。项目设置文件位于项目内，插件仅能读取项目文件；全局 `settings.toml` 不在项目内，插件不会读取或改写它。**Vue 2 适配 Node 14–18**，系统 Node 较新时建议在插件设置里固定较旧的 Node 解释器。

## 怎么交互

- **支持跳转（可在插件设置 `templateNavigation` 中关闭，默认开启）**：由于相关 LSP 衔接工作存在问题，方法跳转可能不被支持，插件提供一定程度的跳转支持。`.vue` 的 `<template>` 里，事件（`@click`、`@click.stop`、`v-on:input`）、绑定（`:title`、`v-bind:*`）、指令（`v-if` / `v-for` / `v-model` 等 `v-*`）与插值（`{{ … }}`）中的标识符，按跳转会到同一文件 `<script>` 中的声明：
  - `methods` / `computed` / `watch`：`x() {}`、`async x() {}`、`x: function () {}`、`x: () => {}`、`'x'() {}`、`"x": …`、简写 `{ x }`
  - `data`：`data() { return { x: … } }`、`data: function () { … }`、`data: () => ({ … })`
  - `props: ['x']` / `props: { x: … }`、`setup() { return { x } }`
  - `<script setup>`：顶层 `function x() {}` / `const x = …`
  - 只在光标位于模板表达式内、且标识符在本文件脚本里有对应成员时才返回结果；`v-for` 作用域变量、mixin、导入的函数、`this.xxx` 成员等仍由语言服务器处理。插件结果与语言服务器结果合并显示，语言服务器能解析时不冲突。
- **省略扩展名的 import 跳转（受插件设置 `importNavigation` 开关控制，默认关闭）**：`import JNPFForm from './Form'`（即 `./Form.vue`）、`require('./Form')`、`import('./Form')`、`export … from './Form'` 这类写法，光标停在路径字符串或导入绑定名上按跳转，会解析到项目里实际存在的文件：按 webpack / Vue CLI 的优先级依次尝试 `.vue`、`.ts`、`.tsx`、`.js`、`.jsx`、`.mjs`、`.cjs`、`.json`，再试目录下的 `index.*`；同名的 `.css`、`.scss`、`.html` 等资源文件**不会**被选中（除非 import 明确写出扩展名，如 `import './Form.css'`）；也支持 `@/` 别名（`@/components/Form` → `src/components/Form.vue`）。`import Vue from 'vue'` 这类裸包名，以及 `jsconfig.json` 里自定义的其它 `paths` 别名仍交给语言服务器。
- **编辑器内诊断与快速修复**：打开 `jsconfig.json`、`tsconfig.json` 或 `.openidea/settings.toml` 时，问题直接标在出错的键／值上，光标停在问题行按 `Alt+Enter` 即可单独修复该项。
- **侧边栏**（Vue2 视图，网页视图）分为四个分组：
  - **说明**：当前项目、插件说明、Vue Language Server 版本提示，以及未配置 path / Node 解释器时的提示；
  - **配置**：`jsconfig.json` / `tsconfig.json` 与 `.openidea/settings.toml` 的当前值 → 期望值和逐项诊断，点击任意一条带 ✗ 的诊断即只修复该项；
  - **路径设置**：Vue Language Server 可执行文件与 Node 解释器两个输入框，各带「浏览…」（文件选择器，选完写入 `.openidea/settings.toml` 并回显到输入框）和「清除」按钮；
  - **操作**：一键修复全部、修复 jsconfig.json、修复 .openidea/settings.toml、复制 settings.toml 片段、打开插件设置。
  在满足激活条件的项目中，非 Vue 2 项目（如 Vue 3）只显示「当前项目不是 Vue 2 项目」，工具栏按钮全部置灰不可点击；不满足激活条件的项目不显示该视图。
- **工具栏**（路径选择已移到侧边栏「路径设置」组，工具栏不再提供 Set Path）：
  - `Refresh`：重新诊断并刷新侧边栏
  - `Fix jsconfig`：只修复 `jsconfig.json` / `tsconfig.json`
  - `Fix Settings`：只补充／修复 `.openidea/settings.toml`（`path` / `interpreter` 按插件设置写入）
  - `Fix All`：同时修复以上两类
  - `Copy TOML`：把推荐片段复制到剪贴板
- **插件设置页**（Settings › Plugins › Vue2）：分组顺序为「跳转」在最上，随后 `jsconfig.json`、`Vue Language Server`、`可执行文件路径`；`vueLanguageServerExecutablePath` / `nodeInterpreterPath` 两个文本框是期望值（见上表）；下方两个「用文件选择器选择…」按钮会打开系统文件管理器选可执行文件，选中的路径写入 `.openidea/settings.toml`（`[tools.vue-language-server] path` / `[languages.node] interpreter`）——IDE 不允许插件写自己的设置项，所以文本框不会被回填，实际回显在侧边栏「路径设置」里。
- **命令面板**：
  - `Vue2: Choose Vue Language Server Executable…` / `Vue2: Choose Node Interpreter…` — 直接打开文件管理器选可执行文件并写入 `.openidea/settings.toml`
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

# 在 Vue2 侧边栏「路径设置」里选择：
# [tools.vue-language-server]
# path = "<IDE 数据目录>/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server.cmd"

# 在 Vue2 侧边栏「路径设置」里选择（Vue 2 适配 Node 14–18）：
# [languages.node]
# interpreter = "<Node 14–18 的 node.exe>"
# packageManager = "npm"
# runtime = "node"
```

`vueLanguageServerVersion` 在 OpenIDEA 设置页对应 **Settings › Languages & Frameworks › Language Servers › Vue Language Server › version**，允许 `latest`、`3.0.x` 或精确的 `x.y.z`。IDE 会把该版本安装到独立的 `tools/vue-language-server-versions/<版本>` 目录并配套 TypeScript，不会改动全局 npm 安装；修改后重启语言服务器生效。

![OpenIDEA 的 Vue Language Server 设置：可执行文件路径与版本](image.png)

*上图：Settings › Languages & Frameworks › Language Servers 中的 Vue Language Server —— 可执行文件路径（`tools/vue-language-server-versions/3.0.x/node_modules/.bin/vue-language-server.cmd`）与版本（`3.0.11`）。*

## 插件设置（自动中英文）

插件设置页 **Vue 2 Adaptation** 位于 Settings › Plugins › Vue2，所有标题与说明会随 IDE 语言自动切换中英文（由 `locales/zh-CN.json` 提供）。几个关键项：

| 设置 | 作用 |
| --- | --- |
| `expectedVueLanguageServerVersion` | 要固定的 Vue Language Server 版本（默认 `3.0.11`） |
| `vueLanguageServerExecutablePath` | 填了则要求 `[tools.vue-language-server] path` 等于它并在修复时写入；留空则只校验已有值（无则不检查） |
| `nodeInterpreterPath` | 填了则要求 `[languages.node] interpreter` 等于它并在修复时写入（缺失时补 `packageManager`/`runtime`）；留空则只校验已有值。Vue 2 适配 Node 14–18 |
| `autoFixJsconfig` | 打开 Vue 2 项目／保存配置时自动修复 `jsconfig.json` |
| `strictFunctionTypes` | 要求 `compilerOptions.strictFunctionTypes`（或 `strict`）开启，否则 Vue 2.7 模板内 `this` 跳转失效 |
| `manageAlias` | 为 Vue CLI / webpack 项目补 `baseUrl: "."` 与 `paths["@/*"] → ["src/*"]` |
| `manageVueCompilerOptions` | 按 `package.json` 的 vue 版本维护顶层 `vueCompilerOptions` |
| `checkServerVersion` | 检查项目内 `@vue/language-server` 版本，3.1+ 提示固定为 `3.0.11` |
| `templateNavigation` | 支持跳转（`.vue` 模板内成员跳转）开关，默认开启 |
| `importNavigation` | 省略扩展名的 import 文件跳转开关（`import X from './Form'` → `Form.vue`），默认关闭 |

## 运行文件路径与跨平台默认值

Vue Language Server 由 OpenIDEA 按 `vueLanguageServerVersion` 安装与启动；插件不负责下载，只帮助设置和检查运行文件路径。运行文件默认位于 OpenIDEA 的应用本地数据目录（与 `dirs::data_local_dir()` + `ai.l0ng.openidea` 一致）：

| 系统 | 默认运行文件路径 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\ai.l0ng.openidea\tools\vue-language-server-versions\3.0.11\node_modules\.bin\vue-language-server.cmd`（例如 `C:/Users/jackH/AppData/Local/...`） |
| macOS | `~/Library/Application Support/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server` |
| Linux | `$XDG_DATA_HOME/ai.l0ng.openidea/tools/vue-language-server-versions/3.0.11/node_modules/.bin/vue-language-server`（未设置时 `~/.local/share/...`） |

插件运行在 WASI 沙箱中，无法直接读取宿主的 `OPENIDEA_LOCAL_DATA_DIR` / `openidea.properties` 等环境变量，因此上面的默认路径由项目根目录推断；实际路径不同时，用文件选择器直接选中可执行文件即可。

要指定可执行文件：

- **侧边栏输入框 / 文件选择器**：Vue2 视图的「路径设置」里两个输入框 + 「浏览…」/「清除」按钮；点「浏览…」打开系统的文件选择对话框（插件 API `host::pick_file`），选中的路径写入 `.openidea/settings.toml` 并回显到输入框；也可以直接在输入框里改路径（回车/失焦提交）。命令面板的 `Vue2: Set Vue Language Server Executable Path` / `Vue2: Set Node Interpreter Path` 与设置页的两个按钮也走同一套逻辑。
- **手动输入**：同一命令也提供手动输入路径的选项。
- **说明**：IDE 不允许插件写自己的设置项，所以设置页的两个路径文本框是「期望值」（填了插件按它检查并在修复时写入 `.openidea/settings.toml`；留空则只校验已有值）；实际路径的输入框 + 浏览按钮 + 回显在 Vue2 侧边栏的「路径设置」里。

**两个路径都要选到可执行文件本身，不是目录**：

| 目标 | Windows | macOS / Linux |
| --- | --- | --- |
| Vue Language Server | `.../tools/vue-language-server-versions/<版本>/node_modules/.bin/vue-language-server.cmd` | `.../tools/vue-language-server-versions/<版本>/node_modules/.bin/vue-language-server` |
| Node 解释器 | `node.exe`（如 `C:/Program Files/nodejs/node.exe` 或 nvm 目录下的 `node.exe`） | `.../bin/node`（如 `/usr/local/bin/node`） |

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
