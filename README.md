<p align="center">
  <img width="72px" alt="剪笺图标" src="./packaging/jian-note.svg" />
</p>

<h1 align="center">剪笺 (<code>jian-note</code>)</h1>

<p align="center">
  <strong>专为信创办公环境（银河麒麟 KylinOS V10/V11、统信 UOS 1043/1060/1070/V25、openKylin）及 Windows 桌面打造的纯离线、零依赖桌面便签与剪贴板效率工具</strong>
</p>

<p align="center">
  Rust 原生单文件 · Iced 0.14 纯 CPU 软渲染 · SQLite 静态编译 · X11 / Wayland 双模 · GLIBC 2.17 基线 · 零系统依赖
</p>

<p align="center">
  <a href="#界面预览">界面预览</a> ·
  <a href="#下载与安装">下载与安装</a> ·
  <a href="#核心特性">核心特性</a> ·
  <a href="#本地开发与运行">本地开发</a> ·
  <a href="#跨平台打包与-elf-审计">跨平台打包</a> ·
  <a href="#关注更新与更多离线工具">关注更新</a>
</p>

---

## 界面预览

以下均为 **银河麒麟桌面操作系统 V10 SP1 2503（飞腾 FT2004 / 8GB / UKUI / Linux aarch64）** 实机运行截图：

### 四大核心功能模块

<div align="center">
<table>
  <tr>
    <td align="center" valign="top">
      <img src="./docs/screenshots/preview-clipboard.png" width="340" alt="剪贴板历史模块" />
      <br />
      <sub><strong>剪贴板历史</strong>：实时搜索、分类筛选、全文预览 / 公文洗稿 / 一键转便签</sub>
    </td>
    <td align="center" valign="top">
      <img src="./docs/screenshots/preview-notes-todo.png" width="340" alt="便签与待办模块" />
      <br />
      <sub><strong>便签 / 待办</strong>：6 色背景、定时提醒、整单拆出 / 逐条拆出、导出 Markdown</sub>
    </td>
  </tr>
  <tr>
    <td align="center" valign="top">
      <img src="./docs/screenshots/preview-snippets.png" width="340" alt="常用短语库模块" />
      <br />
      <sub><strong>常用短语库</strong>：公文落款 / 审批意见 / 单位信息分组管理，单击一键复制</sub>
    </td>
    <td align="center" valign="top">
      <img src="./docs/screenshots/preview-toolbox.png" width="340" alt="离线办公工具箱模块" />
      <br />
      <sub><strong>离线办公工具箱</strong>：公文洗稿、金额大写、隐私脱敏、字数统计</sub>
    </td>
  </tr>
</table>
</div>

### 独立桌面悬浮便签 & 偏好设置

<div align="center">
<table>
  <tr>
    <td align="center" valign="top">
      <img src="./docs/screenshots/preview-floating-notes.png" width="221" alt="独立桌面悬浮便签实机效果" />
      <br />
      <sub><strong>独立桌面悬浮便签</strong>：精简顶栏（置顶 / <code>⋯</code> 菜单 / 关闭）<br />标题完整显示，支持不占任务栏与贴边自动缩进</sub>
    </td>
    <td align="center" valign="top">
      <img src="./docs/screenshots/preview-settings.png" width="300" alt="偏好设置窗口" />
      <br />
      <sub><strong>偏好设置</strong>：4 套主题配色、透明度调节、X11 全局热键、<br />屏幕贴边自动缩进、自动粘贴与离线备份恢复</sub>
    </td>
  </tr>
</table>
</div>

### 信创实机验证环境

<p align="center">
  <img src="./docs/screenshots/kylin-v10-system-info.png" width="86%" alt="银河麒麟 V10 SP1 2503 飞腾 FT2004 实机系统信息" />
  <br />
  <sub>实机验证环境：银河麒麟桌面操作系统 V10 SP1（2503）/ 飞腾 FT2004 / 8GB / UKUI</sub>
</p>

---

## 下载与安装

