# ChalzDock 1.9.2 汉化增强版 vs 上游开源 1.9.2 —— 差异全量清单

> 基准：上游开源 `ChalzDock 1.9.2`（纯英文，无语言切换，67 个 `.rs`，约 139,101 行）
> 对比对象：`ChalzDock-1.9.2-zh`（81 个 `.rs`，约 154,593 行）
> 结论：**所有中文界面、国内化功能、灵动岛交互扩展均为本版新增**；上游没有任何 i18n/多语言代码，设置里也没有语言选项。

---

## 一、总量对比

| 项目 | 上游 1.9.2 | 汉化增强版 | 说明 |
|---|---|---|---|
| Rust 源文件数 | 67 | 81 | 新增 14 个模块 |
| Rust 代码总行数 | ≈139,101 | ≈154,593 | 净增约 15,500 行 |
| 全新文件 | — | 14 个 / 10,842 行 | 见第二节 |
| 改动文件 | — | 24 个（含 Cargo.toml / Cargo.lock） | 见第三节 |
| 新增 Cargo 依赖 | — | `libloading 0.8`、`lunar-lite 2.3`、`rodio 0.21` | 另加 3 个 windows features |
| 设置 → 语言 | 无此功能 | 跟随系统 / 中文 / English | `AppLang` |
| 设置 → 时间格式 | 写死跟随系统、无法手动改 | 跟随系统 / 24 小时 / 12 小时 | `HourFormat` |
| 内置翻译词条 | 0 | 1,433 条静态词条 + 35 条动态模板 | `src/i18n.rs` |
| 灵动岛页面 | 14 页 | 16 页 | 新增「备忘录」「股票」 |
| Live Widgets 项 | 6 项 | 8 项 | 新增 Memo、Stocks |
| AI 服务商 | 原版内置额度页 | 13 家国内服务商 + 余额监控 + 对话 | `src/ai/api_key.rs`、`chat.rs` |

---

## 二、全新文件（14 个）

### 1. `src/i18n.rs`（1,696 行）—— 双语本地化核心
- `Lang { En, Zh }`，进程内原子全局语言；`set_lang()`、`current_lang()`、`display()`、`tr!()` 宏。
- 1,433 条中英对照 `TABLE`，覆盖：灵动岛各页、Hub 磁贴、设置、系统监视器、日历/备忘录、天气、AI 页面、搜索、托盘、剪贴板、电池、转换器、二维码传输、各类弹窗与提示。
- 35 条 `HUB_TEMPLATES` 动态模板（如 `{} today`→今日 {}、`{} queued`→{} 个待转换、`{} · Charging`→{} · 充电中、`Working · {}`→进行中 · {} 等）。
- 未命中词条自动回退英文，避免空串/乱码；`Auto` 模式读取系统语言（中文系统自动中文）。
- 同时承接货币/时间格式辅助（如 `format_local_hhmm` 等），统一 24 小时制与中文单位。

### 2. `src/island/custom_pages.rs`（2,517 行）—— 自绘页面与弹窗
- **备忘录页 `draw_expanded_memos`**：备忘列表、完成勾选、多选删除（`toggle_memo_selection`）、按日期分组、编辑/新增/删除入口、与日历联动。
- **股票页 `draw_expanded_stock`**：自选股列表（代码/名称/现价/涨跌幅/涨跌额，红涨绿跌）、添加/删除/刷新、点选查看详情、四类预警设置、全部清空等。
- **弹窗遮罩层 `draw_modal_overlay`**（统一管理所有自绘输入弹窗）：
  - **API Key 配置弹窗**：13 家国内服务商下拉（默认仅显示已配置的智谱清言/硅基流动，可切「全部国内」）、密钥输入、明文/密文切换、添加/删除槽位、余额刷新。
  - **AI 对话弹窗**：气泡消息流、文本换行 `wrap_chat_text`、输入框、发送/清空，以及可选的「接口地址 / API Key / 模型」高级配置折叠区。
  - **股票添加/搜索弹窗**：代码或名称搜索（东方财富接口）、直接输入 `sh600519` / `00700` / `AAPL`。
  - **K 线弹窗 `draw_stock_kline_modal`**：分时/日K/周K/月K/年K 切换、前一只/后一只、重试；均线、最高/最低价标注。
  - **分时图弹窗 `draw_intraday_modal`**、**五档盘口 `draw_order_book_panel`**（买卖五档、委比、量价分布条）。
  - **预警编辑弹窗**：价格上限、价格下限、涨幅上限、跌幅下限四个输入框。
