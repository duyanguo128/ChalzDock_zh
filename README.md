<div align="center">

<img src="assets/chalzdock-logo.png" alt="ChalzDock Logo" width="120" height="120" />

# ChalzDock · 灵动岛与玻璃 Dock

**为 Windows 10 / 11 打造的 macOS 风格灵动岛 + 液态玻璃 Dock —— 纯 Rust 编写，硬件加速，单文件免安装。**

*v33 发布版 · GPL-3.0 开源 · Windows x64 · 无 Electron / WebView2 / .NET 运行时依赖*

</div>

---

## 一眼看懂

![灵动岛与 Dock](docs/screenshots/01-island-and-dock.png)

ChalzDock 在屏幕顶部提供一颗可交互的「灵动岛」胶囊，在底部（或左/右/顶部）提供一条液态玻璃 Dock。所有界面由 **Win32 + Direct2D + DirectComposition + Direct3D 11 HLSL** 直接绘制，不嵌浏览器、不打包运行时。

| 项目 | 实测值（v33，Windows 11 x64） |
| :--- | :--- |
| 单文件体积 | `5,384,192` 字节 ≈ **5.1 MiB** |
| ZIP 最高压缩 | ≈ **2.6 MiB** |
| 主进程工作集 / 私有内存 | 约 **143 MB / 113 MB** |
| 含看门狗子进程合计 | 约 **154 MB / 117 MB** |
| 运行依赖 | 无（单 exe 可直接运行） |

> 内存为启动并完成图标、字体、着色器与缓存预热后的采样值，随系统内存管理与打开的弹窗变化。

---

## 核心功能

### 1. 顶部灵动岛（8 个可配置页签）

| 页签 | 功能 |
| :--- | :--- |
| 媒体 | 正在播放信息、波形、播放控制与播放列表 |
| 备忘录 | 快捷备忘录入与查看 |
| 搜索 | 本地 / 网络快捷搜索与历史记录 |
| 置物架 | 临时文件与内容拖放暂存 |
| 天气 | 实时天气、图标与更新反馈 |
| **AI 服务** | 多服务商 API Key 管理、余额与额度查询 |
| **自选股** | 行情、分时走势、K 线、五档盘口、预警 |
| 计时器 | 倒计时 / 专注计时 |

页签显隐与位置可在「设置 → 小组件」中按 **灵动岛 / Dock 栏 / 两处 / 关闭** 自由组合。

### 2. AI 服务与余额查询

![AI 服务面板](docs/screenshots/03-ai-services.png)

- 内置 **24 家国内外服务商**（硅基流动、智谱 GLM、DeepSeek、OpenRouter、Kimi、阶跃星辰、MiniMax、OpenAI、Anthropic 等）。
- 初始为空，点击 **+** 或右键即可添加：选择服务商 → 填写 API Key → 确定；支持 **Ctrl+V / 鼠标右键粘贴**，已配置服务一行多个紧凑排列，红色 × 即时删除。
- **可直接查询余额 / 额度**：智谱 GLM、DeepSeek、OpenRouter、Kimi / Moonshot、阶跃星辰 StepFun、MiniMax。
- 接口不再提供余额查询的服务商（例如硅基流动国内/国际站的 `410 deprecated`）：下方显示「接口已停用」与可点击的 **打开控制台** 按钮，直接跳转对应服务商控制台查看。
- 余额、累计充值、赠送额度、累计消耗等字段按 **一行两列** 排列；`Acc 1` 已本地化为「账户 1」。

