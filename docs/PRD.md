# 产品需求文档（PRD）：本地模块化轻量工具箱（Hangar Zero）

## 1. 项目定位
一款运行在 Windows 10/11 平台的极简、模块化本地工具桌面端。
核心理念为「微内核桌面壳 + 共享公共运行时 + 免代理多源按需装卸模块」，宿主本身保持极小体积，所有业务能力通过独立包发版，并优先以 `npm + npmmirror` 作为国内免代理主力分发源、GitHub Releases 作为容灾回退，确保普通用户无需代理、无需网盘、不依赖自建服务器流量。

## 2. 技术栈约束
- 桌面端框架：Tauri v2（Rust + WebView2）
- 前端框架：Vite + React + TypeScript + Tailwind CSS v4
- 数据与模块目录：默认 `%LOCALAPPDATA%\HangarZero\`（含 `runtimes/`、`modules/`、`config.json`）
- Windows 专项要求：
  - 所有子进程调用（含业务模块、`yt-dlp -U`、`taskkill`、版本探测）必须启用 `CREATE_NO_WINDOW (0x08000000)`，严禁弹出黑框。
  - 支持读取 Windows 系统代理、自定义 HTTP/SOCKS5 代理或直连，以及可选的 GitHub 加速前缀（`github_mirror_prefix`），在拉取索引、多源下载模块/便携运行时、执行 `yt-dlp -U` 及运行业务模块时自动生效。
- 分发与运行时约束：
  - 模块分发优先走 `npm + npmmirror` 多源 `mirrors` 数组，GitHub Releases 容灾回退，强制校验 `SHA-256`，同时支持本地 `.tgz` / `.zip` 离线导入兜底。
  - 共享运行时（`ffmpeg` / `yt-dlp` / 可选 `deno`）放弃 `winget` 主流程，由宿主直接通过多源容灾 + 流式进度 + `SHA-256` 验真管理便携运行时，不将大体积二进制打包进宿主安装包。

## 3. UI 与视觉规范（强制执行）
- 窗口形态：禁用 Windows 原生标题栏（`decorations: false`），自绘 36px 高度极简标题栏，支持拖拽移动、双击最大化与右侧标准三键；需在 Tauri v2 `capabilities` 中配置完整窗口控制权限。
- 视觉风格：现代实用主义、朴素耐看、低视觉噪音（参考经典原生效率工具）。
- 严格禁令：
  1. 禁止渐变色背景、霓虹发光边框、滥用毛玻璃特效。
  2. 禁止在导航、标题、按钮中使用 Emoji 图标，统一使用单色细线条图标（如 Lucide 1.5px stroke）。
  3. 禁止浮夸动效，仅保留 120ms 以内的克制状态过渡。
- 色彩系统：
  - 浅色主题：主背景 `#F8F8F7`，内容区 `#FFFFFF`，1px 边框 `#E6E6E4`，主字 `#1F1F1E`，次字 `#6E6E6A`。
  - 深色主题：主背景 `#141415`，内容区 `#1C1C1E`，1px 边框 `#2A2A2D`，主字 `#EDEDEC`，次字 `#8E8E93`。
  - 强调色：单色克制（默认 `#2F6FEB` / 深色 `#4C8DFF`），全局圆角克制在 `4px`–`6px`。
- 布局结构：顶部 36px 自定义标题栏 + 左侧 180px 导航栏（已装模块 / 模块仓库 / 任务队列 / 设置）+ 右侧单栏纯净工作区。所有路径、哈希值、版本号、任务 ID、日志行、进度百分比采用等宽字体与 `tabular-nums`。