- 所有弹窗具备键盘焦点切换（Tab/点击聚焦）、文本光标闪烁、Backspace/Enter/Esc、中文输入、点击遮罩关闭。
- `draw_configured_ai_header` / `draw_configured_ai_page`：智谱清言页头 + 四张余额卡 + 近期用量区域（配合 `ai_view.rs`）。

### 3. `src/ai/api_key.rs`（1,455 行）—— API Key 与余额中心
- `ApiProvider::ALL` 共 **13 家国内服务商**（智谱清言置顶）：智谱清言、硅基流动、DeepSeek、月之暗面、通义千问、百度文心、豆包、MiniMax、阶跃星辰、百川、零一万物、腾讯混元、商汤日日新。
- 每家含：key、显示名、短名、短标签、是否国内、对话 `chat_base_url`/`chat_model`、控制台 `dashboard_url`。
- 多槽位存储（每服务商最多 3 个 Key，`MAX_SLOTS_PER_PROVIDER = 3`），激活槽位切换、新增/删除槽位、Key 本地保存（`root_dir()`，带模糊显示开关 `set_blur_enabled`）。
- `configured_providers()` / `is_provider_configured()` / `configure_provider()` / `remove_provider()`：仅列出用户真正配置过的服务商。
- `ApiKeyQuotaManager`：后台定时抓取余额并发布 `ApiBalanceState`（余额、累计充值、赠送额度、累计消耗、重置时间、更新时间、错误信息等 `BalanceWindow`）；支持手动 `request_refresh` 与版本号。
- 配额抓取通过 `src/ai/winhttp.rs`（本版增加了环境变量代理支持，便于国内网络环境/代理）。

### 4. `src/ai/chat.rs`（383 行）—— AI 对话
- `ChatConfig { base_url, model, api_key }`：`from_api_provider()` 直接复用已配置服务商的 Key 与内置接口/模型（无需重复填）。
- `send_chat()` 走 OpenAI 兼容 `/chat/completions`，校验 transport 安全；消息历史 `chat_history.json` 本地持久化。
- `ChatManager` 后台线程异步发送，`ChatSession` 快照；`configure()` / `configure_now()` 支持热切配置。

### 5. `src/sys/folder_player.rs`（668 行）—— 本地曲库播放器
- 基于 `rodio 0.21`：扫描目录递归识别音频（mp3/flac/wav/ogg/m4a/aac/wma/opus 等），也支持拖入单个文件/文件夹动态追加（`EnqueuePaths`、`normalize_music_drop_target`、`expand_music_sources`）。
- 控制消息 `PlayerMsg`：PlayPause / Next / Previous / Seek / PlayIndex / SetLibraryDir / EnqueuePaths / ClearQueue / SetVolume / ToggleRepeat / Tick。
- 循环模式 `RepeatMode`：列表循环 / 单曲循环 / 随机（`ToggleRepeat`）。
- 音量持久化、断点续播（`save_resume` / `load_resume`）、曲目来源列表持久化（`save_sources` / `load_sources`）。
- `Seek` 优先 `try_seek` 原地跳转，失败回退重开并从偏移开始；**设置变更时若曲库目录未变不重载**（修复切换语言/改设置导致暂停）。

### 6. `src/sys/stock.rs`（1,851 行）—— 股票行情引擎
- 自选股 `WatchStock`：代码规范化（`sh600519`/`sz000001`/`hk00700`/`usAAPL`）、名称回填、四类预警阈值（价上限/价下限/涨幅上限/跌幅下限）+ 触发状态。
- 行情 `StockQuote` / `StockQuotes` 批量刷新，支持 A 股/港股/美股；搜索：`search_eastmoney`、代码或名称匹配评分、Unicode 转义解码。
- K 线 `KlinePeriod::{Intraday, Day, Week, Month, Year}`（东方财富 `klt` 101/102/103/106），按周期只取所需年份控制响应体。
- 分时走势、五档盘口 `OrderBook` 解析；预警触发检测（复位条件：价格回到阈值内）。