> API Key 按服务商路径保存在本机 `%LOCALAPPDATA%\ChalzDock\`，不会写入仓库，也不会上传到本项目服务器。

### 3. 自选股、行情与预警

![自选股列表](docs/screenshots/04-watchlist.png)

- 单行六列紧凑布局，默认 **30 秒自动刷新**；行情以东方财富为主源，腾讯行情兜底，支持环境代理。
- 右上角数据源标识左侧显示**精确到秒的本地时钟**（`HH:MM:SS` 奶白色大号字 + `EastMoney` / `Tencent`，间隔约两空格），整体左移且不挤占 + 按钮，每秒自动走字，方便判断行情刷新时刻。
- **涨红跌绿**（A 股习惯），价格默认保留两位小数；0% 按红色计入「涨」，顶部 ▲/▼ 计数与行颜色完全同源。
- **批量导入**：点击 + 添加时可用逗号 `,`、分号 `;` 或空格分隔多个标的；支持 **股票代码、完整中文名、拼音首字母**（如 `gzmt`、`600519`、`贵州茅台`），自动经东方财富 suggest + 腾讯 smartbox 解析。
- 点击任意股票行弹出 **实时分时与 K 线**：

![分时 / K 线 / 五档盘口](docs/screenshots/05-kline-intraday.png)

  - 分时 / 日 K / 周 K / 月 K / 年 K 弹窗内切换，滚轮缩放（30–240 分钟）。
  - 分时按 **真实交易分钟槽**（09:30–11:30、13:00–15:00）绘制，午休不插入伪数据，不会在盘中把全天画满。
  - 右侧 **五档盘口**（卖五至卖一、买一至买五），宽度按需自适应。
  - 仅右上角 × 关闭，避免误触。
- **多条件预警**：价格上限/下限 + 涨幅上限/跌幅下限，支持「全局涨跌幅（应用到全部自选股）」、滞回与触发状态持久化，命中后弹桌面通知；右键单股可编辑/清除预警、刷新行情或移除自选股。

### 4. 设置与桌面增强

![设置 · Dock 栏](docs/screenshots/02-settings-dock.png)

![设置 · 小组件](docs/screenshots/06-settings-widgets.png)

- **Dock 栏**：底部 / 左侧 / 右侧 / 顶部四边位置，高度、圆角、间距、放大、自动隐藏、缩放、液态玻璃放大镜、启动动画、窗口预览、文件夹快捷入口。
- **小组件**：快捷剪贴板、保持唤醒、备忘录、搜索等可指定显示位置；Dock 模块含系统状态、电池、快捷工具、专注/勿扰、玻璃气泡放大镜。
- **主题 / 外观 / 自动清理 / 通用**：中英文切换、玻璃质感、启动项与清理策略。
- 其他效率能力：3D Alt-Tab 窗口切换器、DockDoor 风格窗口实时预览、离线截图 OCR（`Ctrl+Alt+O`）、取色器（`Ctrl+Alt+P`）、区域截图（`Ctrl+Alt+S`）、一键显示桌面（`Ctrl+Alt+V`）、音量/亮度/电源/打印队列、农历与节气、倒计时、Everything 文件检索等。
- **清打印队列（真实调用 Win32 打印后台）**：枚举本机与已连接的全部打印机，逐台读取后台作业并用 `SetJobW(JOB_CONTROL_DELETE)` 删除，完成后弹出通知显示删除结果。普通权限可删除自己提交的作业；系统或他人提交的作业会被后台拒绝并计入失败数。

---

## 下载与安装

### 方式 A：直接下载预编译版本（推荐）

提供 **免安装绿色版** 与 **安装版** 两个发布包，均在 `bin/` 目录与 **Releases** 页面提供：

| 版本 | 文件 | 适合人群 | 是否改动系统 |
| :--- | :--- | :--- | :--- |
| **免安装绿色版（Portable）** | `ChalzDock-v33-Portable.zip`（或单独的 `ChalzDock-v33.exe`） | 想解压即用、放 U 盘、不写注册表 | 否；配置仍在 `%LOCALAPPDATA%\ChalzDock\` |
| **安装版（Setup）** | `ChalzDock-v33-Setup.zip` | 希望开机自启、桌面快捷方式、固定安装目录 | 是；写入 `HKCU\Run` 与快捷方式，可一键卸载 |

**免安装版**：解压后双击 `ChalzDock.exe` 即可，无需管理员权限。

**安装版**：解压后右键 `installer\install.bat` →「以管理员身份运行」，默认安装到 `%ProgramFiles%\ChalzDock\` 并创建桌面快捷方式与开机自启；如需免管理员安装，可先执行 `set INSTALL_DIR=%LOCALAPPDATA%\Programs\ChalzDock` 再运行。卸载执行 `installer\uninstall.bat`（会保留 `%LOCALAPPDATA%\ChalzDock\` 中的个人配置与 Key）。

> 两个版本使用**同一个 exe 二进制**，功能完全一致，仅部署方式不同；配置与 API Key 均存于 `%LOCALAPPDATA%\ChalzDock\`，可在两版之间无缝切换。

校验完整性（可选）：

```powershell
Get-FileHash .\ChalzDock-v33.exe -Algorithm SHA256
```

v33 发布文件 SHA256（亦见 `bin\RELEASE_SHA256SUMS.txt`）：

```text
5700e8ac25fd14f200c9532cf9d8136a8f7ed12b9fe445a97e0608dac438ebe5  ChalzDock-v33.exe

