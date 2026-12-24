# 跨平台信创桌面便签与剪贴板效率工具 — 软件开发需求文档 (PRD & 架构规范)

> **文档用途**：本文档可直接作为 AI 辅助开发的上下文规范。请严格遵循文档中的技术栈选型、跨平台隔离架构、X11/Wayland 兼容策略及离线零依赖打包要求进行代码实现。

---

## 1. 项目概述

### 1.1 产品定位
一款专为**信创办公环境（银河麒麟 KylinOS V10/V11、统信 UOS V20/V25 等）**及**通用桌面（Windows、Linux）**打造的轻量级、纯离线桌面效率工具。
软件以**“桌面小便签”**为视觉载体，以**“剪贴板历史”**为核心引擎，深度集成公文与内网办公高频微工具，解决信创生态下桌面效率软件匮乏、系统自带工具简陋、内网无法使用在线服务等痛点。

### 1.2 核心设计原则
* **纯离线、零联网**：所有功能（数据处理、计算、提醒、二维码、OCR 等）均在本地闭环完成，不请求任何外部服务器，满足党政、国企内网安全合规要求。
* **真·零系统依赖**：不依赖目标机器预装 Python、WebKitGTK、高版本 glibc 或特定桌面组件，离线双击/解压即用，绝不弹窗报“缺 lib”。
* **极轻量、低占用**：常驻后台内存占用低、启动快，在低配国产化硬件（飞腾、鲲鹏、龙芯、兆芯等）及国产显卡（景嘉微、飞腾 X100）上稳定不黑屏。
* **X11 满血，Wayland 优雅降级**：架构层提前隔离显示协议差异，避免在 Wayland 环境下出现静默失效、截屏黑屏或崩溃。

---

## 2. 技术栈选型与离线零依赖架构

### 2.1 核心技术栈（确定方案）
* **开发语言**：Python 3.11
* **GUI 框架**：**PySide6 (Qt 6.8) + Qt Widgets + QSS**
  * **为什么放弃 Rust + Tauri v2**：Tauri v2 强依赖系统 `libwebkit2gtk-4.1-0` 和较新 `glibc`，在统信 UOS V20（Debian 10 底座）和早期银河麒麟 V10（Ubuntu 20.04 底座）的离线环境中极易因缺库无法安装。
  * **为什么选 Qt Widgets 而非 QML**：Widgets 默认走纯 CPU 光栅绘制，天然免疫国产显卡的 OpenGL/Vulkan 驱动黑屏与闪烁问题；同时砍掉 QML/QtQuick 模块可大幅缩减包体积（目标控制在 40–60MB）和内存占用（40–70MB）。
  * **生态红利**：银河麒麟（UKUI）和统信 UOS（DDE）原生基于 Qt 生态，对中文输入法、高分屏缩放、系统托盘兼容度最高；且 V2.0 可无缝嫁接 `RapidOCR_onnx` 离线识字引擎。
* **本地存储**：Python 内置 `sqlite3`（结构化数据）+ 本地文件目录（剪贴板图片）。

### 2.2 离线“零缺库”打包与审计规范（复用 Umi-OCR-Linux-ARM64 经验）
通过**一套 Python 源码 + 自动化构建脚本**，产出各平台独立免环境安装包：

1. **Linux 端（ARM64 / x86_64）底层基建**：
   * **依赖来源**：禁止直接使用高版本 GLIBC 的 PyPI 轮子。统一采用 **`conda-forge` 的 `pyside6 6.8 + qt6-main`** 搭配 **GLIBC 2.17 基线的便携式 Python 3.11**，确保单包通吃 UOS 20/V25 与银河麒麟 V10/V11。
   * **动态库隔离策略**：
     * 原生复用宿主机的 `glibc`、`libGL/libEGL`、`libfontconfig`（避免与宿主显卡驱动冲突）。
     * 将高版本 `libstdc++.so.6` 放入独立 `.libs_cpp/` 目录，启动脚本检测宿主机版本不足时才按需挂载 `LD_LIBRARY_PATH`，并保留 Debian 10 XCB 回退库。
   * **启动脚本环境净化**：
     * 启动前必须清理宿主机 `QT_QPA_PLATFORMTHEME` 等环境变量，防止系统自带 Qt5 主题插件导致 Qt6 崩溃。
     * 预留 `--software` 命令行参数（强制软件渲染兜底）。
   * **自动化 ELF 审计**：构建流水线必须包含 ELF 依赖审计脚本，自动扫描所有 `.so` 的目标架构、`GLIBC`/`GLIBCXX` 版本上限及 `DT_NEEDED` 闭包，审计通过方可发版。
   * **分发形态**：同时提供绿色解压版 `.tar.gz` 与无依赖空壳 `.deb` 包（将自包含目录释放至 `/opt/<app_name>/`，`control` 中 `Depends` 留空或仅声明最基础系统库，并自动部署 `.desktop` 图标）。