### 7. `src/sys/memo.rs`（442 行）—— 备忘录数据层
- `Memo { id, text, year, month, day, done, reminder: Option<HH:MM>, repeat: RepeatMode }`，`MAX_MEMO_CHARS = 180`。
- 存储 `MemoStore`（原子写入 `save_atomic`、失败回滚与错误提示、按日期查询、新增/删除/完成切换/改时间）。
- 重复模式 `Once` / `Daily`；提醒时间格式化 `time_label()`。

### 8. `src/overlays/memo_dialog.rs`（1,101 行）—— 独立备忘录窗口
- Win32 独立弹窗（440×424）：新增/编辑/详情/删除四种形态，内容输入、提醒时间输入（支持键盘数字与冒号自动补全）、重复切换、完成按钮、关闭。
- 中文输入、光标定位与换行测量（DWrite）、按钮命中区；事件 `MemoDialogEvent`。
- 与日历弹窗、备忘录页、桌面通知联动。

### 9. `src/sys/alarm.rs`（77 行）—— 提醒铃声
- 5 种预设：`chime`、`bell`、`notify`、`tada`、`alert`（内置 WAV 资源），`play_timer_alarm()` 异步播放，供定时提醒/备忘录到点提醒使用。

### 10. `src/sys/lunar.rs`（114 行）—— 农历与节气
- 基于 `lunar-lite`（astronomical 特性）：公历转农历（年月日、闰月）、生肖、天干地支、节气、传统节日，供时钟/日历弹窗显示（如「冬月初五 · 节气」）。

### 11. `src/sys/light_player.rs`（114 行）—— 清音播放器（LightPlayer2）管道
- 命名管道 `\\.\pipe\LightPlayerControl` 行协议：`status/play/pause/toggle/next/prev/stop`；解析返回 JSON（状态/标题/歌手/专辑/进度/时长/封面路径）。
- 播放器离线时全部返回 `None/false`，由上层回退系统媒体会话或本地曲库播放器。

### 12. `src/sys/everything.rs`（226 行）—— Everything 全盘搜索
- 通过 `libloading` 动态加载 Everything SDK DLL；不可用时静默降级；`search(query, max)` 返回文件名+全路径，供搜索页显示 `FILE` 结果并支持直接打开。

### 13. `src/sys/print_queue.rs`（158 行）—— 清理打印队列
- 枚举打印机、逐台取消任务（`SetJob` 取消 + 清空）、返回成功/总数；供系统监视器「清除打印队列」使用。

### 14. `src/sys/desktop.rs`（40 行）—— 显示桌面
- `show_desktop()` 封装（切换桌面/最小化全部窗口），快捷键 `HOTKEY_SHOW_DESKTOP` 使用。

---

## 三、改动文件（24 个）