两个 zip 包的校验值见 `bin\RELEASE_SHA256SUMS.txt`。
```

### 方式 B：从源码自行编译

环境要求：Windows 10/11 x64、Rust 工具链（MSVC）、Visual Studio 2022 Build Tools（含 Windows SDK）、PowerShell 或 Git Bash。

```powershell
# 在 VS2022 x64 原生命令行中执行（已自动配置 vcvars64）
cargo build --release
```

或双击仓库根目录的 `build.bat`。产物位于 `target\release\ChalzDock.exe`。

运行测试：

```powershell
cargo test --release
```

> 可选：`ANTIGRAVITY_CLIENT_SECRET` 仅用于 Antigravity Google OAuth 构建注入，不设置不影响绝大多数功能，参见 `.env.example`。

### 卸载

直接删除 exe 即可。如需清理本地配置与缓存，删除 `%LOCALAPPDATA%\ChalzDock\` 目录（会同时清除已保存的 API Key、自选股与备忘录，请先备份）。

---

## 文档

- [完整使用说明](docs/使用说明.md) —— 逐项操作指南、快捷键、常见问题
- [更新记录](CHANGELOG.md) —— v21 至 v33 功能演进
- [截图清单](docs/screenshots/README.md) —— 图片说明与脱敏说明
- [设计说明](DESIGN.md) / [隐私说明](PRIVACY.md)

---

## 隐私与数据

| 数据类型 | 存储位置 | 说明 |
| :--- | :--- | :--- |
| 应用配置 | `%LOCALAPPDATA%\ChalzDock\` | 布局、主题、小组件位置 |
| AI API Key | 同目录按服务商分路径 | 仅保存在本机，不随仓库分发 |
| 自选股、预警、备忘录 | 同目录 JSON（如 `watchlist.json`） | 仅保存在本机 |
| 余额缓存 | `quota_cache.json` | 减少接口请求频率 |
| 行情 / 天气 / 余额 | 直接请求对应公开接口 | 东方财富、腾讯行情、各 AI 服务商官方接口 |

本项目不包含任何遥测、账号系统或第三方统计代码。

---

## 开源许可与致谢

本项目基于上游 [chals1029/ChalzDock](https://github.com/chals1029/ChalzDock) 进行持续功能扩展与中文本地化，遵循上游的 **GNU General Public License v3.0 only** 开源协议，完整许可文本见 [LICENSE](LICENSE)。

- 保留上游版权与许可声明；欢迎 Fork、提交 Issue 与 Pull Request。
- 使用到的图标与素材位于 `assets/`，遵循仓库 LICENSE 与上游约定。
- 行情数据来自东方财富 / 腾讯公开接口；AI 余额查询依赖各服务商官方接口，接口变动可能导致部分查询不可用，届时程序会提示打开控制台。

---

## 常见问题

**Q：为什么硅基流动看不到余额？**
A：其国内与国际站余额接口已返回 `410 deprecated`，程序会明确显示「接口已停用」并提供「打开控制台」按钮跳转查看。智谱 GLM、DeepSeek、OpenRouter、Kimi、阶跃星辰、MiniMax 可直接查询。

**Q：为什么分时图在盘中没画到全天？**
A：这是有意为之。分时按真实交易分钟槽绘制，只展示已发生的交易时段，午休不会补伪数据；连续竞价时段约每 30 秒随行情更新。

**Q：API Key 粘贴不进去怎么办？**
A：可使用 `Ctrl+V` 或右键菜单粘贴；灵动岛窗口为不激活自绘窗口，已加入全局键盘钩子以提升粘贴稳定性。确认按钮位于输入框下方。

**Q：涨红跌绿可以改成美股习惯吗？**
A：当前默认遵循 A 股习惯（涨红跌绿），如需适配其他市场可在 `src/island/mod.rs` 中调整颜色映射并自行编译。