2. **Windows 端（x64）**：
   * 使用便携式 Python Embeddable + PySide6 打包为免安装绿色 `.zip` 或单文件安装包。

---

## 3. X11 与 Wayland 双模兼容规范（核心架构约束）

Linux 信创环境正处于 X11（存量主力：麒麟 V10 SP1 / UOS V20）向 Wayland（新版本：openKylin 2.0 / 麒麟 V11 / UOS V25）过渡期。**所有涉及系统底层交互的模块必须在开发初期抽象至 `platform_adapter/` 目录，严禁将 X11 逻辑散落在 UI 层。**

### 3.1 运行环境探测
程序启动时自动检测环境变量 `XDG_SESSION_TYPE` 与 `WAYLAND_DISPLAY`，初始化对应的适配器实例：
* `WindowsAdapter`
* `LinuxX11Adapter`
* `LinuxWaylandAdapter`

### 3.2 关键能力在 X11 / Wayland 下的实现与降级矩阵

| 核心能力 | Windows / Linux X11 实现 | Linux Wayland 正规解法与降级策略 |
| :--- | :--- | :--- |
| **1. 后台剪贴板监听** | `QApplication.clipboard().dataChanged` 信号 + 轻量级定时轮询兜底（防部分桌面信号丢失） | 标准 Wayland 禁止失焦窗口读剪贴板。适配器优先调用内置打包的轻量级 **`wl-paste --watch`** 子进程（走 `wlr-data-control` / `ext-data-control` 协议）；若宿主机合成器不支持，则在界面明确提示“仅在窗口激活时同步”，绝不静默失效。 |
| **2. 全局快捷键呼出** | Windows 使用 Win32 `RegisterHotKey`；Linux X11 使用 `python-xlib` 抓取全局热键 | **全平台通用兜底方案**：程序采用单实例模式（`QLocalServer` / `QLocalSocket`），支持命令行参数 **`--toggle`** 瞬间唤醒/隐藏主窗。Wayland 下在设置页提供一键复制命令，引导用户绑定到系统“设置 → 快捷键”（同时预留 `org.freedesktop.portal.GlobalShortcuts` D-Bus 接口）。 |
| **3. 屏幕贴边自动隐藏 & 记忆位置** | `FramelessWindowHint` + `WindowStaysOnTopHint` + 监听窗口坐标 `pos()`/`move(x, y)` 实现边缘吸附缩回 | Wayland 禁止应用获取全局坐标与主动 `move()`。V1.0 检测到 Wayland 会话时，**自动禁用“贴边自动隐藏”选项**，在 UI 旁展示说明文案，自动切换为“系统托盘 + 快捷键呼出”模式（后续版本可按需评估 `layer-shell-qt` 插件）。 |
| **4. 截图 / 截图 OCR (V2.0)** | `QScreen.grabWindow(0)` 抓取全屏并绘制遮罩框选 | 严禁调用 `grabWindow(0)`（必黑屏）。改走标准 D-Bus 接口 **`org.freedesktop.portal.Screenshot`**（由系统授权截图）或调用系统自带截图工具 / `grim` 兜底。 |
| **5. 点击条目自动粘贴** | 可选开启：写入剪贴板后模拟 `Ctrl+V` 注入焦点窗口 | Wayland 禁止跨窗口注入按键。自动降级为“点击条目写入剪贴板并隐藏主窗，由用户手动 `Ctrl+V`”，并在设置页隐藏“自动粘贴”开关。 |
| **6. 系统托盘与通知** | `QApplication` + `QSystemTrayIcon`（避免使用 `QGuiApplication` 导致 Linux 托盘菜单失效） | 走标准 `StatusNotifierItem` 协议与 `org.freedesktop.Notifications` D-Bus 桌面通知，X11/Wayland 均原生可用。 |

---

## 4. 窗口形态与核心交互设计

软件支持 **3 种核心运行状态**，可在不同状态间无缝切换：

1. **状态一：桌面小便签模式（主工作态）**
   * 无系统厚重标题栏，圆角卡片样式（QSS 驱动），支持自定义主题色（米黄、浅灰、暗黑、护眼绿）与窗口透明度（50%~100%）。
   * 支持自由拖拽、边缘缩放、**窗口置顶（Pin）**开关。
   * 顶部极简 Tab 导航：**[剪贴板]** | **[便签/待办]** | **[常用短语]** | **[工具箱]**。