| 文件 | 增/删行 | 主要改动 |
|---|---|---|
| `Cargo.toml` | +6 | 新增 `libloading`、`lunar-lite`、`rodio`；windows 启用 `Devices_Geolocation`、`Win32_Globalization`、`Win32_Graphics_Printing` |
| `Cargo.lock` | 更新 | 上述依赖带来的锁定更新 |
| `src/ai/analytics.rs` | +63 / -3 | `AiActivityRange` 新增 `TenDays`、`FifteenDays`；`USAGE_DAYS`（1/7/10/15/30 天）、`COMPUTE`（含 1Y）；`days()`、标签 `10D`/`15D`；按新窗口生成柱状标签 |
| `src/ai/mod.rs` | +2 | 注册 `api_key`、`chat` 模块 |
| `src/ai/quota.rs` | +2 / -2 | 更新时间改用 `format_local_clock(system_uses_24h())`（跟随 24 小时制） |
| `src/ai/winhttp.rs` | +46 / -11 | 支持 `HTTPS_PROXY/HTTP_PROXY` 环境变量代理：`env_proxy()`、`parse_proxy_value()`、`WINHTTP_ACCESS_TYPE_NAMED_PROXY` |
| `src/config.rs` | +95 | 新增 `AppLang`、`HourFormat` 枚举；`AppConfig` 新增 12 个配置字段（见第五节）及默认值/夹取 |
| `src/dock/mod.rs` | +161 / -8 | Dock 栏内置股票小组件：横向/竖向布局槽位、名称/价格/涨跌幅绘制与配色（红涨绿跌）、悬停提示、点击展开灵动岛股票页；`OpenStockWidget` 动作 |
| `src/gfx/dcomp.rs` | +3 | `draw_text` / 文本绘制入口接入 `i18n::display()`，实现全局绘制时自动翻译 |
| `src/island/ai_view.rs` | +62 / -8 | AI 页高度 `AI_EXPANDED_H` 450→236；新增最近用量条 `draw_ai_usage_row`（1/7/10/15/30 天）；金额/Token 紧凑格式化 `format_spend_usd`、`format_compact_tokens` |
| `src/island/mod.rs` | +934 / -113 | 灵动岛核心改动（详见第四节） |
| `src/island/weather_view.rs` | +43 / -9 | 温度改 `f64` 显示；风速/单位走 `tr!()`；Open-Meteo 的 `AM/PM` 日出时间在中文下转 24 小时制 `display_sunrise_label`；周最低/最高温按浮点计算；天气页文案接入汉化 |
| `src/main.rs` | +1,375 / -36 | 主程序集成（详见第四节） |
| `src/overlays/clock_popup.rs` | +531 / -160 | 大幅重构：农历/节气显示、备忘录日历（按日期显示条目、点击日期打开编辑窗 `set_open_editor_on_date`）、提醒时间+重复频率输入、备忘增删改、与 `memo`/`lunar` 联动；保留原有时钟/日历能力 |
| `src/overlays/mod.rs` | +1 | 注册 `memo_dialog` |
| `src/overlays/settings_popup.rs` | +354 / -29 | 设置页新增（详见第四节） |
| `src/overlays/spotlight.rs` | +19 / -2 | 搜索接入 Everything 文件结果（`OpenFile`）；网页搜索默认从 Google 改为**百度** |
| `src/overlays/stats_popup.rs` | +199 / -68 | 系统监视器：进程行结束按钮、二次确认条（`KillProcess(Vec<u32>)` / `CancelKill` / `pending_kill`）、打印队列按钮（`ClearPrintQueue`）、任务管理器/资源监视器按钮保留并补汉化 |
| `src/sys/brightness.rs` | +1 / -1 | `try_update` → `fetch_update`（适配新 Rust 工具链编译） |
| `src/sys/media.rs` | +57 / -4 | `MediaSnapshot` 增加 `track_list`、`current_index`、`repeat_mode`；`start(player_path)` 支持指定播放器；数据源优先级：FolderPlayer/LightPlayer 管道 → GSMTC 系统媒体会话；`dispatch_command` 带播放器路径；新增 `MediaCommand::LaunchPlayer` |
| `src/sys/mod.rs` | +9 | 注册 `alarm`、`desktop`、`everything`、`folder_player`、`light_player`、`lunar`、`memo`、`print_queue`、`stock` |
| `src/sys/qr_transfer.rs` | +1 / -1 | `try_update` → `fetch_update`（编译适配） |
| `src/sys/stats.rs` | +62 / -5 | `ProcessMemoryRow` 增加 `pids: Vec<u32>`（同名多进程聚合）；新增 `terminate_processes()`；时钟改用 `format_local_clock(effective_uses_24h())`，新增 `HOUR_FORMAT_OVERRIDE`、`set_hour_format`、`system_uses_24h`/`effective_uses_24h` |
| `src/sys/weather.rs` | +1,110 / -174 | 中国天气网优先的数据层（详见第四节） |

---

## 四、按功能域梳理：我们新增/修改了什么

