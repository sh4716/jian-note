#!/usr/bin/env bash
# ==============================================================================
# 信创便签 (xinchuang-note) — 离线零依赖启动脚本
# 适配：银河麒麟 KylinOS V10/V11、统信 UOS V20/V25、openKylin 及通用 Linux
# 策略：
#   1. 彻底净化宿主机 Qt5/Python 污染环境变量，防止 Qt6 插件加载崩溃
#   2. 复用宿主机 glibc / libGL / libEGL / libfontconfig，不冲突国产显卡驱动
#   3. 按需挂载 .libs_cpp/（仅当宿主机 libstdc++.so.6 版本不足时）
#   4. 按需挂载 .libs_xcb_fallback/（兼容 Debian 10 / UOS 20 缺失 libxcb-cursor）
#   5. 支持 --software 强制 CPU 软件渲染兜底 & --toggle 单实例快捷呼出
# ==============================================================================

set -euo pipefail

SOURCE="${BASH_SOURCE[0]}"
while [ -L "$SOURCE" ]; do
    DIR="$(cd -P "$(dirname "$SOURCE")" >/dev/null 2>&1 && pwd)"
    SOURCE="$(readlink "$SOURCE")"
    [[ "$SOURCE" != /* ]] && SOURCE="$DIR/$SOURCE"
done
APP_DIR="$(cd -P "$(dirname "$SOURCE")" >/dev/null 2>&1 && pwd)"

# 1. 净化可能污染 Qt6 / 便携式 Python 的宿主机环境变量
unset QT_QPA_PLATFORMTHEME
unset QT_STYLE_OVERRIDE
unset QT_PLUGIN_PATH
unset QT_QPA_PLATFORM_PLUGIN_PATH
unset QML2_IMPORT_PATH
unset QML_IMPORT_PATH
unset PYTHONHOME
unset PYTHONPATH
unset PYTHONSTARTUP
unset LD_PRELOAD

# 2. 解析命令行参数：检测是否请求 --software 软件渲染兜底
USE_SOFTWARE=0
for arg in "$@"; do
    if [ "$arg" = "--software" ]; then
        USE_SOFTWARE=1
        break
    fi
done

if [ "$USE_SOFTWARE" -eq 1 ]; then
    export QT_OPENGL="software"
    export LIBGL_ALWAYS_SOFTWARE="1"
    export QT_XCB_GL_INTEGRATION="none"
    export QT_QUICK_BACKEND="software"
    export QSG_RHI_BACKEND="software"
fi

# 3. 优先将内置 bin/ 加入 PATH（如内置 wl-paste 用于 Wayland 后台剪贴板监听）
if [ -d "$APP_DIR/bin" ]; then
    export PATH="$APP_DIR/bin:$PATH"
fi

# 4. 组装受控 LD_LIBRARY_PATH（严禁覆盖宿主机 glibc / libGL / libEGL / libfontconfig）
EXTRA_LD_PATHS=()

# 4a. 检测宿主机 libstdc++.so.6 的 GLIBCXX 版本，仅在不足时按需挂载 .libs_cpp/
REQUIRED_GLIBCXX="3.4.30"
if [ -f "$APP_DIR/.libs_cpp/REQUIRED_GLIBCXX" ]; then
    REQUIRED_GLIBCXX="$(tr -d ' \r\n' < "$APP_DIR/.libs_cpp/REQUIRED_GLIBCXX")"
fi

_version_ge() {
    # Compare dot-separated numeric versions: return 0 if $1 >= $2
    printf '%s\n%s\n' "$2" "$1" | sort -V -C 2>/dev/null
}

_host_has_glibcxx() {
    local req="$1"
    local host_lib=""
    if command -v ldconfig >/dev/null 2>&1; then
        host_lib="$(ldconfig -p 2>/dev/null | awk '/libstdc\+\+\.so\.6 / {print $NF; exit}')"
    fi
    if [ -z "$host_lib" ] || [ ! -r "$host_lib" ]; then
        for cand in \
            /usr/lib/aarch64-linux-gnu/libstdc++.so.6 \
            /usr/lib/x86_64-linux-gnu/libstdc++.so.6 \
            /usr/lib64/libstdc++.so.6 \
            /lib/aarch64-linux-gnu/libstdc++.so.6 \
            /lib/x86_64-linux-gnu/libstdc++.so.6; do
            if [ -r "$cand" ]; then
                host_lib="$cand"
                break
            fi
        done
    fi
    if [ -z "$host_lib" ] || [ ! -r "$host_lib" ]; then
        return 1
    fi
    local max_ver
    max_ver="$(grep -aoE 'GLIBCXX_3\.4\.[0-9]+' "$host_lib" 2>/dev/null | sed 's/GLIBCXX_//' | sort -V | tail -n 1 || true)"
    if [ -z "$max_ver" ]; then
        return 1
    fi
    _version_ge "$max_ver" "$req"
}

if [ -d "$APP_DIR/.libs_cpp" ] && ! _host_has_glibcxx "$REQUIRED_GLIBCXX"; then
    EXTRA_LD_PATHS+=("$APP_DIR/.libs_cpp")
fi

# 4b. 便携环境自有运行库目录（Qt6 / Python 等，已剔除宿主禁用库）
if [ -d "$APP_DIR/python/lib" ]; then
    EXTRA_LD_PATHS+=("$APP_DIR/python/lib")
fi

# 4c. Debian 10 / UOS 20 XCB 回退库（仅在宿主机缺少 libxcb-cursor.so.0 时追加）
if [ -d "$APP_DIR/.libs_xcb_fallback" ]; then
    NEED_XCB_FALLBACK=1
    if command -v ldconfig >/dev/null 2>&1 && ldconfig -p 2>/dev/null | grep -q 'libxcb-cursor\.so\.0'; then
        NEED_XCB_FALLBACK=0
    fi
    if [ "$NEED_XCB_FALLBACK" -eq 1 ]; then
        EXTRA_LD_PATHS+=("$APP_DIR/.libs_xcb_fallback")
    fi
fi

if [ "${#EXTRA_LD_PATHS[@]}" -gt 0 ]; then
    JOINED_LD="$(IFS=:; echo "${EXTRA_LD_PATHS[*]}")"
    if [ -n "${LD_LIBRARY_PATH:-}" ]; then
        export LD_LIBRARY_PATH="${JOINED_LD}:${LD_LIBRARY_PATH}"
    else
        export LD_LIBRARY_PATH="${JOINED_LD}"
    fi
fi

# 5. 严格指向内置 Qt6 插件目录
QT_PLUGINS_CANDIDATE=""
for p in \
    "$APP_DIR/python/lib/qt6/plugins" \
    "$APP_DIR/python/plugins" \
    "$APP_DIR/python/lib/python3.11/site-packages/PySide6/Qt/plugins"; do
    if [ -d "$p" ]; then
        QT_PLUGINS_CANDIDATE="$p"
        break
    fi
done
if [ -n "$QT_PLUGINS_CANDIDATE" ]; then
    export QT_PLUGIN_PATH="$QT_PLUGINS_CANDIDATE"
fi

# 6. 启动便携式 Python 主程序
PYTHON_BIN="$APP_DIR/python/bin/python3"
if [ ! -x "$PYTHON_BIN" ]; then
    PYTHON_BIN="$(command -v python3)"
fi

exec "$PYTHON_BIN" "$APP_DIR/app/main.py" "$@"