2. **状态二：屏幕贴边自动隐藏（X11 / Windows 专属增强态）**
   * 拖拽至屏幕左/右/顶边缘时自动吸附，缩进为一条 4~6px 半透明感应条；鼠标悬停平滑滑出，移出后延迟 0.5 秒自动缩回。
3. **状态三：最小化至系统托盘（静默后台态）**
   * 点击最小化/关闭按钮隐藏主窗，托盘图标常驻，后台持续监听剪贴板与定时提醒。
   * 支持单击托盘图标呼出/隐藏主窗，右键弹出快捷菜单（显示主窗、暂停监听、偏好设置、退出）。

---

## 5. 功能需求详述

### 5.1 核心模块一：剪贴板历史引擎 (V1.0)
* **自动捕获**：支持纯文本、富文本（自动提取纯文本预览）、图片（截图/复制的图片）、文件路径。
* **去重与容量**：基于内容哈希（SHA256）去重，重复复制相同内容自动置顶更新时间；支持配置最大保留条数（默认 500 条）或过期天数。
* **检索与筛选**：顶部实时关键词搜索框，支持按类型过滤（全部 / 文本 / 图片 / 收藏）。
* **快捷操作**：单击复制回剪贴板、收藏/置顶（不被自动清理）、删除单条、一键“暂停监听”（隐私保护）。

### 5.2 核心模块二：剪贴板联动微工具 (V1.0 ~ V1.5)
挂载在每条文本记录的悬浮按钮或右键菜单中，按需触发：
1. **PDF / OFD 公文一键洗稿 (V1.0)**：
   * 去除富文本格式（纯文本化）。
   * 智能合并多余断行（解决从 PDF/OFD 复制文字进 WPS 时每行自带回车的问题，保留段落换行）。
   * 去除首尾多余空格与连续空行。
2. **常用短语与高频信息库 (V1.0)**：
   * 独立 Tab 分组管理固定文本（单位全称、统一社会信用代码、开户行、常用审批意见、公文落款）。
   * 支持增删改查、分组标签与模糊搜索，点击即复制。
3. **人民币金额大写转换 (V1.5)**：
   * 识别剪贴板数字（如 `12580.5`），一键转为财务规范大写（`壹万贰仟伍佰捌拾元伍角整`）。
4. **文本敏感信息一键脱敏 (V1.5)**：
   * 本地正则识别并替换身份证号、手机号、银行卡号中间位为 `****`。

### 5.3 核心模块三：桌面便签与待办提醒 (V1.0 ~ V1.5)
1. **极简多便签 / 待办清单 (V1.0)**：
   * 支持纯文本便签与 Checkbox 待办模式，输入即自动防抖保存（无需 Ctrl+S）。
   * 支持将单条便签“拆出”为独立的桌面小便签悬浮窗。
2. **行内极简计算器 (V1.5)**：
   * 在便签中输入算式（如 `350*12+800=`），按回车或等号自动在行尾补全结果并保留算式。
3. **离线定时 / 倒计时强提醒 (V1.5)**：
   * 为待办设置定点时间或倒计时，到点触发桌面右下角置顶弹窗 + 本地提示音，支持“稍后提醒”。

### 5.4 核心模块四：进阶杀手锏功能 (V1.5 ~ V2.0)
1. **桌面贴图模式 / 类 Snipaste (V1.5)**：将剪贴板图片一键“钉”在桌面上形成无边框悬浮窗，支持滚轮缩放、透明度调节、双击关闭。
2. **内网快捷启动与路径收藏 (V1.5)**：支持拖入本地文件夹/文档或保存内网 IP 网址，一点直达。
3. **纯离线二维码生成 (V2.0)**：将剪贴板文本本地生成二维码弹窗，方便手机扫码带走。
4. **文件拖入微处理 (V2.0)**：拖入文件/文件夹弹出快捷菜单——**一键提取目录文件名清单**、**计算 MD5/SHA256 哈希**。
5. **离线 OCR 截图识字插件 (V2.0)**：作为可选扩展包集成 `RapidOCR_onnx`，识别结果自动写入剪贴板历史。

---

## 6. 数据存储、安全与备份需求

### 6.1 数据目录与 SQLite 表结构设计
* 支持在设置中自定义数据存储目录（方便用户将数据放到非系统盘，防止重装丢失）。
* 剪贴板图片以压缩 PNG/WebP 存放在 `<data_dir>/images/` 下，数据库仅存相对路径。