### A. 汉化与语言切换（原版完全没有）
1. **全局翻译层**：`src/gfx/dcomp.rs` 的文本绘制统一调用 `i18n::display()`，所以所有通过绘制 API 渲染的界面文字自动翻译；1,433 条词条 + 35 条动态模板 + 未命中回退英文。
2. **语言设置**：设置 →「语言与定时器」卡片新增 `Language` 项（跟随系统 / 中文 / English），`AppLang` 持久化到配置，切换即时生效（无需重启，且不再暂停正在播放的音乐）。
3. **24 小时制**：`HourFormat`（跟随系统 / 24 小时 / 12 小时），全部时间显示（灵动岛时钟、系统监视器、AI 用量更新时间、日历/闹钟等）统一走 `format_local_clock(effective_uses_24h())`；原版只有系统默认一种行为。
4. **天气页清零英文**：体感温度、湿度、风力、风速单位（km/h、mph）、紫外线、日出、更新于、刷新中、7 天预报、选择城市、最高/最低 `H:/L:`、天气状况中文映射、风向/空气质量等级等全部汉化；中文下日出时间自动 24 小时制。
5. **AI 页清零英文**：TOKENS/PROMPTS/TOOL CALLS/SPEND/Activity/TODAY/QUOTA/WEEKLY QUOTA/Account、服务商名称、余额卡（可用余额/累计充值/赠送额度/累计消耗）、近期用量标签、空态提示等。
6. **设置页补全**：`Follow Display`→跟随显示器、`App Badges`→应用角标、`Click Multi-Window Exposé`→点击多窗口调度、`Battery Health`→电池健康、`Start Button`→开始按钮、`File Converter`→文件转换、`Status Ticker`→状态滚动条、`LANGUAGE & TIMER`→语言与定时器、`DISPLAY MODE`→显示模式、`Mode`→模式、四项显示模式（扩展/复制/仅本机/仅副屏）、自动清理分类短标签（教育/创意/聊天/游戏等）及 `Merge`、`Replace`、`MATCHES` 等。
7. **其他界面**：电池页、转换器页、二维码传文件、系统监视、剪贴板、托盘菜单、搜索框提示、日程分类、文件选择对话框标题、更新提示等全部补译。
8. **农历**：日历/时钟显示农历日期、节气、传统节日、生肖与干支（原版无）。

### B. 灵动岛交互（大量改动）
1. **点击外部自动隐藏**：新增全局低层鼠标钩子 `spawn_outside_click_hook`（`WH_MOUSE_LL`），左键落在 `ChalzDock.exe` 进程窗口之外的任意位置时，向主线程发送 `WM_CHALZDOCK_OUTSIDE_CLICK`，自动收起全部弹窗（设置、开始菜单、搜索、剪贴板、运行、托盘、音频、时钟、备忘录、系统监视器、应用菜单、预览、窗口切换、堆叠、自定义弹窗等）并收回展开态。
2. **仅标题栏可拖动**：新增 `is_window_drag_zone(x, y)` —— 展开/弹窗时仅顶部标题栏区域允许拖动窗口；内容区、按钮、输入框、滑块不触发移动；收缩状态不允许拖动；弹窗标题栏也可拖，控件优先命中。原版是按下任意位置即可拖。
3. **键盘输入与焦点修复**：新增 `spawn_island_paste_hook`（`WH_KEYBOARD_LL`）与焦点兜底：弹窗打开时抢前台焦点（`AllowSetForegroundWindow`、`SwitchToThisWindow`、`BringWindowToTop`、`SetForegroundWindow`），若焦点仍被前台窗口占住则把可打印字符/Backspace/Enter/Esc/Ctrl+V 转发给灵动岛；忽略 Ctrl+Alt+V（原版剪贴板热键）；`WM_PASTE` 与 `WM_KEYDOWN` 中的 Ctrl+V 均处理。解决 Key 输入框、股票代码框、AI 对话框输不进内容的问题。
4. **收缩播放条进度背景**：播放中且收缩为小条时，按播放百分比在岛左侧填充浅蓝色半透明进度底色（如 30% 即左侧 30% 变浅蓝），文字与按钮保持可见；进度由 `position_secs + sampled_at` 实时推算，暂停停止推进，切歌归零。
5. **收缩播放条三按钮**：封面/歌名/歌手右侧新增「上一首 ◀◀」「播放/暂停」「下一首 ▶▶」三个胶囊按钮，直接可点，无需展开。
6. **媒体进度条/音量条丝滑拖动**：按住进度条/音量条捕获鼠标（`SetCapture`），移动时实时预览/实时改音量（`media_drag_preview`），松手才提交 Seek 或 SetVolume；拖动期间不会误拖窗口；滑块命中高度加大（约 21/22px），悬停/拖动时圆点放大。
7. **媒体页布局优化**：曲目列表上移到控制区下方（`ctrl_y + 46`），行高 21，恢复 `i/max / total` 计数行，列表可鼠标滚轮滚动（`on_wheel`、`music_list_hit`、`music_list_max_start`）；循环模式按钮放到上一首左侧。
8. **新页面**：`IslandPage` 从 14 页增至 16 页，新增 `Memo`（备忘录）与 `Stock`（股票）；Hub 磁贴与详情页路由支持新页面；折叠小条与 Hub 副标题显示 `智谱清言 · 余额`。
9. **入口动作**：`OpenCalendar`、`MediaToggleRepeat`、`OpenAiConfigDialog`、`RefreshApiBalances`、`OpenAiChatDialog`、`AiChatClear`、`StockAddDialog`、`StockRefresh`、`StockClearSelectedMemos`、`CustomDeleteSelectedMemos`、`CustomAddApiKey`、`CustomRefreshApiBalances`、`CustomOpenAiChat` 及完整弹窗字段动作（Key/价格/涨幅/跌幅/下拉/服务商筛选/K 线切换/聊天配置与发送）。

