# 插件名：Vue2/Vetur



在 openidea 中适配 vue2 开发的插件。

## 能力边界

Vue 2 的高亮、补全、悬停与跳转等语言能力由 OpenIDEA 中语言服务器的 **vtsls + vue-language-server**（hybrid 模式，`@vue/typescript-plugin`）提供。本插件**不实现**语法高亮或跳转，只负责把这两个语言服务的配置适配到 Vue 2 项目：

- **jsconfig.json / tsconfig.json 适配**：Vue 2.7 的 `this` 类型推断依赖 `compilerOptions.strictFunctionTypes: true`（或 `strict: true`），缺失时模板内的方法／计算属性跳转与悬停会解析为空；同时检查 `allowJs`、路径别名 `@/*` → `src/*`、`moduleResolution: "node"`、`include`、`experimentalDecorators`。修复时保留原文件的注释与尾随逗号，并生成 `.vetur.bak` 备份。
- **Vue Language Server 版本适配**：`@vue/language-server` 3.1+ 不再支持 Vue 2，Vue 2 项目应固定为 `3.0.x`。插件检测项目内安装的版本，并在不支持时给出 OpenIDEA 设置项 `toolDownloads.vueLanguageServerVersion = "3.0.x"` 的操作指引。

## 使用

命令面板（Find Action）中运行：

- `Vetur: Diagnose Vue 2 Setup` — 检查当前项目并刷新侧边栏与状态栏。
- `Vetur: Fix jsconfig.json for Vue 2` — 按诊断结果修复配置（或创建 `jsconfig.json`）。
- `Vetur: Pin Vue Language Server to 3.0.x` — 查看／复制版本固定建议。
- `Vetur: Open` / `Vetur: Open Settings` — 打开侧边栏或插件设置页。

右侧 **Vetur** 视图列出每条诊断及修复动作；状态栏项展示问题数量并提供快捷菜单。打开 Vue 文件、保存配置文件或项目文件变化时会自动刷新诊断；设置中开启 `autoFixJsconfig` 后可在检测到 Vue 2 项目时自动修复配置。

# 代码规范：
https://google.github.io/styleguide/rustguide.html

# 插件api：
https://openidea.sh/zh/plugins/versioning

## 构建与验证

```sh
cargo fmt
cargo test
openidea-plugin check
openidea-plugin build
openidea-plugin link
```

`cargo test` 使用 SDK 的 `MockHost`，不需要 IDE 或真实 Vue 项目。
