# twinkle-rs

[English](README.md) | [简体中文](README.zh-CN.md)

[Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray) 的 Rust 纯 Win32 精简重写版：系统托盘弹出式亮度调节面板 + 命令行工具，**单文件直接运行、零 Electron / WebView 运行时开销**。

<p align="center">
  <img src="docs/preview-dark.png" alt="twinkle-rs 暗色主题" width="360" />
  &nbsp;&nbsp;
  <img src="docs/preview-light.png" alt="twinkle-rs 亮色主题" width="360" />
</p>

## 为什么做 twinkle-rs？

原版 Twinkle Tray 基于 Electron，仅为了提供显示器亮度滑块就需要拉起 5 个进程、占用 300+ MB 内存。`twinkle-rs` 使用纯 Rust 直接调用 Windows 原生 Monitor Configuration、DisplayConfig 与 WMI 接口：

| 对比项 | 原版 Twinkle Tray (Electron) | `twinkle-rs` (纯 Win32 Rust) |
|---|---|---|
| 进程数 | 5 个进程 | **1 个进程** |
| 私有内存 (Private) | ~313 MB | **~2 MB**（空载） |
| 工作集内存 (Working Set) | ~384 MB | **~7–11 MB**（空载） |
| 体积 | 安装后 200+ MB | **~210 KB** (`twinkle-rs.exe`) + **~170 KB** (`twinkle-rs-cli.exe`) |

## 核心特性

- **多后端全场景兼容**
  - **外接显示器（DDC/CI）**：支持 `0x10`（Luminance）→ `0x13` → `0x6B` 自动探测回退、瞬时 I2C/DDC 错误自动重试、High-Level Monitor API（`GetMonitorBrightness` / `SetMonitorBrightness`）回退，以及 `45ms` 写入防抖节流防止闪烁。
  - **HDR 显示器**：通过 `QueryDisplayConfig` 自动识别已开启 HDR 的显示器，并调节 SDR 内容白电平（`1000–6000` 映射为 `0–100%`）。
  - **笔记本内置屏幕**：通过 Win32 COM 访问 `root\WMI`（`WmiMonitorBrightness` / `WmiSetBrightness`），不依赖已弃用的 `wmic.exe`。
- **原生系统体验**
  - 自动跟随 Windows 亮/暗色主题、任务栏主题与系统强调色。
  - 支持 Per-Monitor DPI 缩放（`PER_MONITOR_AWARE_V2`）、SDF 抗锯齿控件绘制与 `Segoe MDL2 Assets` 系统图标。
  - **托盘滚轮**：在托盘图标上滚动鼠标滚轮直接调节主显示器亮度（`±2%`）。
  - **键盘操作**：面板内支持 `↑`/`↓`/`←`/`→`（`±1%`）、`PageUp`/`PageDown`（`±10%`）、`Esc` 收起。
  - **实用功能**：右上角与右键菜单支持刷新显示器、一键关闭显示器（`SC_MONITORPOWER`）、开机自启（写入当前用户 `Run` 项）、单实例防重、Explorer 重启或开机延迟时自动重注册托盘图标。

## 快速开始

### 1. 直接下载使用
前往 [GitHub Releases](https://github.com/ma-1003/twinkle-rs/releases) 下载最新的 `.zip` 或 `.exe`，双击 `twinkle-rs.exe` 即可运行（无需安装）。

### 2. 命令行工具（`twinkle-rs-cli.exe`）
```powershell
twinkle-rs-cli.exe list          # 列出所有可控显示器与当前亮度
twinkle-rs-cli.exe get           # 读取当前亮度
twinkle-rs-cli.exe set 60        # 设置所有显示器亮度为 60%
twinkle-rs-cli.exe vcp 0x10      # 读取指定 VCP 码
```

## 从源码编译

需要 Rust 工具链（Edition 2021，Rust 1.82+）：

```powershell
git clone https://github.com/ma-1003/twinkle-rs.git
cd twinkle-rs
cargo test
cargo build --release
```

编译产物位于 `target\release\twinkle-rs.exe` 与 `target\release\twinkle-rs-cli.exe`。

## 开源协议

[MIT](LICENSE)
