//! twinkle-rs — Twinkle Tray 的 Rust 精简重写: 系统托盘 + DDC/CI 显示器亮度控制。
//!
//! Twinkle Tray 是 Electron 应用, 运行时要拉起 5 个进程、占用数百 MB 内存, 而它控制显示器
//! 实际只用到 Windows 自带的 Monitor Configuration API。本 crate 用纯 Win32 实现同样的控制链路,
//! 单进程、无运行时依赖:
//!
//! * [`ddc`]    — 枚举显示器与读写 VCP 码 (亮度/对比度/音量/电源)
//! * [`tray`]   — 托盘图标、弹出式亮度面板、DDC 工作线程
//! * [`cli`]    — 命令行接口
//! * [`theme`]  — 亮/暗色主题与托盘图标的光栅化
//! * [`autostart`] — 开机自启
//!
//! 两个可执行文件共用这些模块: `twinkle-rs` (托盘) 与 `twinkle-rs-cli` (命令行)。

pub mod autostart;
pub mod cli;
pub mod ddc;
pub mod i18n;
pub mod theme;
pub mod tray;