### C. 天气（`src/sys/weather.rs` 重写数据层）
1. **中国天气网为主数据源**：新增 `fetch_china_weather`（实时观测 + 7 天预报 + 生活指数/紫外线/湿度/风等）、`fetch_china_hourly`（逐小时）；天气页来源显示「中国天气网」。
2. **Open-Meteo 降级为备用**：只有中国天气网失败时才回退 `fetch_open_meteo_weather`。
3. **城市站点解析**：内置国内主要城市与北京各区站点表 `china_station`；未收录城市通过 `toy1.weather.com.cn/search?cityname=` 动态解析站点编码并缓存（`resolve_china_station_code`、`china_station_code_by_search`），过滤景点/镇并按名称+省份+城市级别评分。
4. **定位**：`windows_device_location()` 通过 Windows 地理位置 API 获取实际坐标；无权限时回退 IP 定位/默认城市。
5. **解析器**：`parse_china_official_payload`、`extract_js_object`、`china_temp`、`china_wind_kmh`、`china_weather_code_label`、`map_china_condition`、`official_forecast_iso`；温度统一 `f64` 并保留 1 位小数（`fmt_temp`、`format_temp`、`round_temp1`）；`uv_category` 紫外线等级；`WeatherSource` 来源枚举。
6. 新增并保持通过多项单测：中国天气网解析一致性、温度范围夹取、中文天气映射、站点解析、Windows 定位等。

### D. AI 配置与余额
1. **去除国外服务商**：原顶部 Claude / ChatGPT 与 OAuth 统计从 AI 配置页移除；只保留并展示国内 13 家服务商，已配置的「智谱清言」「硅基流动」固定置顶显示。
2. **Key 管理**：`ApiKeyStore` 多槽位（最多 3 个/服务商）、激活切换、删除、明文/密文切换、Key 添加弹窗（支持下拉选服务商、仅常用/全部国内过滤）。
3. **AI 页重做**（智谱清言页头）：
   - 四张余额卡：**可用余额**（如 ¥7.37）、**累计充值**（¥10.00）、**赠送额度**（¥0.00）、**累计消耗**（¥2.63）；
   - 近期用量条：**1 / 7 / 10 / 15 / 30 天**（`AiActivityRange` 新增 10 天、15 天窗口，`USAGE_DAYS` 驱动）；
   - 定时（含点击刷新）抓取各服务商余额并发布快照；`RefreshAi`/`RefreshApiBalances` 即时刷新；
   - 原版令牌/对话/工具调用/花费四项及 Claude/ChatGPT 卡片不再显示。
4. **AI 对话**：直接复用已配置服务商的 Key、接口、模型（智谱：`open.bigmodel.cn/api/paas/v4` + `glm-4-flash`；硅基流动：`api.siliconflow.cn/v1` + `Qwen/Qwen2.5-7B-Instruct` 等），无需重复填写；支持历史记录、清空对话、在弹窗内折叠修改 base_url/model/key。

