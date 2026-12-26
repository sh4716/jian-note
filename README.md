# 信创便签 (`xinchuang-note`)

一款专为 **信创办公环境（银河麒麟 KylinOS V10/V11、统信 UOS 1043/1060/1070/V25、openKylin）** 及 **Windows 桌面** 打造的纯离线、零依赖桌面便签与剪贴板效率工具。

全量采用 **Rust + Iced 0.14（`tiny-skia` 纯 CPU 软件渲染）+ 静态编译 SQLite（`rusqlite bundled`）+ 纯 Rust X11（`x11rb`）/ Wayland（`ext-data-control-v1` & `zwlr-data-control-v1`）/ D-Bus（`ksni` + `zbus`）** 原生构建。

---

## 核心特性

### 1. 纯离线、零系统依赖、老旧信创机兼容
- **纯 CPU 软渲染（零 GPU/3D 驱动依赖）**：关闭 `wgpu`/OpenGL/Vulkan，无 60fps 空转重绘，彻底规避老旧国产显卡黑屏与闪退。
- **极简动态库依赖（GLIBC 2.17 基线）**：Linux 仅依赖最基础的 `libc.so.6`、`libm.so.6`、`libpthread.so.0`、`libdl.so.2`；零 `libstdc++`、零 `libGL/libEGL`、零 `libgtk-3`、零 `libappindicator`、零 `libxcb-cursor`、零 `libsqlite3`。
- **无合成器老系统自适应**：自动检测 X11 混成器（`_NET_WM_CM_S0`），关闭桌面特效时通过 X11 SHAPE 扩展实现圆角裁剪，避免黑框/白底；自动优先匹配简体中文字体（`Noto Sans CJK SC` / `Source Han Sans SC` / `WenQuanYi`）并完整支持 `fcitx`/`fcitx5`/`ibus` 中文输入法。

### 2. X11 与 Wayland 双模架构
- **Linux Wayland 原生后台剪贴板监听（无需外挂 `wl-paste`）**：
  - 自动按优先级探测：`ext-data-control-v1` → `zwlr-data-control-v1` → `wl-paste --watch` → XWayland `XFixes` 桥接 → 显式降级横幅 + 窗口激活同步。
  - 独立线程异步读取管道（2.5s 超时 + 32MB 上限），写入时托管常驻 `data-control` source 并附带私有 MIME `application/x-xinchuang-note-internal` 防止自触发死锁；支持过滤常见密码管理器隐私剪贴板标记。
- **Windows / Linux X11 完整桌面体验**：
  - **贴边自动缩进（主窗口 & 独立悬浮便签）**：拖至左/右/顶部边缘自动贴齐（禁用系统半屏/全屏吸边），焦点在窗口上保持展开，失焦且鼠标移开后自动缩回 10px 圆角彩色窄条，鼠标悬停自动滑出。
  - **独立悬浮便签不占任务栏**：Windows 下使用 `WS_EX_TOOLWINDOW`、Linux X11 下在窗口映射前提交 `_NET_WM_WINDOW_TYPE_UTILITY` + `_NET_WM_STATE_SKIP_TASKBAR`，任务栏不堆叠多余图标。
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
xinchuang-note --toggle                  # 单实例唤醒 / 隐藏主窗口（Wayland 可绑定系统快捷键）
xinchuang-note --minimized               # 启动后直接驻留系统托盘
xinchuang-note --data-dir /path/to/data  # 指定独立数据目录
xinchuang-note --version
```

---

## 跨平台打包与 ELF 审计

### Windows (x86_64)
需安装 Rust 工具链与 Windows SDK（`rc.exe` 用于嵌入 `.ico` 应用图标与版本元信息）：
```powershell
python packaging/build_windows_release.py
# 输出：dist/xinchuang-note.exe 与 dist/xinchuang-note-rs-1.0.0-windows-x86_64.zip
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
  "sh -c 'sleep 1; XDG_SESSION_TYPE=wayland ./xinchuang-note & sleep 2; echo 测试Wayland后台监听_$(date +%s) | wl-copy'"

# 方案 B：使用 sway 嵌套测试
WLR_BACKENDS=x11 WLR_RENDERER=pixman sway -c /dev/null
```

---

## 目录结构

```text
├── Cargo.toml / Cargo.lock / build.rs   # Rust 工程配置与 Windows 图标/版本资源嵌入
├── assets/                              # 内嵌应用图标 (.ico) 与公众号二维码资源
├── packaging/                           # Linux ARM64/x86_64 (.deb/.tar.gz + ELF 审计) 与 Windows 打包脚本
└── src/
    ├── main.rs                          # 入口、单实例 IPC、命令行参数与单元测试
    ├── core/                            # SQLite 持久化、剪贴板管理、离线备份、公文工具、日志与开机自启
    ├── platform/                        # Windows / Linux X11 / Linux Wayland 原生协议适配器与系统托盘
    └── ui/                              # Iced 0.14 多窗口界面、悬浮便签、弹窗与主题配色
```

## 开源协议与署名要求

本项目采用 **[MIT License](LICENSE)** 开源，版权归 **老沈 (sh4716)** 所有（[https://github.com/sh4716/xinchuang-note](https://github.com/sh4716/xinchuang-note)）。

- 允许个人与商业用途的免费使用、复制、修改、合并、发布与再分发；
- **必须署名**：依据 MIT 协议要求，任何源码复用、二次修改或二进制分发均**必须完整保留原作者版权声明（`Copyright (c) 2026 老沈 (sh4716)`）及 [LICENSE](LICENSE) 许可文本**；
- 第三方开源依赖的完整许可与版权归属清单见 [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)。
