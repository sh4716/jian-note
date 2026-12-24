# 信创便签 (`xinchuang-note`) v1.0

一款专为 **信创办公环境（银河麒麟 KylinOS V10/V11、统信 UOS V20/V25）** 及 **通用桌面（Windows / Linux）** 打造的纯离线、零系统依赖桌面便签与剪贴板效率工具。

## V1.0 核心特性

1. **纯离线、零联网**：基于 Python 3.11 + PySide6 (Qt 6.8 Widgets) + SQLite，无任何网络请求。
2. **X11 / Wayland 双模架构隔离 (`platform_adapter/`)**：
   - **Windows / Linux X11**：满血体验（后台剪贴板实时监听 + 轮询兜底、原生全局快捷键、屏幕左/右/顶边缘贴边自动隐藏、可选自动粘贴）。
   - **Linux Wayland**：优先使用 `wl-paste --watch` (`wlr-data-control`) 后台监听；合成器不支持时在界面显式提示并自动降级为“窗口激活时同步”；禁用贴边隐藏并引导复制 `--toggle` 命令绑定系统快捷键。
3. **四大高频效率模块**：
   - **剪贴板历史**：自动捕获文本、富文本（提取纯文本）、图片、文件路径；SHA256 去重顶置、实时搜索、按类型筛选、收藏置顶（免清理）、隐私暂停监听。
   - **PDF / OFD 公文一键洗稿**：去除多余软断行，智能保留公文标题、条款编号层级和段落结构；工具箱另内置人民币金额大写转换、本地敏感信息脱敏、字数统计。
   - **桌面便签 / 待办**：纯文本便签与 Checkbox 待办清单双向无缝切换、300ms 自动防抖保存、支持将单条便签**拆出**为独立桌面悬浮窗。
   - **常用短语库**：按分组管理固定办公文本，支持模糊搜索与一键复制。
4. **本地数据自由迁移与离线备份**：支持自定义数据存储目录（可放非系统盘），支持一键导出/导入 `.zip` 完整备份（含 SQLite 与图片目录，导入失败自动回滚）。
5. **离线零缺库打包与 ELF 审计 (`packaging/`)**：
   - `launch.sh`：净化宿主机 Qt5/Python 环境变量、支持 `--software` 软件渲染兜底、按需挂载 `.libs_cpp/` 与 `.libs_xcb_fallback/`。
   - `build_linux_bundle.py`：基于 `conda-forge` (GLIBC 2.17 基线) 组装便携 `.tar.gz` 与无依赖空壳 `.deb`。
   - `audit_elf_bundle.py`：自动审计所有 ELF64 文件的架构一致性、GLIBC/GLIBCXX 上限、禁用宿主库与 `DT_NEEDED` 闭包。

## 快速运行

```bash
# 使用项目自带 Python 3.11 虚拟环境启动
.venv/Scripts/python.exe main.py

# 命令行参数
python main.py --toggle      # 单实例唤醒 / 隐藏主窗口
python main.py --software    # 强制纯 CPU 软件渲染兜底
python main.py --minimized   # 启动后直接驻留系统托盘
python main.py --data-dir D:\MyNoteData  # 指定自定义数据目录
```

## 运行测试

```bash
.venv/Scripts/python.exe -m pytest -v
```