### E. 备忘录与提醒
1. `src/sys/memo.rs` 数据层 + `src/overlays/memo_dialog.rs` 独立编辑窗口 + 灵动岛「备忘录」页 + Hub 磁贴。
2. 日历弹窗集成：按日期显示备忘条目，点击条目打开详情；点击日期直接打开编辑窗口（`set_open_editor_on_date`）；支持提醒时间 `HH:MM`、重复（单次/每天）、完成状态。
3. 到点提醒：主循环每 5 秒轮询 `poll_memo_reminders`，到期发桌面 toast（`post_reminder_toast`），并可播放提醒铃声。
4. 铃声与开关（设置 → 语言与定时器）：`timer_alarm_enabled` 开关、`timer_alarm_flash` 闪烁开关、`timer_alarm_sound` 5 种铃声（Chime/Bell/Notify/Tada/Alert）。
5. 数据持久化：原子写入、读失败提示；支持多选删除（日历/列表）与清空所选。

### F. 股票
1. `src/sys/stock.rs` 行情与 K 线引擎（东方财富数据源）：自选股增删、搜索添加（代码/名称）、现价/涨跌幅/涨跌额、红涨绿跌。
2. 灵动岛「股票」页：列表展示、列宽铺满、字号加大、顶部刷新、添加、删除；底部/行内显示涨跌统计。
3. 走势与盘口：分时图、K 线（分时/日K/周K/月K/年K）弹窗、五档盘口面板。
4. 预警：价格上/下限、涨幅上/跌幅下四个阈值，触发与复位逻辑；触发时提醒。
5. Dock 栏股票小组件：`summarize_dock_stock_widget`、横向/竖向两种布局、点击从 Dock 直接展开灵动岛股票页（`expand_to_stock`）。
6. 设置 → Live Widgets 新增「Stocks」位置选项（灵动岛/停靠栏/隐藏），对应配置 `widget_stock`。

### G. 系统监视器
1. 进程行新增「×」结束按钮：同名进程按 PID 聚合（`ProcessMemoryRow.pids`），一次结束该名称全部 PID（`terminate_processes`）。
2. 二次确认条：点击 × 先出现确认条（显示进程名，`End` 确认 / `Cancel` 取消），防止误杀（`pending_kill`、`clear_pending_kill`）。
3. 新增「清除打印队列」按钮（`ClearPrintQueue` → `print_queue::clear_print_queue`），保留「任务管理器」「资源监视器」入口（`OpenTaskManager` / `OpenResourceMonitor`）。
4. 内存/CPU 排行、时钟显示接入 24 小时制与汉化。

### H. 搜索（Spotlight）
1. 接入 Everything SDK：输入即显示全盘文件结果（文件名 + 完整路径 + `FILE` 徽标），回车打开（`SpotlightAction::OpenFile`）；SDK 不可用时无感降级。
2. 网页搜索从 Google 改为**百度**（`Search Baidu for "…"` / `Search Baidu`）。

### I. 设置页新增项
- 「语言与定时器」新卡片（位于原页面底部/滚动区）：
  - `Language`：跟随系统 / 中文 / English；
  - `Clock Format`：跟随系统 / 24 小时 / 12 小时；
  - `Alarm Sound`：提醒铃声开关；
  - `Flash`：提醒时闪烁开关；
  - `Ringtone`：Chime / Bell / Notify / Tada / Alert 五档。
- 「实时小组件 / LIVE WIDGETS」从 6 行扩到 8 行：新增 `Memo`、`Stocks` 两个位置选项（灵动岛 / 停靠栏 / 隐藏）。
- 「音乐库」新行：显示当前目录（默认音乐文件夹，`music_library_dir`）、`Browse` 选择目录、`Clear` 清除；可浏览并选择本地音乐目录。
- 原设置页所有英文文案均接入汉化；新增 `SetAppLanguage`、`SetHourFormat`、`SetWidgetMemo`、`SetWidgetStock`、`ToggleTimerAlarmEnabled`、`ToggleTimerAlarmFlash`、`SetTimerAlarmSound`、`BrowseMusicLibraryDir`、`ClearMusicLibraryDir` 等动作。