## 4. 核心功能域
1. **共享运行时管理（Shared Runtimes，便携多源策略）**：统一解耦管理 `ffmpeg.exe`、`yt-dlp.exe` 与可选增强 `deno.exe`（仅在解决海外平台复杂 JS 校验时按需安装，绝不强制捆绑），按以下优先级生效：
   - 优先级 1：检查宿主私有便携目录 `%LOCALAPPDATA%\HangarZero\runtimes\<id>\<binary>`。
   - 优先级 2：检查用户在设置中手动指定的本地 `.exe` 路径，以及系统 `PATH` 中已安装的可用版本（如有直接复用，免下载）。
   - 优先级 3：一键从 `registry.json` 的 `runtimes.<id>.win-x64` 读取多源 `mirrors`（国内直连镜像 → 可配置 GitHub 加速前缀 → 官方源），复用多源下载器流式推送真实百分比进度与镜像日志，强制校验 `SHA-256`（失败立即销毁临时文件并切源重试），支持 `.exe` / `.zip` / `.tgz` 提取（如 `ffmpeg.exe` + `ffprobe.exe`、`yt-dlp.exe`、`deno.exe`）；同时保留「导入本地包」兜底及 `yt-dlp -U` 快捷更新。
2. **免代理多源模块仓库与离线导入**：
   - 拉取 `registry.json`（支持配置远程索引地址及内置本地测试索引），解析模块元数据、版本与依赖运行时状态。
   - 每个模块采用多源 `mirrors` 数组（首选 `https://registry.npmmirror.com/<pkg>/-/<name>-<version>.tgz`，备选 GitHub Releases），按序下载、3–5 秒连接超时自动降级，流式写入临时文件并强制校验 `SHA-256`，校验失败立即销毁临时文件并切源重试。
   - 解压器同时支持 `.tgz`（npm 包自动剥离顶层 `package/` 目录前缀）与 `.zip`，落盘至 `%LOCALAPPDATA%\HangarZero\modules\<id>\`。
   - 仓库页展示模块网络范围标签 `network_scope`：`offline`（纯本地离线）、`cn`（国内直连）、`global`（需国际网络环境），采用克制的单色标签。
   - 仓库页右上角提供「导入本地包」兜底入口，支持选择本地 `.tgz` 或 `.zip` 模块包并校验 `manifest.json` 后完成离线安装。
3. **声明式表单渲染（`ui_schema`）**：根据模块内置的 `manifest.json` 自动生成统一风格的操作界面，完整支持 `text`、`number`、`select`、`checkbox`（兼容 `boolean`）、`file`、`files`（支持原生多文件拖拽）、`directory` 控件，无需为每个工具手写前端页面。
4. **任务队列与进度总线**：支持任务排队、实时进度条展示、折叠式原始日志查看（基于事件 `seq` 单调序号与前端防重确保零重复）、与随时强制终止子进程树（先 `taskkill /PID <pid> /T /F` 再 `kill`）。
5. **首批规划模块**：
   - `format-convert`：音视频与图片格式转换（支持无损转封装，`offline`）
   - `text-encoding`：文本字符编码自动检测与批量转换（纯 Rust CLI，`offline`）
   - `media-codec`：视频 H.264 / H.265 / AV1 编解码压制（支持硬件加速，`offline`）
   - `video-download`：主流平台视频与字幕下载（`cn` / `global` 按站点说明）
   - `twitter-gif`：Twitter/X 动图抓取与两遍调色板高质量 GIF 转换（`global`）

## 5. 开发里程碑
- **Phase 1（已完成）**：搭建 Tauri v2 素雅无边框外壳、全局设置（主题/代理/目录）、任务总线骨架（`CREATE_NO_WINDOW` + JSON-Lines + 进程树取消）与内置 Mock 子进程自检。
- **Phase 2（已完成）**：修复 React StrictMode 下任务日志重复输出问题；落地免代理多源模块仓库（`npm + npmmirror` + GitHub 回退 + `SHA-256` 校验 + `.tgz`/`.zip` 解压）与本地包离线导入；升级完整 7 控件 `ui_schema` 动态表单（含原生多文件拖拽）；共享运行时已重构为放弃 `winget` 主流程的便携多源流式管理（解耦 `ffmpeg` / `yt-dlp` / 可选 `deno`）。
- **Phase 3（进行中）**：独立模块 Monorepo 与 `hz-sdk` 已建立，首批先锋模块 `text-encoding` 与 `twitter-media` 已完成本地构建与 `.tgz` 打包。