前往 [GitHub Releases](https://github.com/sh4716/jian-note/releases/latest) 直接下载对应平台安装包，开箱即用：

| 平台 | 文件 | 说明 |
| :--- | :--- | :--- |
| **Windows 64 位 (x86_64)** | `jian-note.exe` / `jian-note-1.0.1-windows-x86_64.zip` | 绿色单文件，静态链接运行库（免装 VC++），双击即用 |
| **Linux ARM64（飞腾 / 鲲鹏）** | `jian-note_1.0.1_arm64.deb` / `jian-note-1.0.1-aarch64.AppImage` / `.tar.gz` | 零依赖 `.deb`（安装至 `/opt/jian-note/`）；无 `sudo` 权限可用 `.AppImage` 或解压 `.tar.gz` 后运行 `./install-user.sh` |
| **Linux x86_64（兆芯 / 海光 / 通用）** | `jian-note_1.0.1_amd64.deb` / `jian-note-1.0.1-x86_64.AppImage` / `.tar.gz` | 零依赖 `.deb`（安装至 `/opt/jian-note/`）；无 `sudo` 权限可用 `.AppImage` 或解压 `.tar.gz` 后运行 `./install-user.sh` |

---

## 核心特性

全量采用 **Rust + Iced 0.14（`tiny-skia` 纯 CPU 软件渲染）+ 静态编译 SQLite（`rusqlite bundled`）+ 纯 Rust X11（`x11rb`）/ Wayland（`ext-data-control-v1` & `zwlr-data-control-v1`）/ D-Bus（`ksni` + `zbus`）** 原生构建。

### 1. 纯离线、零系统依赖、老旧信创机兼容
- **纯 CPU 软渲染（零 GPU/3D 驱动依赖）**：关闭 `wgpu`/OpenGL/Vulkan，无 60fps 空转重绘，彻底规避老旧国产显卡黑屏与闪退。
- **极简动态库依赖（GLIBC 2.17 基线）**：Linux 仅依赖最基础的 `libc.so.6`、`libm.so.6`、`libpthread.so.0`、`libdl.so.2`；零 `libstdc++`、零 `libGL/libEGL`、零 `libgtk-3`、零 `libappindicator`、零 `libxcb-cursor`、零 `libsqlite3`。
- **无合成器老系统自适应**：自动检测 X11 混成器（`_NET_WM_CM_S0`），关闭桌面特效时通过 X11 SHAPE 扩展实现圆角裁剪，避免黑框/白底；自动优先匹配简体中文字体（`Noto Sans CJK SC` / `Source Han Sans SC` / `WenQuanYi`）并完整支持 `fcitx`/`fcitx5`/`ibus` 中文输入法。

### 2. X11 与 Wayland 双模架构
- **Linux Wayland 原生后台剪贴板监听（无需外挂 `wl-paste`）**：
  - 自动按优先级探测：`ext-data-control-v1` → `zwlr-data-control-v1` → `wl-paste --watch` → XWayland `XFixes` 桥接 → 显式降级横幅 + 窗口激活同步。
  - 独立线程异步读取管道（2.5s 超时 + 32MB 上限），写入时托管常驻 `data-control` source 并附带私有 MIME `application/x-jian-note-internal` 防止自触发死锁；支持过滤常见密码管理器隐私剪贴板标记。
- **Windows / Linux X11 完整桌面体验**：
  - **贴边自动缩进（主窗口 & 独立悬浮便签）**：拖至左/右/顶部边缘自动贴齐（禁用系统半屏/全屏吸边），焦点在窗口上保持展开，失焦且鼠标移开后自动缩回 10px 圆角彩色窄条，鼠标悬停自动滑出。
  - **独立悬浮便签不占任务栏**：Windows 下使用 `WS_EX_TOOLWINDOW`、Linux X11 下在窗口映射前提交 `_NET_WM_WINDOW_TYPE_UTILITY` + `_NET_WM_STATE_SKIP_TASKBAR`，任务栏不堆叠多余图标；顶栏仅保留置顶、`⋯` 更多菜单（内置拆出待办、定时提醒、三档透明度直选、6 色色板直选）与关闭，窄窗口下依然完整展示标题。
  - **自动粘贴与自动隐藏解耦**：支持一键点击卡片后交还焦点并发送 `Ctrl+V` 自动粘贴；可自由选择“粘贴后保持主窗口不动（连续粘贴）”或“粘贴后自动隐藏到托盘”（贴边时智能缩回窄条）。

### 3. 四大高频效率模块
- **剪贴板历史**：自动记录文本、富文本（提取纯文本）、图片（320px 缩略图缓存 + 大图预览）、文件；SHA256 去重顶置、实时搜索、按类型筛选、收藏置顶、暂停监听、长文本全文预览编辑、快捷键 `Ctrl+F` / `Ctrl+1..4` / `↑↓+Enter` / `Alt+1..9`。
- **桌面便签 / 待办 & 离线定时提醒**：纯文本与 Checkbox 待办清单无缝切换、800ms 自动防抖保存、一键撤销删除、导出 Markdown、单条便签/单项待办拆出独立桌面悬浮窗；支持单次/每天/工作日/每周/每月重复提醒、提醒音效、红框闪烁与弹窗延迟提醒。
- **常用短语库**：分组管理高频公文/客服/办公短语，模糊搜索与一键复制粘贴。
- **纯离线办公工具箱**：PDF/OFD 公文智能洗稿（合并软换行并保留公文编号层级）、人民币金额大写转换、本地敏感信息脱敏（身份证/手机号/银行卡）、中英文字数与段落统计。
- **数据自主与离线备份**：支持自定义本地数据目录（自由迁移至非系统盘）、开机自启（静默托盘驻留）、`.zip` 全量加密安全检查备份与一键回滚恢复、1MB 滚动诊断日志。

---

## 本地开发与运行

```bash
# 运行全部单元测试
cargo test

# 编译并运行 Release 版本
cargo run --release

# 常用命令行参数
jian-note --toggle                  # 单实例唤醒 / 隐藏主窗口（Wayland 可绑定系统快捷键）
jian-note --minimized               # 启动后直接驻留系统托盘
jian-note --data-dir /path/to/data  # 指定独立数据目录
jian-note --version
```

---

## 跨平台打包与 ELF 审计

### Windows (x86_64)
需安装 Rust 工具链与 Windows SDK（`rc.exe` 用于嵌入 `.ico` 应用图标与版本元信息）：
```powershell
python packaging/build_windows_release.py
# 输出：dist/jian-note.exe 与 dist/jian-note-1.0.1-windows-x86_64.zip
```

### Linux 信创单文件打包（ARM64 / x86_64，锁定 GLIBC 2.17）
安装 `cargo-zigbuild` 与 `zig` 后，可在 Windows / Linux / macOS 上一键交叉编译并执行严格 ELF 依赖审计：
```bash
rustup target add aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu
cargo install cargo-zigbuild

# 编译 ARM64（飞腾 / 鲲鹏：银河麒麟 V10/V11、UOS 1043/1060/1070）
python3 packaging/build_rust_linux.py --arch aarch64 --glibc-target 2.17 --max-glibc 2.28

# 编译 x86_64（兆芯 / 海光 / 通用 Linux）
python3 packaging/build_rust_linux.py --arch x86_64 --glibc-target 2.17 --max-glibc 2.28
```

### 在 X11 桌面下嵌套 `labwc` / `sway` 测试 Wayland 后台监听
```bash
# 方案 A：使用 labwc 嵌套测试
WLR_BACKENDS=x11 WLR_RENDERER=pixman labwc -s \
  "sh -c 'sleep 1; XDG_SESSION_TYPE=wayland ./jian-note & sleep 2; echo 测试Wayland后台监听_$(date +%s) | wl-copy'"

# 方案 B：使用 sway 嵌套测试
WLR_BACKENDS=x11 WLR_RENDERER=pixman sway -c /dev/null
```

---

## 目录结构

```text
├── Cargo.toml / Cargo.lock / build.rs   # Rust 工程配置与 Windows 图标/版本资源嵌入
├── assets/                              # 内嵌应用图标 (.ico) 与公众号二维码资源
├── docs/screenshots/                    # README 实机运行截图
├── packaging/                           # Linux ARM64/x86_64 (.deb/.tar.gz + ELF 审计) 与 Windows 打包脚本
└── src/
    ├── main.rs                          # 入口、单实例 IPC、命令行参数与单元测试
    ├── core/                            # SQLite 持久化、剪贴板管理、离线备份、公文工具、日志与开机自启
    ├── platform/                        # Windows / Linux X11 / Linux Wayland 原生协议适配器与系统托盘
    └── ui/                              # Iced 0.14 多窗口界面、悬浮便签、弹窗与主题配色
```

---

## 开源协议与署名要求

本项目采用 **[MIT License](LICENSE)** 开源，版权归 **老沈 (sh4716)** 所有（[https://github.com/sh4716/jian-note](https://github.com/sh4716/jian-note)）。

- 允许个人与商业用途的免费使用、复制、修改、合并、发布与再分发；
- **必须署名**：依据 MIT 协议要求，任何源码复用、二次修改或二进制分发均**必须完整保留原作者版权声明（`Copyright (c) 2026 老沈 (sh4716)`）及 [LICENSE](LICENSE) 许可文本**；
- 第三方开源依赖的完整许可与版权归属清单见 [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)。

---

## 关注更新与更多离线工具

剪笺 (`jian-note`) 由微信公众号 **「老沈折腾记」** 原创开发并持续维护。欢迎微信扫码关注，获取后续版本更新、完整教程与更多精选离线本地效率工具：

<p align="center">
  <img width="200px" alt="老沈折腾记公众号二维码" src="./assets/wechat_qr.jpg" />
</p>