### J. 音乐播放（媒体链路）
1. `src/sys/media.rs`：`MediaSnapshot` 增加 `track_list`、`current_index`、`repeat_mode`；数据源优先级：LightPlayer 管道（清音播放器，若有曲目）→ FolderPlayer 本地曲库 → Windows GSMTC 系统媒体会话。
2. `src/sys/light_player.rs`：直连清音播放器本地命名管道，支持 status/play/pause/toggle/next/prev/stop 及完整状态解析。
3. `src/sys/folder_player.rs`：内置本地曲库播放器（见第二节第 5 条），支持拖入文件/文件夹入队、切歌、循环/单曲/随机、断点续播、音量记忆。
4. 切换语言/改设置不再重载曲库导致暂停（`reload_library` 检测目录未变直接跳过；`main.rs` 仅在 `music_library_dir` 真变化时通知播放器）。
5. 播放器相关动作路由：`MediaPrev` / `MediaNext` / `MediaToggle` / `MediaSeek` / `SetVolume` / `ToggleMute` / `LaunchPlayer`。

### K. 其他适配与修正
- `src/sys/brightness.rs`、`src/sys/qr_transfer.rs`：`AtomicU32::try_update` → `fetch_update`，适配新版 Rust 工具链（原版代码在新编译器下报错）。
- `src/ai/winhttp.rs`：新增 HTTP(S) 环境变量代理支持，解决国内网络访问 AI 接口的问题。
- `src/main.rs`：整合上述钩子、设置事务（语言/小时制/铃声/小组件位置/曲库目录即时应用）、备忘录窗口创建与事件处理、外部点击收起、媒体拖拽与命令路由、AI 弹窗与对话、股票行情刷新定时器、天气刷新等。
- 注释与标识：新增 `WM_CHALZDOCK_OUTSIDE_CLICK`、`WM_CHALZDOCK_ISLAND_PASTE`、`ISLAND_MODAL_ACTIVE`、`ISLAND_ISLAND_HWND` 等；`GLOBAL_SHORTCUT_SPECS` 扩展（含显示桌面 `HOTKEY_SHOW_DESKTOP`）。

---

## 五、新增配置字段（`AppConfig`，均带 `#[serde(default)]` 向后兼容）

| 字段 | 类型 | 默认值 | 用途 |
|---|---|---|---|
| `language` | `AppLang` | `Auto`（跟随系统） | 界面语言 |
| `hour_format` | `HourFormat` | `Auto`（跟随系统） | 12/24 小时制 |
| `island_expand_hide_delay_ms` | `u32` | `2500`（夹取 0–8000） | 展开自动收起延迟 |
| `island_offset_x` | `Option<i32>` | `None` | 灵动岛水平位置记忆 |
| `island_offset_y` | `Option<i32>` | `None` | 灵动岛垂直位置记忆 |
| `widget_memo` | `WidgetPlacement` | `Island` | 备忘录小组件位置 |
| `widget_stock` | `WidgetPlacement` | `Island` | 股票小组件位置 |
| `timer_alarm_enabled` | `bool` | `true` | 提醒铃声开关 |
| `timer_alarm_flash` | `bool` | `true` | 提醒闪烁开关 |
| `timer_alarm_sound` | `String` | `"chime"` | 提醒铃声（chime/bell/notify/tada/alert） |
| `light_player_path` | `Option<String>` | `None` | 清音播放器路径 |
| `music_library_dir` | `Option<String>` | `None`（默认音乐文件夹） | 本地曲库目录 |

> 配置读取兼容旧版配置：缺少这些字段时使用默认值，不会损坏原有设置。

---

## 六、保持原版不变的部分

- 应用主体架构、Dock 栏放大/停靠/窗口切换、Exposé、堆叠、应用菜单、托盘、图标提取。
- 剪贴板历史、Shelf 文件架、文件转换器、OCR、二维码传输、屏幕使用时间、电池健康、状态滚动条、通知中心、专注/计时器等原有模块。
- 窗口玻璃效果/主题/动画/布局编辑/自动清理等原设置项的逻辑（仅补了中文和 24 小时制显示）。
- 原有单元测试（除补译/新增模块的测试外）；上游 `docs/`、`assets/`、`site/` 内容未改。

---

## 七、构建与产物

- 新增依赖后需联网或离线缓存构建：`cargo build --release --offline`。
- 安装路径：`C:\Program Files\ChalzDock\ChalzDock.exe`；归档产物：`编译产物\ChalzDock-v1.9.2-zh-最终版.exe`。
- 旧版本缺陷说明：工作目录中遗留的 `ChalzDock-v35.exe` 等旧归档仍为 1.5.2 二次开发版，请始终从 Program Files 启动，避免旧进程占用单实例互斥量导致新版本看起来没生效。