```sql
-- 1. 剪贴板历史表
CREATE TABLE IF NOT EXISTS clipboard_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    content_type TEXT NOT NULL,       -- 'text' | 'image' | 'file'
    text_content TEXT,                -- 文本内容或文件路径列表(JSON)
    image_path TEXT,                  -- 图片相对路径
    content_hash TEXT UNIQUE NOT NULL,-- SHA256 用于去重
    is_pinned INTEGER DEFAULT 0,      -- 0: 普通, 1: 收藏置顶
    created_at INTEGER NOT NULL,      -- Unix 时间戳(毫秒)
    updated_at INTEGER NOT NULL       -- 重复复制时更新此字段实现置顶
);

-- 2. 便签与待办表
CREATE TABLE IF NOT EXISTS notes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT DEFAULT '',
    content TEXT DEFAULT '',
    note_type TEXT DEFAULT 'text',    -- 'text' | 'todo'
    theme_color TEXT DEFAULT '#FFF9C4',
    is_pinned INTEGER DEFAULT 0,
    remind_at INTEGER,                -- 离线提醒时间戳(可为空)
    updated_at INTEGER NOT NULL
);

-- 3. 常用短语库表
CREATE TABLE IF NOT EXISTS snippets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_name TEXT DEFAULT '默认分组',
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    sort_order INTEGER DEFAULT 0,
    updated_at INTEGER NOT NULL
);

-- 4. 应用配置表
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
```

### 6.2 备份与迁移
* 提供**“一键导出备份（.zip，含 SQLite 与 images 目录）”**和**“一键导入恢复”**功能。

---

## 7. 推荐项目目录结构（供 AI 直接初始化）

```text
xinchuang-note/
├── main.py                      # 程序入口（单实例检测、--toggle/--software 参数解析、QApplication 初始化）
├── core/
│   ├── database.py              # SQLite 连接管理与 CRUD 封装
│   ├── clipboard_manager.py     # 剪贴板业务逻辑（去重、入库、容量清理）
│   ├── text_tools.py            # 纯离线文本工具（PDF洗稿、金额大写、脱敏、行内计算）
│   └── backup_manager.py        # 数据导入导出
├── platform_adapter/            # 【关键】跨平台与 X11/Wayland 隔离层
│   ├── base.py                  # 抽象基类（ClipboardWatcher, HotkeyManager, WindowHelper, ScreenCapture）
│   ├── detector.py              # 自动识别 Windows / Linux X11 / Linux Wayland
│   ├── windows_impl.py          # Windows 平台实现
│   ├── linux_x11_impl.py        # Linux X11 平台实现
│   └── linux_wayland_impl.py    # Linux Wayland 平台实现（wl-paste / Portal D-Bus / 优雅降级）
├── ui/
│   ├── main_window.py           # 主便签窗口（无边框、贴边吸附、Tab 切换）
│   ├── tray_manager.py          # 系统托盘与右键菜单
│   ├── tabs/
│   │   ├── clipboard_tab.py     # 剪贴板列表与洗稿悬浮按钮
│   │   ├── notes_tab.py         # 便签与待办编辑器
│   │   ├── snippets_tab.py      # 常用短语库
│   │   └── settings_dialog.py   # 设置页（含 Wayland 降级提示与备份入口）
│   └── styles/                  # QSS 主题样式表（米黄/浅灰/暗黑/护眼绿）
├── packaging/                   # 复用 Umi-OCR 的跨平台构建与审计脚本
│   ├── build_linux_bundle.py    # conda-forge 便携 Python + PySide6 组装脚本
│   ├── audit_elf_bundle.py      # ELF 依赖与 GLIBC 上限自动化审计脚本
│   └── launch.sh                # 环境净化与 .libs_cpp 按需挂载启动脚本
└── requirements.txt
```

---

## 8. 版本迭代与 V1.0 (MVP) 验收清单

* **V1.0 首发版 (MVP) — 当前开发目标**：
  * [ ] 跑通 `PySide6 (Qt Widgets)` 主框架、单实例 `--toggle` 唤醒与系统托盘。
  * [ ] 完成 `platform_adapter/` 隔离层，实现 Windows + Linux X11 满血体验，以及 Linux Wayland 下的 `wl-paste` 剪贴板监听与优雅降级提示。
  * [ ] 完成核心功能：剪贴板历史（文本+图片+去重+搜索+收藏）、PDF 一键洗稿、桌面便签/待办、常用短语库、贴边自动隐藏（X11/Win）、一键导入导出备份。
  * [ ] 跑通 Linux ARM64 / x86_64 便携离线包构建与 ELF 审计脚本，确保在 UOS 20 / 银河麒麟 V10 离线环境双击零缺库运行。
* **V1.5 实用增强版**：
  * 新增：桌面图片贴图（Pin 图）、离线定时提醒、行内计算器、人民币金额大写、敏感信息脱敏、内网路径/网址收藏。
* **V2.0 效率闭环版**：
  * 新增：文件拖入提取目录清单/哈希校验、纯离线二维码、可选离线 OCR 识字扩展包（兼容 Wayland Portal 截图）。