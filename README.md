# twinkle-rs

[English](README.md) | [简体中文](README.zh-CN.md)

A lightweight, pure Win32 Rust rewrite of [Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray) for controlling Windows monitor brightness from the system tray and CLI — **single-file executables, zero Electron/WebView runtime overhead**.

<p align="center">
  <img src="docs/preview-dark.png" alt="twinkle-rs dark theme" width="360" />
  &nbsp;&nbsp;
  <img src="docs/preview-light.png" alt="twinkle-rs light theme" width="360" />
</p>

## Why twinkle-rs?

The original Twinkle Tray is an Electron application that spawns multiple processes and consumes ~300+ MB of RAM just to expose monitor brightness sliders. `twinkle-rs` talks directly to Windows Monitor Configuration, DisplayConfig, and WMI APIs in pure Rust:

| Metric | Original Twinkle Tray (Electron) | `twinkle-rs` (Pure Win32 Rust) |
|---|---|---|
| Processes | 5 processes | **1 process** |
| Memory (Private) | ~313 MB | **~2 MB** (idle) |
| Memory (Working Set) | ~384 MB | **~7–11 MB** (idle) |
| Binary Size | ~200+ MB installed | **~210 KB** (`twinkle-rs.exe`) + **~170 KB** (`twinkle-rs-cli.exe`) |

## Features

- **Multi-Backend Display Support**
  - **External Monitors (DDC/CI)**: Automatic VCP probing (`0x10` Luminance → `0x13` Backlight Control → `0x6B` Backlight Level White), transient I2C/DDC error retries, High-Level Monitor API (`GetMonitorBrightness` / `SetMonitorBrightness`) fallback, and write throttling (`45ms` minimum interval) to prevent flicker.
  - **HDR Displays**: Detects HDR-enabled displays via `QueryDisplayConfig` and adjusts SDR content white level (`1000–6000` mapped to `0–100%`).
  - **Laptop Internal Displays**: Controls built-in panels via Win32 COM (`root\WMI` `WmiMonitorBrightness` / `WmiSetBrightness`), without relying on `wmic.exe`.
- **Native Windows Integration**
  - Automatically follows Windows Light/Dark theme, taskbar theme, and system accent color.
  - Per-Monitor DPI aware (`PER_MONITOR_AWARE_V2`) with crisp software-rasterized SDF controls and `Segoe MDL2 Assets` icons.
  - Tray scroll wheel adjusts primary monitor brightness (`±2%`).
  - Popup keyboard shortcuts (`↑`/`↓`/`←`/`→` for `±1%`, `PageUp`/`PageDown` for `±10%`, `Esc` to dismiss).
  - Context menu & header actions: Refresh monitors, Turn off displays (`SC_MONITORPOWER`), Run at startup (HKCU `Run`), Quit.
  - Single-instance enforcement and automatic tray recovery on `explorer.exe` restart or delayed startup.

## Quick Start

### Option 1: Download Prebuilt Binaries
Download the latest `.zip` or `.exe` from [GitHub Releases](https://github.com/ma-1003/twinkle-rs/releases), then double-click `twinkle-rs.exe` — no installation required.

### Option 2: CLI Usage (`twinkle-rs-cli.exe`)
```powershell
twinkle-rs-cli.exe list          # List detected monitors and current brightness
twinkle-rs-cli.exe get           # Read brightness
twinkle-rs-cli.exe set 60        # Set all monitors to 60%
twinkle-rs-cli.exe vcp 0x10      # Read a specific VCP code
```

## Build from Source

Requires Rust toolchain (Edition 2021, Rust 1.82+):

```powershell
git clone https://github.com/ma-1003/twinkle-rs.git
cd twinkle-rs
cargo test
cargo build --release
```

Outputs will be in `target\release\twinkle-rs.exe` and `target\release\twinkle-rs-cli.exe`.

## License

[MIT](LICENSE)
