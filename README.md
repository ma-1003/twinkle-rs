# twinkle-rs

[Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray) 的 Rust 纯 Win32 精简重写版：系统托盘弹出式亮度调节面板 + CLI 工具，**单文件运行、无 Electron / WebView 运行时依赖**。

## 特性

- **极低资源占用**：单进程运行，二进制体积约 200 KB（对比原版 Electron 5 进程约 380 MB Working Set / 310 MB Private，空载仅约 2 MB Private / 7–11 MB WS）。
- **多后端兼容**：
  - **外接显示器（DDC/CI）**：支持标准 VCP `0x10`（Luminance）及 `0x13` / `0x6B` 自动回退探测，瞬时 I2C 错误自动重试，并支持 High-Level Monitor API（`GetMonitorBrightness` / `SetMonitorBrightness`）回退与写入防抖节流。
  - **HDR 显示器**：自动识别已开启 HDR 的显示器，通过 Win32 `DisplayConfig` 调节 SDR 内容白电平。
  - **笔记本内置屏幕**：通过 Win32 COM 访问 `root\WMI`（`WmiMonitorBrightness` / `WmiSetBrightness`），无需 `wmic.exe`。
- **原生体验**：跟随 Windows 亮/暗色主题与系统强调色、Per-Monitor DPI 缩放、托盘滚轮直接调主屏亮度、方向键微调、右键菜单（刷新显示器 / 关闭显示器 / 开机启动 / 退出）、单实例防重。

## 使用方法

### 1. 托盘程序（`twinkle-rs.exe`）
直接双击运行 `twinkle-rs.exe`：
- **左键点击托盘图标**：弹出/收起亮度调节面板（右上角支持一键关闭显示器与打开菜单）。
- **托盘图标上滚轮**：直接增减主显示器亮度（±2%）。
- **面板内按键**：`↑`/`↓`/`←`/`→`（±1%）、`PageUp`/`PageDown`（±10%）、`Esc` 收起。
- **右键托盘图标**：刷新显示器、关闭显示器、开机启动、退出。

### 2. 命令行工具（`twinkle-rs-cli.exe`）
```powershell
twinkle-rs-cli.exe list          # 列出所有可控显示器与当前亮度
twinkle-rs-cli.exe get           # 读取亮度
twinkle-rs-cli.exe set 60        # 设置所有显示器亮度为 60%
twinkle-rs-cli.exe vcp 0x10      # 读取指定 VCP 码
```

## 从源码编译

需要 Rust 工具链（Edition 2021，MSRV 1.82+）：

```powershell
cargo test
cargo build --release
```

编译产物位于 `target\release\twinkle-rs.exe` 与 `target\release\twinkle-rs-cli.exe`。

## License

[MIT](LICENSE)
