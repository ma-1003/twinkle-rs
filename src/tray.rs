//! 托盘界面: 隐藏的主窗口 (接收托盘回调) + 弹出式亮度面板 + DDC 工作线程。
//!
//! 线程模型: 所有 DDC/CI 调用都在工作线程上执行 (单次 I2C 读写约 60ms, 显示器不应答时可达数秒),
//! UI 线程绝不阻塞。两边通过 `Shared` (互斥锁保护) 交换显示器快照, 工作线程用 PostMessage 通知 UI 重绘。

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};

use windows::core::{w, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    GetMonitorInfoW, GetTextFaceW, InvalidateRect, MonitorFromPoint, SelectObject, SetBkMode, SetTextColor, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HBITMAP, HDC, HFONT, HGDIOBJ,
    MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT, VARIABLE_PITCH,
    HBRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE,
    VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, NIF_ICON, NIF_MESSAGE,
    NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT,
    NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    FindWindowW, GetClientRect, GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowRect,
    IsWindowVisible, KillTimer, LoadCursorW,
    PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetCursor, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, HICON, HWND_BROADCAST, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, MB_ICONERROR, MB_OK, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, MessageBoxW,
    PBT_APMRESUMEAUTOMATIC, SC_MONITORPOWER, SM_CXSMICON, SWP_SHOWWINDOW, SW_HIDE, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WA_INACTIVE, WINDOW_EX_STYLE, WM_ACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_CONTEXTMENU, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_POWERBROADCAST, WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WM_SYSCOMMAND,
    WM_TIMER, WNDCLASS_STYLES, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPED, WS_POPUP,
};

use crate::autostart;
use crate::ddc::{self, Monitor};
use crate::i18n::{self, Strings};
use crate::theme::{self, bgra, colorref, fill_sdf, Palette, Rgb, Theme};

const CLASS_MAIN: PCWSTR = w!("TwinkleRsMain");
const CLASS_POPUP: PCWSTR = w!("TwinkleRsPopup");
const TRAY_ID: u32 = 1;
/// 键盘回车触发托盘图标 (crate 未提供该常量; NIN_SELECT = WM_USER)
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;
const WM_TRAY: u32 = WM_APP + 1;
const WM_WORKER: u32 = WM_APP + 2;
const WM_SHOW_POPUP: u32 = WM_APP + 3;
/// Win32 WM_MOUSELEAVE (0x02A3)
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_REFRESH: usize = 1;
const TIMER_POPUP_WATCH: usize = 2;
const TIMER_DEFERRED_WORKER: usize = 3;
const TIMER_TRAY_RETRY: usize = 4;
const TRAY_RETRY_MS: u32 = 2000;
/// 工作线程的通知因重入被跳过后, 隔多久重试
const DEFERRED_RETRY_MS: u32 = 50;
/// 面板失焦关闭后的宽限期: 这段时间内托盘图标的点击视为 "关闭面板" 的同一次点击, 不再重新弹出
const HIDE_GRACE_MS: u64 = 300;
/// 弹出后至少等这么久才开始判断面板是否该收起 (给激活留时间)
const ACTIVATION_GRACE_MS: u64 = 400;
/// 面板不在前台时, 鼠标离面板超过这个距离 (96 DPI 像素) 就收起
const HIDE_DISTANCE: f32 = 120.0;
/// 鼠标滚轮每格调动的百分比
const WHEEL_STEP: u32 = 2;
/// 显示配置变化后多久重新枚举 (变化过程中系统会连发多条消息)
const REFRESH_DEBOUNCE_MS: u32 = 1500;

const CMD_REFRESH: usize = 1;
const CMD_SLEEP: usize = 2;
const CMD_AUTOSTART: usize = 3;
const CMD_QUIT: usize = 4;

// 96 DPI 下的基准尺寸 (DIP), 取自原版面板的样式表
const BASE_W: f32 = 356.0;
/// 左 / 右 / 上内边距
const PAD: f32 = 15.0;
/// 标题行高度 (右上角图标按钮的字号是 22px)
const TITLE_H: f32 = 22.0;
/// 标题栏下方留白
const TITLE_GAP: f32 = 20.0;
/// 每台显示器占的高度
const ROW_H: f32 = 73.0;
/// 名称行的高度; 其中心在行顶下方一半处
const NAME_ROW_H: f32 = 22.0;
/// 名称文字的左边缘 (相对面板)
const NAME_X: f32 = 48.0;
/// 滑条中心相对显示器行顶的距离
const TRACK_Y: f32 = 37.0;
/// 滑条半高 (2px)
const TRACK_HALF: f32 = 1.0;
const THUMB_W: f32 = 8.0;
const THUMB_H: f32 = 24.0;
const THUMB_ROUND: f32 = 4.0;
/// 滑条上下各留这么大的可点击范围 (DIP)
const HIT_HALF: f32 = 16.0;
/// 数值区域的宽度, 以及它和滑条之间的间距
const VALUE_W: f32 = 36.0;
const VALUE_GAP: f32 = 12.0;
/// 右上角图标按钮的点击区: 以按钮中心为中心、边长 2*HEADER_HIT 的正方形
const HEADER_HIT: f32 = 14.0;
/// 没有显示器时提示文字占的高度, 以及它下方的留白
const EMPTY_H: f32 = 48.0;
const PAD_BOTTOM: f32 = 15.0;
const TITLE_FONT_PX: i32 = 13;
const FONT_PX: i32 = 14;
const VALUE_FONT_PX: i32 = 18;
const ICON_PX: i32 = 22;
const NAME_ICON_PX: i32 = 16;
/// Windows 自带的图标字体: 设置齿轮、显示器等字形
const ICON_FONT: &str = "Segoe MDL2 Assets";

const GLYPH_MONITOR: &str = "\u{E7F4}";
const GLYPH_OFF: &str = "\u{F71D}";
const GLYPH_SETTINGS: &str = "\u{E713}";

/// 右上角的图标按钮。原版的 "设置" 打开设置窗口; 这里没有设置窗口, 改为弹出托盘菜单。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderButton {
    Off,
    Menu,
}

impl HeaderButton {
    /// 按钮中心 (DIP, 相对面板左上角), 与原版面板一致
    fn center(self) -> (f32, f32) {
        let menu_x = BASE_W - PAD - 11.0;
        let y = PAD + TITLE_H / 2.0;
        match self {
            HeaderButton::Menu => (menu_x, y),
            HeaderButton::Off => (menu_x - 36.0, y),
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            HeaderButton::Off => GLYPH_OFF,
            HeaderButton::Menu => GLYPH_SETTINGS,
        }
    }
}

/// 鼠标当前悬停的面板元素。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Hover {
    #[default]
    Nothing,
    Button(HeaderButton),
    /// 第 n 台显示器的滑条
    Row(usize),
}

/// 托盘回调要求的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayAction {
    /// 显示 / 隐藏面板
    Toggle,
    /// 只在面板没显示时才显示
    Show,
    Menu,
    Ignore,
}

/// 托盘回调 (NOTIFYICON_VERSION_4: LOWORD(lParam) 是事件, HIWORD 是图标 ID) -> 动作。
///
/// 一次物理点击会送来**两条**消息: 左键 = `WM_LBUTTONUP` + `NIN_SELECT`, 右键 = `WM_RBUTTONUP` +
/// `WM_CONTEXTMENU`。两条都响应的话, 面板会弹出后立刻收起、菜单会连弹两次, 所以每组只认一条。
fn tray_action(msg: u32, v4: bool) -> TrayAction {
    match msg {
        WM_LBUTTONUP | NIN_KEYSELECT => TrayAction::Toggle,
        // 同一次左键的 "回声": 面板已显示就什么都不做
        NIN_SELECT => TrayAction::Show,
        WM_CONTEXTMENU => TrayAction::Menu,
        // 只有 shell 不接受 NOTIFYICON_VERSION_4 (退回旧协议) 时, 右键才会只送来这一条
        WM_RBUTTONUP if !v4 => TrayAction::Menu,
        _ => TrayAction::Ignore,
    }
}

/// 一次左键的 `NIN_SELECT` 最迟在双击间隔之后到达。这段时间内到达的一律视为刚才那次点击的回声。
fn select_grace_ms() -> u64 {
    (unsafe { GetDoubleClickTime() }) as u64 + 500
}

/// 显示器列表的顶边 (DIP): 内边距 + 标题行 + 标题栏下方留白
fn rows_top() -> f32 {
    PAD + TITLE_H + TITLE_GAP
}

/// 滑块中心的活动范围 (DIP)。
fn track_extent_dip() -> (f32, f32) {
    (PAD, BASE_W - PAD - VALUE_W - VALUE_GAP)
}

/// 面板内容的高度 (DIP): 标题栏 + 每台显示器一行; 没有显示器时显示一行提示。
fn content_height(rows: usize) -> f32 {
    let body = if rows == 0 { EMPTY_H + PAD_BOTTOM } else { ROW_H * rows as f32 };
    rows_top() + body
}

/// 面板上的点 (DIP) 落在哪个可交互元素上。与 `draw` 用的是同一套几何常量。
fn hit_test(rows: usize, x: f32, y: f32) -> Hover {
    for b in [HeaderButton::Off, HeaderButton::Menu] {
        let (cx, cy) = b.center();
        if (x - cx).abs() <= HEADER_HIT && (y - cy).abs() <= HEADER_HIT {
            return Hover::Button(b);
        }
    }
    let top = rows_top();
    if y >= top && rows > 0 {
        let i = ((y - top) / ROW_H) as usize;
        if i < rows && (y - (top + ROW_H * i as f32 + TRACK_Y)).abs() <= HIT_HALF {
            return Hover::Row(i);
        }
    }
    Hover::Nothing
}

/// 诊断日志: 设置了环境变量 TWINKLE_RS_TRACE=<文件路径> 时, 把托盘回调和面板的显示/收起追加进去。
/// 用来在真实点击出问题时看清 shell 到底发了什么 (脚本测试只能模拟)。
fn trace(line: &str) {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    let Some(path) = PATH.get_or_init(|| std::env::var_os("TWINKLE_RS_TRACE").map(std::path::PathBuf::from)) else {
        return;
    };
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[{:>9} ms] {line}", tick());
    }
}

/// UI 线程看到的显示器快照 (不含句柄)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub name: String,
    pub primary: bool,
    /// 亮度原始值: 读到的实际值, 或最近一次请求写入的值
    pub brightness: u32,
    pub max: u32,
}

impl MonitorInfo {
    pub fn percent(&self) -> u32 {
        percent(self.brightness, self.max)
    }
}

/// 原始值 -> 百分比 (四舍五入)。
pub fn percent(raw: u32, max: u32) -> u32 {
    if max == 0 {
        return 0;
    }
    ((u64::from(raw) * 100 + u64::from(max) / 2) / u64::from(max)).min(100) as u32
}

/// 百分比 -> 原始值 (四舍五入)。
pub fn raw_value(pct: u32, max: u32) -> u32 {
    let max = u64::from(max.max(1));
    ((u64::from(pct.min(100)) * max + 50) / 100).min(max) as u32
}

enum Job {
    /// 重新枚举显示器 (显示配置变化后句柄会失效)
    Refresh,
    /// 重新读取所有显示器的亮度
    Read,
    Set { monitor: usize, raw: u32 },
}

#[derive(Default)]
struct Shared {
    monitors: Vec<MonitorInfo>,
    /// 工作线程正忙。忙期间到达的写请求被合并到 `pending`。
    busy: bool,
    /// 合并后待写入的请求: 只保留最新一个 (拖动滑条会连续产生大量请求)
    pending: Option<(usize, u32)>,
    /// 首次枚举是否已完成 (区分 "正在检测" 与 "没有显示器")
    loaded: bool,
    /// 工作线程连续读取失败, UI 需要安排一次重新枚举
    needs_refresh: bool,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    // 状态只是普通数据, 即使别的线程 panic 了也照常使用
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// UI 侧读取/修改共享状态的唯一入口: 一次调用只加一次锁。
/// `std::sync::Mutex` 不可重入, 同一条语句里 `lock()` 两次会自己等自己 —— UI 线程必须始终经由这里访问。
fn with_shared<T>(shared: &Mutex<Shared>, f: impl FnOnce(&mut Shared) -> T) -> T {
    f(&mut lock(shared))
}

fn read_all(monitors: &[Monitor], shared: &Mutex<Shared>, fails: &mut [u32]) {
    let mut values: Vec<Option<u32>> = Vec::with_capacity(monitors.len());
    for (i, m) in monitors.iter().enumerate() {
        match m.brightness() {
            Ok((cur, _)) => {
                fails[i] = 0;
                values.push(Some(cur));
            }
            Err(_) => {
                fails[i] += 1;
                values.push(None);
            }
        }
    }
    let mut s = lock(shared);
    for (i, v) in values.into_iter().enumerate() {
        // 有写入请求在排队时保留 UI 的乐观值, 免得滑条跳回旧读数
        let writing = s.pending.is_some_and(|(p, _)| p == i);
        if let (Some(info), Some(cur), false) = (s.monitors.get_mut(i), v, writing) {
            info.brightness = cur;
        }
    }
}

fn run_job(job: Job, monitors: &mut Vec<Monitor>, shared: &Mutex<Shared>, fails: &mut Vec<u32>) {
    match job {
        Job::Refresh => {
            // 旧句柄随旧 Vec 一起销毁。快照直接用枚举时探测到的亮度, 界面不会先闪一下 0
            let fresh: Vec<Monitor> = ddc::enumerate();
            trace(&format!("Job::Refresh enumerated {} monitors", fresh.len()));
            let snap: Vec<MonitorInfo> = fresh
                .iter()
                .map(|m| MonitorInfo { name: m.name.clone(), primary: m.primary, brightness: m.initial_brightness, max: m.max })
                .collect();
            {
                let mut s = lock(shared);
                s.monitors = snap;
                s.loaded = true;
                s.pending = None;
            }
            fails.clear();
            fails.resize(fresh.len(), 0);
            *monitors = fresh;
        }
        Job::Read => read_all(monitors, shared, fails),
        Job::Set { monitor: i, raw } => {
            if let Some(m) = monitors.get_mut(i) {
                if m.set_brightness(raw).is_ok() {
                    fails[i] = 0;
                    let mut s = lock(shared);
                    // 没有更新的请求排队时才回写, 以免覆盖 UI 更新的乐观值
                    if s.pending.is_none_or(|(p, _)| p != i) {
                        if let Some(info) = s.monitors.get_mut(i) {
                            info.brightness = raw;
                        }
                    }
                } else {
                    fails[i] += 1;
                }
            }
        }
    }
    if fails.iter().any(|f| *f >= 2) {
        lock(shared).needs_refresh = true;
    }
}

/// DDC 工作线程: 持有全部物理监视器句柄, 串行执行任务, 完成后 `PostMessage` 通知 UI 线程。
fn worker(rx: Receiver<Job>, shared: Arc<Mutex<Shared>>, notify: isize) {
    let notify_hwnd = HWND(notify as *mut c_void);
    let notify = || {
        unsafe {
            let _ = PostMessageW(Some(notify_hwnd), WM_WORKER, WPARAM(0), LPARAM(0));
        }
    };
    let mut monitors: Vec<Monitor> = Vec::new();
    let mut fails: Vec<u32> = Vec::new();
    let min_set_gap = std::time::Duration::from_millis(45);
    let mut last_set: Option<std::time::Instant> = None;

    while let Ok(job) = rx.recv() {
        if matches!(job, Job::Set { .. }) {
            if let Some(prev) = last_set {
                if let Some(rem) = min_set_gap.checked_sub(prev.elapsed()) {
                    std::thread::sleep(rem);
                }
            }
            last_set = Some(std::time::Instant::now());
        }
        run_job(job, &mut monitors, &shared, &mut fails);
        // 忙期间被合并下来的写请求: 只保留最新一个, 并保持写入节流避免老显示器闪烁
        loop {
            if let Some(prev) = last_set {
                if let Some(rem) = min_set_gap.checked_sub(prev.elapsed()) {
                    std::thread::sleep(rem);
                }
            }
            let next = {
                let mut s = lock(&shared);
                match s.pending.take() {
                    Some((monitor, raw)) => Some(Job::Set { monitor, raw }),
                    None => {
                        s.busy = false;
                        None
                    }
                }
            };
            let Some(job) = next else { break };
            last_set = Some(std::time::Instant::now());
            run_job(job, &mut monitors, &shared, &mut fails);
            notify();
        }
        notify();
    }
}

/// 投递一个任务。工作线程已退出 (通道关闭) 时不做任何事并返回 false。
fn send_job(tx: &Sender<Job>, shared: &Mutex<Shared>, job: Job) -> bool {
    let mut s = lock(shared);
    // 先置忙再发送: 否则任务可能在工作线程把它改回空闲之前就被处理完
    s.busy = true;
    if tx.send(job).is_ok() {
        true
    } else {
        s.busy = false;
        false
    }
}

/// 请求写入亮度: 界面先乐观更新 (立即跟手), 工作线程忙时只保留最新一个请求。
fn request_set(tx: &Sender<Job>, shared: &Mutex<Shared>, monitor: usize, raw: u32) {
    let mut s = lock(shared);
    if let Some(info) = s.monitors.get_mut(monitor) {
        info.brightness = raw;
    }
    if s.busy {
        s.pending = Some((monitor, raw));
    } else {
        s.busy = true;
        if tx.send(Job::Set { monitor, raw }).is_err() {
            s.busy = false;
        }
    }
}

/// 弹出面板的双缓冲: 一张 32 位 DIB, 先用软件光栅画形状, 再用 GDI 画文字与图标, 最后整体 BitBlt 到窗口。
struct Canvas {
    dc: HDC,
    bmp: HBITMAP,
    px: *mut u32,
    w: i32,
    h: i32,
    dpi: u32,
    fonts: Fonts,
    /// 系统里是否有图标字体 (Windows 10 起自带)。没有时按钮改画文字。
    icons: bool,
}

/// 面板用到的几种字体, 全部按 DPI 缩放。
struct Fonts {
    title: HFONT,
    name: HFONT,
    value: HFONT,
    icon: HFONT,
    name_icon: HFONT,
}

impl Fonts {
    fn new(dpi: u32) -> Fonts {
        let px = |base: i32| (base * dpi as i32 + 48) / 96;
        Fonts {
            title: make_font(px(TITLE_FONT_PX), 300, "Segoe UI"),
            name: make_font(px(FONT_PX), 300, "Segoe UI"),
            value: make_font(px(VALUE_FONT_PX), 400, "Segoe UI"),
            icon: make_font(px(ICON_PX), 400, ICON_FONT),
            name_icon: make_font(px(NAME_ICON_PX), 400, ICON_FONT),
        }
    }
}

impl Canvas {
    fn new(w: i32, h: i32, dpi: u32) -> Option<Canvas> {
        unsafe {
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h; // 负高度 = top-down
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB.0;
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            if dc.0.is_null() {
                let _ = DeleteObject(bmp.into());
                return None;
            }
            SelectObject(dc, bmp.into());
            let fonts = Fonts::new(dpi);
            // 字体不存在时 GDI 会悄悄换成别的字体, 字形就成了空框; 以实际选中的字体名为准
            let old: HGDIOBJ = SelectObject(dc, fonts.icon.into());
            let mut face = [0u16; 32];
            GetTextFaceW(dc, Some(&mut face));
            SelectObject(dc, old);
            let icons = String::from_utf16_lossy(&face).trim_end_matches('\0') == ICON_FONT;
            Some(Canvas { dc, bmp, px: bits as *mut u32, w, h, dpi, fonts, icons })
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            for font in [self.fonts.title, self.fonts.name, self.fonts.value, self.fonts.icon, self.fonts.name_icon] {
                let _ = DeleteObject(font.into());
            }
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn make_font(px: i32, weight: i32, face: &str) -> HFONT {
    let face = HSTRING::from(face);
    unsafe {
        CreateFontW(
            -px.max(1),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            VARIABLE_PITCH.0 as u32,
            &face,
        )
    }
}

struct App {
    main: HWND,
    popup: HWND,
    icon: HICON,
    tx: Sender<Job>,
    shared: Arc<Mutex<Shared>>,
    theme: Theme,
    strings: &'static Strings,
    canvas: Option<Canvas>,
    /// 鼠标悬停的元素
    hover: Hover,
    /// 按下但还没松开的标题栏按钮
    press: Option<HeaderButton>,
    /// 正在拖动的滑条 (显示器下标)
    drag: Option<usize>,
    /// 是否已请求 WM_MOUSELEAVE
    tracking_leave: bool,
    /// 面板当前是否显示
    visible: bool,
    /// 面板上次收起的时刻
    last_hide: u64,
    /// 面板本次弹出的时刻
    shown_at: u64,
    /// shell 是否接受了 NOTIFYICON_VERSION_4 回调约定
    v4: bool,
}

thread_local! {
    /// UI 线程独占的应用状态; 窗口过程通过它取回 `App`。
    /// (App 含裸指针句柄, 不是 Send, 所以不能用 const 初始化)
    #[allow(clippy::missing_const_for_thread_local)]
    static APP: RefCell<Option<App>> = RefCell::new(None);
}

/// 在 UI 线程上对 `App` 执行 `f` 并返回结果。返回 `None` 表示没执行: 窗口过程在某个 App 方法内部被同步重入
/// (如 TrackPopupMenu 的模态循环), 此时 `App` 正被借用, 跳过而不是 panic。
fn with_app_value<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|slot| match slot.try_borrow_mut() {
        Ok(mut slot) => slot.as_mut().map(f),
        Err(_) => None,
    })
}

fn with_app(f: impl FnOnce(&mut App)) -> bool {
    with_app_value(f).is_some()
}

fn tick() -> u64 {
    unsafe { GetTickCount64() }
}

fn mouse_pos(lparam: LPARAM) -> (i32, i32) {
    (lparam.0 as u16 as i16 as i32, (lparam.0 >> 16) as u16 as i16 as i32)
}

fn write_wide(dst: &mut [u16], s: &str) {
    let cap = dst.len() - 1;
    let units: Vec<u16> = s.encode_utf16().take(cap).collect();
    dst[..units.len()].copy_from_slice(&units);
    dst[units.len()] = 0;
}

/// 面板尺寸 (像素): 标题栏 + 每台显示器一行。
fn popup_size(rows: usize, dpi: u32) -> (i32, i32) {
    let s = dpi as f32 / 96.0;
    ((BASE_W * s).round() as i32, (content_height(rows) * s).round() as i32)
}

/// 面板位置: 贴着任务栏内侧与工作区边缘 (抽屉式贴边, 与原版 Twinkle Tray 一致)。
/// 锚点 (托盘图标) 落在工作区之外的那一侧就是任务栏所在。
fn popup_position(anchor: &RECT, work: &RECT, w: i32, h: i32, gap: i32) -> (i32, i32) {
    let (cx, cy) = ((anchor.left + anchor.right) / 2, (anchor.top + anchor.bottom) / 2);
    let x = if cx < work.left {
        work.left + gap
    } else {
        (work.right - w - gap).max(work.left)
    };
    let y = if cy < work.top {
        work.top + gap
    } else {
        (work.bottom - h - gap).max(work.top)
    };
    (x, y)
}

/// 鼠标到面板矩形的距离 (在矩形内为 0)。
fn distance_to_rect(rect: &RECT, x: i32, y: i32) -> f32 {
    let dx = (rect.left - x).max(0).max(x - rect.right) as f32;
    let dy = (rect.top - y).max(0).max(y - rect.bottom) as f32;
    dx.hypot(dy)
}

/// 滑条上的横坐标 -> 百分比, 四舍五入到最近的整数。
/// `[x0, x1]` 是滑块中心的活动范围。
fn slider_percent(x: i32, x0: i32, x1: i32) -> u32 {
    if x1 <= x0 {
        return 0;
    }
    let (offset, len) = ((x - x0).clamp(0, x1 - x0) as u64, (x1 - x0) as u64);
    ((offset * 200 + len) / (len * 2)) as u32
}

/// 托盘提示文字: 显示器名 + 亮度百分比。
fn tooltip(monitors: &[MonitorInfo], loaded: bool, strings: &Strings) -> String {
    if monitors.is_empty() {
        return format!("Twinkle RS — {}", if loaded { strings.no_displays } else { strings.detecting });
    }
    let list: Vec<String> = monitors.iter().map(|m| format!("{} {}%", m.name, m.percent())).collect();
    format!("Twinkle RS — {}", list.join(" | "))
}

#[allow(clippy::too_many_arguments)]
fn draw(
    cv: &mut Canvas,
    dpi: u32,
    monitors: &[MonitorInfo],
    loaded: bool,
    hover: Hover,
    press: Option<HeaderButton>,
    drag: Option<usize>,
    theme: &Theme,
    strings: &Strings,
) {
    let (w, h) = (cv.w, cv.h);
    let (wu, hu) = (w as usize, h as usize);
    let s = dpi as f32 / 96.0;
    let pal: Palette = theme.palette();
    // SAFETY: Canvas 的像素缓冲恰好是 w*h 个 u32, 尺寸在创建后不再变化
    let px = unsafe { std::slice::from_raw_parts_mut(cv.px, wu * hu) };
    px.fill(bgra(pal.bg, 255));

    // 标题栏按钮悬停/按下底色
    let btn_bg = if theme.dark { [0x3D, 0x3D, 0x3D] } else { [0xE2, 0xE2, 0xE2] };
    let btn_press = if theme.dark { [0x4B, 0x4B, 0x4B] } else { [0xD4, 0xD4, 0xD4] };
    for b in [HeaderButton::Off, HeaderButton::Menu] {
        let active_bg = if press == Some(b) {
            Some(btn_press)
        } else if hover == Hover::Button(b) {
            Some(btn_bg)
        } else {
            None
        };
        if let Some(col) = active_bg {
            let (cx, cy) = b.center();
            let (cx, cy, hr, rad) = (cx * s, cy * s, HEADER_HIT * s, 4.0 * s);
            let bbox = [(cx - hr - 2.0) as i32, (cy - hr - 2.0) as i32, (cx + hr + 2.0) as i32, (cy + hr + 2.0) as i32];
            unsafe {
                fill_sdf(px.as_mut_ptr(), wu, hu, bbox, col, |x, y| {
                    theme::sd_round_box(x - cx, y - cy, hr, hr, rad)
                });
            }
        }
    }

    let (x0_dip, x1_dip) = track_extent_dip();
    let (x0, x1) = (x0_dip * s, x1_dip * s);
    let top_dip = rows_top();
    for (i, m) in monitors.iter().enumerate() {
        let cy = (top_dip + ROW_H * i as f32 + TRACK_Y) * s;
        let (half, thick) = ((x1 - x0) / 2.0, TRACK_HALF * s);
        let mid = (x0 + x1) / 2.0;
        let (hw, hh, rad) = (THUMB_W * 0.5 * s, THUMB_H * 0.5 * s, THUMB_ROUND * s);
        let bbox = [
            (x0 - hw - 2.0) as i32,
            (cy - hh - 2.0) as i32,
            (x1 + hw + 2.0) as i32,
            (cy + hh + 2.0) as i32,
        ];
        unsafe {
            fill_sdf(px.as_mut_ptr(), wu, hu, bbox, pal.track_rest, |x, y| {
                theme::sd_round_box(x - mid, y - cy, half, thick, thick)
            });
            let t = (m.brightness as f32 / m.max.max(1) as f32).clamp(0.0, 1.0);
            let tx = x0 + (x1 - x0) * t;
            if tx - x0 > thick * 2.0 {
                fill_sdf(px.as_mut_ptr(), wu, hu, bbox, theme.accent, |x, y| {
                    theme::sd_round_box(x - (x0 + tx) / 2.0, y - cy, (tx - x0) / 2.0, thick, thick)
                });
            }
            let thumb_col = if drag == Some(i) || hover == Hover::Row(i) {
                if theme.dark { [0xFF, 0xFF, 0xFF] } else { theme.accent }
            } else {
                theme.accent
            };
            fill_sdf(px.as_mut_ptr(), wu, hu, bbox, thumb_col, |x, y| {
                theme::sd_round_box(x - tx, y - cy, hw, hh, rad)
            });
        }
    }
    // 1px 边框
    let edge = bgra(pal.border, 255);
    for x in 0..wu {
        px[x] = edge;
        px[(hu - 1) * wu + x] = edge;
    }
    for y in 0..hu {
        px[y * wu] = edge;
        px[y * wu + wu - 1] = edge;
    }

    // 文字与图标: 直接用 GDI 画进同一张 DIB (DIB 段支持抗锯齿文字与已有像素混合)
    unsafe {
        let old_font: HGDIOBJ = SelectObject(cv.dc, cv.fonts.title.into());
        SetBkMode(cv.dc, TRANSPARENT);
        let text = |s: &str, rc: RECT, color: Rgb, fmt| {
            let mut units: Vec<u16> = s.encode_utf16().collect();
            let mut rc = rc;
            SetTextColor(cv.dc, colorref(color));
            DrawTextW(cv.dc, &mut units, &mut rc, fmt);
        };

        // 标题栏
        let title_rc = RECT {
            left: (PAD * s) as i32,
            top: (PAD * s) as i32,
            right: ((BASE_W - PAD - 56.0) * s) as i32,
            bottom: ((PAD + TITLE_H) * s) as i32,
        };
        text(strings.title, title_rc, pal.text, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX);

        // 右上角按钮
        SelectObject(cv.dc, if cv.icons { cv.fonts.icon.into() } else { cv.fonts.title.into() });
        for b in [HeaderButton::Off, HeaderButton::Menu] {
            let (cx, cy) = b.center();
            let rc = RECT {
                left: ((cx - HEADER_HIT) * s) as i32,
                top: ((cy - HEADER_HIT) * s) as i32,
                right: ((cx + HEADER_HIT) * s) as i32,
                bottom: ((cy + HEADER_HIT) * s) as i32,
            };
            let glyph = if cv.icons {
                b.glyph()
            } else {
                match b {
                    HeaderButton::Off => "关",
                    HeaderButton::Menu => "设",
                }
            };
            text(glyph, rc, pal.text, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX);
        }

        if monitors.is_empty() {
            SelectObject(cv.dc, cv.fonts.name.into());
            let msg = if loaded { strings.no_displays } else { strings.detecting };
            let rc = RECT {
                left: (PAD * s) as i32,
                top: (top_dip * s) as i32,
                right: ((BASE_W - PAD) * s) as i32,
                bottom: ((top_dip + EMPTY_H) * s) as i32,
            };
            text(msg, rc, pal.secondary, DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        }

        for (i, m) in monitors.iter().enumerate() {
            let row_top = top_dip + ROW_H * i as f32;
            let name_bottom = ((row_top + NAME_ROW_H) * s) as i32;
            let name_top = (row_top * s) as i32;
            if cv.icons {
                SelectObject(cv.dc, cv.fonts.name_icon.into());
                let icon_rc = RECT {
                    left: (PAD * s) as i32,
                    top: name_top,
                    right: (NAME_X * s) as i32,
                    bottom: name_bottom,
                };
                text(GLYPH_MONITOR, icon_rc, pal.text, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX);
            }
            SelectObject(cv.dc, cv.fonts.name.into());
            let name_rc = RECT {
                left: if cv.icons { (NAME_X * s) as i32 } else { (PAD * s) as i32 },
                top: name_top,
                right: ((BASE_W - PAD) * s) as i32,
                bottom: name_bottom,
            };
            text(&m.name, name_rc, pal.text, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX | DT_END_ELLIPSIS);

            SelectObject(cv.dc, cv.fonts.value.into());
            let value_rc = RECT {
                left: ((BASE_W - PAD - VALUE_W) * s) as i32,
                top: ((row_top + TRACK_Y - 14.0) * s) as i32,
                right: ((BASE_W - PAD) * s) as i32,
                bottom: ((row_top + TRACK_Y + 14.0) * s) as i32,
            };
            text(&m.percent().to_string(), value_rc, pal.text, DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_NOPREFIX);
        }
        SelectObject(cv.dc, old_font);
    }
}

/// 让 Windows 关闭显示器, 动一下鼠标/键盘即唤醒。与 Twinkle Tray 的 "ps" 模式相同:
/// 向所有顶层窗口广播 SC_MONITORPOWER。先重置系统的显示空闲计时, 保证立即生效。
pub fn sleep_displays() {
    unsafe {
        SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED);
        let _ = PostMessageW(Some(HWND_BROADCAST), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2));
        SetThreadExecutionState(ES_CONTINUOUS);
    }
}

impl App {
    fn nid(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.main, uID: TRAY_ID, ..Default::default() }
    }

    fn popup_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.popup).as_bool() }
    }

    fn popup_dpi(&self) -> u32 {
        unsafe { GetDpiForWindow(self.popup) }.max(96)
    }

    fn invalidate_popup(&self) {
        if self.popup_visible() {
            unsafe {
                let _ = InvalidateRect(Some(self.popup), None, false);
            }
        }
    }

    /// 添加托盘图标 (首次启动, 或 explorer 重启之后)。返回是否添加成功。
    fn add_tray(&mut self) -> bool {
        let tip_text = with_shared(&self.shared, |s| tooltip(&s.monitors, s.loaded, self.strings));
        let mut tip = [0u16; 128];
        write_wide(&mut tip, &tip_text);
        let mut d = self.nid();
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = self.icon;
        d.szTip = tip;
        unsafe {
            // 先清掉可能残留的同 ID 图标 (如上一个实例异常退出留下的)
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
                trace(&format!("NIM_ADD failed err={}", GetLastError().0));
                return false;
            }
            // 新版回调约定: 区分左/右键, 并直接投递滚轮消息
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            self.v4 = Shell_NotifyIconW(NIM_SETVERSION, &d).as_bool();
        }
        true
    }

    fn update_tip(&self) {
        let tip_text = with_shared(&self.shared, |s| tooltip(&s.monitors, s.loaded, self.strings));
        let mut tip = [0u16; 128];
        write_wide(&mut tip, &tip_text);
        let mut d = self.nid();
        d.uFlags = NIF_TIP | NIF_SHOWTIP;
        d.szTip = tip;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    fn remove_tray(&self) {
        let d = self.nid();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
        }
    }

    fn hide_popup(&mut self) {
        unsafe {
            let _ = ShowWindow(self.popup, SW_HIDE);
        }
        self.drag = None;
        self.press = None;
        self.hover = Hover::Nothing;
        self.tracking_leave = false;
        self.visible = false;
        self.last_hide = tick();
        trace("hide_popup");
    }

    /// 锚点: 托盘图标的矩形; 图标藏在溢出区里拿不到矩形时退回鼠标位置。
    fn anchor(&self) -> RECT {
        let nii = NOTIFYICONIDENTIFIER {
            cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.main,
            uID: TRAY_ID,
            guidItem: GUID::from_u128(0),
        };
        unsafe {
            if let Ok(rc) = Shell_NotifyIconGetRect(&nii) {
                return rc;
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            RECT { left: pt.x, top: pt.y, right: pt.x + 1, bottom: pt.y + 1 }
        }
    }

    /// 弹出面板; `toggle` 为真时若已显示则收起。
    fn show_popup(&mut self, toggle: bool) {
        if self.popup_visible() {
            if toggle {
                self.hide_popup();
            }
            return;
        }
        // 面板刚因点击托盘图标而失焦收起: 这次点击是在 "关闭", 不要再弹出来
        if toggle && tick().saturating_sub(self.last_hide) < HIDE_GRACE_MS {
            return;
        }
        // 弹出时读取显示器的实际亮度 (可能被显示器上的按键改过)
        send_job(&self.tx, &self.shared, Job::Read);
        let rows = with_shared(&self.shared, |s| s.monitors.len());

        let anchor = self.anchor();
        let center = POINT { x: (anchor.left + anchor.right) / 2, y: (anchor.top + anchor.bottom) / 2 };
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        let (mut dx, mut dy) = (96u32, 96u32);
        unsafe {
            let hmon = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
            let _ = GetMonitorInfoW(hmon, &mut mi.monitorInfo);
            let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        }
        let (w, h) = popup_size(rows, dx);
        let (x, y) = popup_position(&anchor, &mi.monitorInfo.rcWork, w, h, 0);
        unsafe {
            let _ = SetWindowPos(self.popup, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(self.popup);
        }
        self.visible = true;
        self.shown_at = tick();
        trace("show_popup");
        unsafe {
            SetTimer(Some(self.main), TIMER_POPUP_WATCH, 200, None);
        }
    }

    fn on_tray(&mut self, wparam: WPARAM, lparam: LPARAM) {
        let msg = (lparam.0 & 0xFFFF) as u32;
        trace(&format!("on_tray msg=0x{msg:x} v4={} visible={}", self.v4, self.visible));
        if msg == WM_MOUSEWHEEL {
            let delta = (wparam.0 >> 16) as u16 as i16;
            if delta != 0 {
                self.step(delta > 0, WHEEL_STEP);
            }
            return;
        }
        match tray_action(msg, self.v4) {
            TrayAction::Toggle => self.show_popup(true),
            TrayAction::Show => {
                if !self.visible && tick().saturating_sub(self.last_hide) >= select_grace_ms() {
                    self.show_popup(false);
                }
            }
            TrayAction::Menu => self.show_menu(),
            TrayAction::Ignore => {}
        }
    }

    fn on_worker(&mut self) {
        let (refresh, count) = with_shared(&self.shared, |s| (std::mem::take(&mut s.needs_refresh), s.monitors.len()));
        trace(&format!("on_worker monitors={count} refresh={refresh}"));
        if refresh {
            self.schedule_refresh();
        }
        self.update_tip();
        self.invalidate_popup();
    }

    fn schedule_refresh(&mut self) {
        unsafe {
            SetTimer(Some(self.main), TIMER_REFRESH, REFRESH_DEBOUNCE_MS, None);
        }
    }

    fn on_refresh_timer(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_REFRESH);
        }
        send_job(&self.tx, &self.shared, Job::Refresh);
    }

    /// 面板弹出后定期检查是否该收起。面板在前台时由 WM_ACTIVATE 负责收起; 拿不到前台时
    /// (SetForegroundWindow 可能失败) 采用 Windows 飞出面板的约定: 鼠标离开面板及其附近后收起。
    fn on_popup_watch(&mut self) {
        if !self.popup_visible() {
            unsafe {
                let _ = KillTimer(Some(self.main), TIMER_POPUP_WATCH);
            }
            return;
        }
        if unsafe { GetForegroundWindow() } == self.popup {
            return;
        }
        if tick().saturating_sub(self.shown_at) < ACTIVATION_GRACE_MS {
            return;
        }
        let mut rect = RECT::default();
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetWindowRect(self.popup, &mut rect);
            let _ = GetCursorPos(&mut cursor);
        }
        let limit = HIDE_DISTANCE * self.popup_dpi() as f32 / 96.0;
        if distance_to_rect(&rect, cursor.x, cursor.y) > limit {
            self.hide_popup();
        }
    }

    fn show_menu(&mut self) {
        self.hide_popup();
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, CMD_REFRESH, &HSTRING::from(self.strings.refresh));
            let _ = AppendMenuW(menu, MF_STRING, CMD_SLEEP, &HSTRING::from(self.strings.turn_off));
            let flags = MF_STRING | if autostart::enabled() { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, flags, CMD_AUTOSTART, &HSTRING::from(self.strings.autostart));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, &HSTRING::from(self.strings.quit));
            // 弹出菜单的窗口需要处于前台, 否则在别处点击时菜单不会自动消失
            let _ = SetForegroundWindow(self.main);
            let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, self.main, None).0 as usize;
            let _ = DestroyMenu(menu);
            match cmd {
                CMD_REFRESH => {
                    send_job(&self.tx, &self.shared, Job::Refresh);
                    self.update_tip();
                }
                CMD_SLEEP => sleep_displays(),
                CMD_AUTOSTART => {
                    let enable = !autostart::enabled();
                    if let Err(e) = autostart::set(enable) {
                        MessageBoxW(Some(self.main), &HSTRING::from(e), &HSTRING::from("Twinkle RS"), MB_OK | MB_ICONERROR);
                    }
                }
                CMD_QUIT => {
                    let _ = DestroyWindow(self.main);
                }
                _ => {}
            }
        }
    }

    fn step(&mut self, up: bool, by: u32) {
        // 默认作用于主显示器; 没有主显示器时取第一台
        let target = with_shared(&self.shared, |s| {
            let i = s.monitors.iter().position(|m| m.primary).or_else(|| (!s.monitors.is_empty()).then_some(0));
            i.map(|i| {
                let m = &s.monitors[i];
                (i, percent(m.brightness, m.max), m.max)
            })
        });
        if let Some((i, cur, max)) = target {
            let next = if up { cur.saturating_add(by).min(100) } else { cur.saturating_sub(by) };
            request_set(&self.tx, &self.shared, i, raw_value(next, max));
            self.update_tip();
            self.invalidate_popup();
        }
    }

    fn hit_at(&self, x: i32, y: i32) -> Hover {
        let rows = with_shared(&self.shared, |s| s.monitors.len());
        let s = self.popup_dpi() as f32 / 96.0;
        hit_test(rows, x as f32 / s, y as f32 / s)
    }

    /// 滑条中心的活动范围 (x), 与 `draw` 里的几何一致。
    fn track_extent(&self) -> (i32, i32) {
        let s = self.popup_dpi() as f32 / 96.0;
        let (x0, x1) = track_extent_dip();
        ((x0 * s).round() as i32, (x1 * s).round() as i32)
    }

    fn percent_at(&self, x: i32) -> u32 {
        let (x0, x1) = self.track_extent();
        slider_percent(x, x0, x1)
    }

    fn set_percent(&mut self, row: usize, pct: u32) {
        let max = with_shared(&self.shared, |s| s.monitors.get(row).map_or(100, |m| m.max));
        request_set(&self.tx, &self.shared, row, raw_value(pct, max));
        self.update_tip();
        self.invalidate_popup();
    }

    fn on_button_down(&mut self, lparam: LPARAM) {
        let (x, y) = mouse_pos(lparam);
        match self.hit_at(x, y) {
            Hover::Button(b) => {
                self.press = Some(b);
                unsafe {
                    SetCapture(self.popup);
                }
                self.invalidate_popup();
            }
            Hover::Row(row) => {
                self.drag = Some(row);
                unsafe {
                    SetCapture(self.popup);
                }
                self.set_percent(row, self.percent_at(x));
            }
            Hover::Nothing => {}
        }
    }

    fn on_mouse_move(&mut self, lparam: LPARAM) {
        if !self.tracking_leave {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.popup,
                dwHoverTime: 0,
            };
            unsafe {
                if TrackMouseEvent(&mut tme).is_ok() {
                    self.tracking_leave = true;
                }
            }
        }
        let (x, y) = mouse_pos(lparam);
        if let Some(row) = self.drag {
            self.set_percent(row, self.percent_at(x));
            return;
        }
        let h = self.hit_at(x, y);
        if h != self.hover {
            self.hover = h;
            self.invalidate_popup();
        }
    }

    fn on_button_up(&mut self, lparam: LPARAM) {
        if self.drag.take().is_some() {
            unsafe {
                let _ = ReleaseCapture();
            }
            self.invalidate_popup();
        }
        if let Some(b) = self.press.take() {
            unsafe {
                let _ = ReleaseCapture();
            }
            self.invalidate_popup();
            let (x, y) = mouse_pos(lparam);
            if self.hit_at(x, y) == Hover::Button(b) {
                match b {
                    HeaderButton::Off => {
                        self.hide_popup();
                        sleep_displays();
                    }
                    HeaderButton::Menu => self.show_menu(),
                }
            }
        }
    }

    fn on_mouse_leave(&mut self) {
        self.tracking_leave = false;
        if self.hover != Hover::Nothing {
            self.hover = Hover::Nothing;
            self.invalidate_popup();
        }
    }

    fn on_key(&mut self, key: WPARAM) {
        match key.0 as u16 {
            x if x == VK_LEFT.0 || x == VK_DOWN.0 => self.step(false, 1),
            x if x == VK_RIGHT.0 || x == VK_UP.0 => self.step(true, 1),
            x if x == VK_PRIOR.0 => self.step(true, 10),
            x if x == VK_NEXT.0 => self.step(false, 10),
            x if x == VK_ESCAPE.0 => self.hide_popup(),
            _ => {}
        }
    }

    fn paint_popup(&mut self) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(self.popup, &mut ps) };
        let mut rc = RECT::default();
        let _ = unsafe { GetClientRect(self.popup, &mut rc) };
        let (w, h) = (rc.right, rc.bottom);
        if w > 0 && h > 0 {
            let dpi = self.popup_dpi();
            if self.canvas.as_ref().is_none_or(|c| c.w != w || c.h != h || c.dpi != dpi) {
                self.canvas = Canvas::new(w, h, dpi);
            }
            let (monitors, loaded) = with_shared(&self.shared, |s| (s.monitors.clone(), s.loaded));
            if let Some(cv) = self.canvas.as_mut() {
                draw(cv, dpi, &monitors, loaded, self.hover, self.press, self.drag, &self.theme, self.strings);
                unsafe {
                    let _ = BitBlt(hdc, 0, 0, w, h, Some(cv.dc), 0, 0, SRCCOPY);
                }
            }
        }
        unsafe {
            let _ = EndPaint(self.popup, &ps);
        }
    }

    fn on_theme_change(&mut self) {
        let theme = Theme::load();
        if theme != self.theme {
            self.theme = theme;
            let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
            if let Ok(icon) = theme::tray_icon(size, self.theme.icon_color()) {
                unsafe {
                    theme::destroy_icon(self.icon);
                }
                self.icon = icon;
                let mut d = self.nid();
                d.uFlags = NIF_ICON;
                d.hIcon = self.icon;
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
                }
            }
            self.canvas = None; // 配色变了, 整体重画
            self.invalidate_popup();
        }
    }
}

/// `WM_SETTINGCHANGE` 的 lParam 是否指向给定的字符串。
fn lparam_is_string(lparam: LPARAM, s: &str) -> bool {
    let p = lparam.0 as *const u16;
    if p.is_null() {
        return false;
    }
    let mut buf = [0u16; 64];
    for (i, slot) in buf.iter_mut().enumerate() {
        // SAFETY: 系统传入的字符串在消息处理期间有效; 遇到 NUL 即停, 不会越过字符串末尾
        let c = unsafe { p.add(i).read() };
        *slot = c;
        if c == 0 {
            break;
        }
    }
    String::from_utf16_lossy(&buf).trim_end_matches('\0') == s
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            with_app(|a| a.on_tray(wparam, lparam));
            LRESULT(0)
        }
        WM_WORKER => {
            // 被跳过 (通常是右键菜单开着) 时改用定时器稍后重试: 不能立即补发,
            // 否则菜单开着期间 "投递 -> 跳过 -> 再投递" 会变成占满一个核的忙等
            if !with_app(App::on_worker) {
                unsafe {
                    SetTimer(Some(hwnd), TIMER_DEFERRED_WORKER, DEFERRED_RETRY_MS, None);
                }
            }
            LRESULT(0)
        }
        WM_SHOW_POPUP => {
            with_app(|a| a.show_popup(false));
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            with_app(|a| {
                a.hide_popup();
                a.schedule_refresh();
            });
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            // 休眠唤醒后物理监视器句柄可能失效, 重新枚举
            if lparam.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                with_app(|a| a.schedule_refresh());
            }
            LRESULT(1)
        }
        WM_SETTINGCHANGE => {
            if lparam_is_string(lparam, "ImmersiveColorSet") {
                with_app(|a| a.on_theme_change());
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_REFRESH => {
                    with_app(|a| a.on_refresh_timer());
                }
                TIMER_POPUP_WATCH => {
                    with_app(|a| a.on_popup_watch());
                }
                TIMER_DEFERRED_WORKER => unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_DEFERRED_WORKER);
                    // 仍在重入中就再等一会儿
                    if !with_app(App::on_worker) {
                        SetTimer(Some(hwnd), TIMER_DEFERRED_WORKER, DEFERRED_RETRY_MS, None);
                    }
                },
                TIMER_TRAY_RETRY => {
                    with_app(|a| {
                        if a.add_tray() {
                            unsafe {
                                let _ = KillTimer(Some(hwnd), TIMER_TRAY_RETRY);
                            }
                        }
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            with_app(|a| a.remove_tray());
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ if msg == taskbar_created_message() => {
            // explorer 重启: 重新添加托盘图标
            with_app(|a| {
                if a.add_tray() {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_TRAY_RETRY);
                    }
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1), // 双缓冲, 不需要擦背景
        WM_PAINT => {
            with_app(App::paint_popup);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                with_app(|a| a.hide_popup());
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with_app(|a| {
                a.drag = None;
                a.press = None;
                a.invalidate_popup();
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            with_app(|a| a.on_button_down(lparam));
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            with_app(|a| a.on_mouse_move(lparam));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_app(App::on_mouse_leave);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            with_app(|a| a.on_button_up(lparam));
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let over = with_app_value(|a| a.hover != Hover::Nothing).unwrap_or(false);
            if over {
                unsafe {
                    if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                        SetCursor(Some(c));
                        return LRESULT(1);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEWHEEL => {
            let delta = (wparam.0 >> 16) as u16 as i16;
            if delta != 0 {
                with_app(|a| a.step(delta > 0, WHEEL_STEP));
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            with_app(|a| a.on_key(wparam));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn taskbar_created_message() -> u32 {
    static MSG_ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MSG_ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// # Safety
/// `hinstance` 必须是本进程的模块句柄, 且同一进程内只调用一次。
unsafe fn register_classes(hinstance: HINSTANCE) -> Result<(), String> {
    let cursor = LoadCursorW(None, IDC_ARROW).map_err(|e| format!("加载光标失败: {e}"))?;
    let mut wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(main_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: HICON::default(),
        hCursor: cursor,
        hbrBackground: HBRUSH::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: CLASS_MAIN,
        hIconSm: HICON::default(),
    };
    if RegisterClassExW(&wc) == 0 {
        return Err(format!("注册主窗口类失败 (Win32 错误 {})", GetLastError().0));
    }
    wc.lpfnWndProc = Some(popup_proc);
    wc.lpszClassName = CLASS_POPUP;
    if RegisterClassExW(&wc) == 0 {
        return Err(format!("注册面板窗口类失败 (Win32 错误 {})", GetLastError().0));
    }
    Ok(())
}

/// 托盘程序入口: 创建窗口与托盘图标, 启动 DDC 工作线程, 进入消息循环。
/// 返回 `Ok` 表示用户从菜单退出了程序。
pub fn run() -> Result<(), String> {
    unsafe {
        // 已有实例在运行: 让它弹出面板, 本进程直接退出 (避免出现两个托盘图标)
        if let Ok(existing) = FindWindowW(CLASS_MAIN, PCWSTR::null()) {
            if !existing.0.is_null() {
                let _ = PostMessageW(Some(existing), WM_SHOW_POPUP, WPARAM(0), LPARAM(0));
                return Ok(());
            }
        }
        // 高 DPI: 面板在不同缩放的显示器上都要清晰
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let theme = Theme::load();
        let icon = theme::tray_icon(GetSystemMetrics(SM_CXSMICON), theme.icon_color())
            .map_err(|e| format!("创建托盘图标失败: {e}"))?;
        let hinstance: HINSTANCE = GetModuleHandleW(None).map_err(|e| format!("获取模块句柄失败: {e}"))?.into();
        register_classes(hinstance)?;

        let main = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_MAIN,
            w!("Twinkle RS"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
        .map_err(|e| format!("创建主窗口失败: {e}"))?;
        let popup = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS_POPUP,
            w!("Twinkle RS 亮度"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
        .map_err(|e| format!("创建面板窗口失败: {e}"))?;
        taskbar_created_message();

        let (tx, rx) = channel::<Job>();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let worker_shared = Arc::clone(&shared);
        // HWND 是裸指针, 不能跨线程传递; 转成整数交给工作线程
        let notify = main.0 as isize;
        std::thread::Builder::new()
            .name("ddc".into())
            .spawn(move || worker(rx, worker_shared, notify))
            .map_err(|e| format!("无法启动 DDC 工作线程: {e}"))?;

        APP.with(|slot| {
            *slot.borrow_mut() = Some(App {
                main,
                popup,
                icon,
                tx,
                shared,
                theme,
                strings: i18n::current(),
                canvas: None,
                hover: Hover::Nothing,
                press: None,
                drag: None,
                tracking_leave: false,
                visible: false,
                last_hide: 0,
                shown_at: 0,
                v4: false,
            })
        });
        let started = APP.with(|slot| {
            slot.borrow_mut().as_mut().is_some_and(|a| a.add_tray())
        });
        if !started {
            // 开机自启时 explorer 可能尚未就绪, 定时重试直到托盘就绪
            SetTimer(Some(main), TIMER_TRAY_RETRY, TRAY_RETRY_MS, None);
        }
        APP.with(|slot| {
            if let Some(a) = slot.borrow().as_ref() {
                send_job(&a.tx, &a.shared, Job::Refresh);
            }
        });

        let mut msg = MSG::default();
        // GetMessageW: >0 取到消息, 0 退出, -1 出错
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        APP.with(|slot| {
            if let Some(app) = slot.borrow_mut().take() {
                theme::destroy_icon(app.icon);
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn percent_and_raw_round_trip() {
        for v in 0..=100u32 {
            assert_eq!(percent(raw_value(v, 100), 100), v);
        }
        assert_eq!(percent(50, 200), 25);
        assert_eq!(raw_value(50, 200), 100);
        assert_eq!(percent(10, 0), 0);
        assert_eq!(raw_value(120, 100), 100);
    }

    #[test]
    fn tooltip_lists_every_monitor() {
        let s = i18n::by_code("zh_Hans");
        let monitors = vec![
            MonitorInfo { name: "A".into(), primary: true, brightness: 63, max: 100 },
            MonitorInfo { name: "B".into(), primary: false, brightness: 128, max: 256 },
        ];
        assert_eq!(tooltip(&monitors, true, s), "Twinkle RS — A 63% | B 50%");
        assert_eq!(tooltip(&[], true, s), format!("Twinkle RS — {}", s.no_displays));
        assert_eq!(tooltip(&[], false, s), format!("Twinkle RS — {}", s.detecting));
    }

    #[test]
    fn popup_hugs_the_taskbar_whichever_side_it_is_on() {
        let work = RECT { left: 0, top: 0, right: 2560, bottom: 1400 };
        // 任务栏在底部: 贴着工作区右下角
        let icon = RECT { left: 2500, top: 1400, right: 2520, bottom: 1440 };
        assert_eq!(popup_position(&icon, &work, 300, 100, 0), (2260, 1300));
        // 任务栏在顶部: 贴着工作区右上角
        let work = RECT { top: 40, ..work };
        let icon = RECT { left: 1000, top: 0, right: 1020, bottom: 40 };
        assert_eq!(popup_position(&icon, &work, 300, 100, 0), (2260, 40));
        // 任务栏在左侧: 贴着工作区左下角
        let work = RECT { left: 60, top: 0, right: 2560, bottom: 1400 };
        let icon = RECT { left: 0, top: 600, right: 60, bottom: 640 };
        assert_eq!(popup_position(&icon, &work, 300, 100, 0), (60, 1300));
    }

    #[test]
    fn popup_size_scales_with_dpi() {
        assert_eq!(popup_size(1, 96), (356, 130));
        assert_eq!(popup_size(2, 96), (356, 203));
        assert_eq!(popup_size(1, 192), (712, 260));
        assert_eq!(popup_size(0, 96), (356, 120));
    }

    #[test]
    fn write_wide_truncates_and_terminates() {
        let mut buf = [0xFFu16; 5];
        write_wide(&mut buf, "abcdef");
        assert_eq!(buf, [97, 98, 99, 100, 0]);
    }

    #[test]
    fn mouse_pos_decodes_signed_coordinates() {
        let lparam = LPARAM(((-5i16) as u16 as isize) | ((10isize) << 16));
        assert_eq!(mouse_pos(lparam), (-5, 10));
    }

    #[test]
    fn distance_to_rect_is_zero_inside_and_grows_outside() {
        let rect = RECT { left: 100, top: 100, right: 200, bottom: 200 };
        assert_eq!(distance_to_rect(&rect, 150, 199), 0.0);
        // 任务栏图标紧贴在面板下方: 距离就是到下边缘的垂直距离
        assert_eq!(distance_to_rect(&rect, 150, 240), 40.0);
        // 右下角斜向: 3-4-5
        let d = distance_to_rect(&rect, 203, 204);
        assert!((d - 5.0).abs() < 1e-6, "{d}");
    }

    #[test]
    fn slider_position_maps_to_the_nearest_percent() {
        let (x0, x1) = (32, 343); // 本机 125% 缩放下滑块中心的实际活动范围
        assert_eq!(slider_percent(x0, x0, x1), 0);
        assert_eq!(slider_percent(x1, x0, x1), 100);
        assert_eq!(slider_percent(-5, x0, x1), 0);
        assert_eq!(slider_percent(9999, x0, x1), 100);
        // 45% 的"理想"位置是 171.95: 左右两个像素都应落到 45, 而不是向下取整成 44
        assert_eq!(slider_percent(171, x0, x1), 45);
        assert_eq!(slider_percent(172, x0, x1), 45);
        assert_eq!(slider_percent(227, x0, x1), 63);
        assert_eq!(slider_percent(100, 50, 50), 0);
    }

    fn one_monitor() -> Arc<Mutex<Shared>> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        with_shared(&shared, |s| {
            s.loaded = true;
            s.monitors.push(MonitorInfo { name: "Test".into(), primary: true, brightness: 63, max: 100 });
        });
        shared
    }

    /// 在独立线程里用全为空的窗口句柄构造 App 并执行 `f`。句柄为空时托盘/窗口 API 只会失败返回。
    /// 返回 `f` 是否在超时前跑完 —— 卡住说明又出现了嵌套加锁。
    fn with_dummy_app(tx: Sender<Job>, shared: Arc<Mutex<Shared>>, f: impl FnOnce(&mut App) + Send + 'static) -> bool {
        let (done_tx, done_rx) = channel::<()>();
        std::thread::spawn(move || {
            let mut app = App {
                main: HWND::default(),
                popup: HWND::default(),
                icon: HICON::default(),
                tx,
                shared,
                theme: Theme::load(),
                strings: i18n::by_code("zh_Hans"),
                canvas: None,
                hover: Hover::Nothing,
                press: None,
                drag: None,
                tracking_leave: false,
                visible: false,
                last_hide: 0,
                shown_at: 0,
                v4: false,
            };
            f(&mut app);
            let _ = done_tx.send(());
        });
        done_rx.recv_timeout(Duration::from_secs(5)).is_ok()
    }

    #[test]
    fn update_tip_returns_promptly() {
        // 回归: update_tip 曾在一条语句里对 Shared 加两次锁, 首次刷新完成后 UI 线程就自死锁
        let (tx, _rx) = channel::<Job>();
        assert!(with_dummy_app(tx, one_monitor(), |a| a.update_tip()), "update_tip 卡住了");
    }

    #[test]
    fn step_adjusts_the_primary_monitor_and_coalesces_when_busy() {
        let shared = one_monitor();
        let (tx, rx) = channel::<Job>();
        assert!(with_dummy_app(tx, Arc::clone(&shared), |a| {
            a.step(true, 2);
            a.step(false, 5);
        }));
        // 没有工作线程把 busy 复位: 第一步直接发进通道, 第二步被合并为待处理请求
        let mut sent = Vec::new();
        while let Ok(Job::Set { monitor, raw }) = rx.try_recv() {
            sent.push((monitor, raw));
        }
        assert_eq!(sent, vec![(0, 65)]);
        let (pending, shown) = with_shared(&shared, |s| (s.pending, s.monitors[0].brightness));
        assert_eq!(pending, Some((0, 60)));
        assert_eq!(shown, 60, "界面应立即显示最后一次请求的值");
    }

    /// 32 位 top-down BMP, 纯标准库可写的最简图片格式。
    fn write_bmp(path: &std::path::Path, w: i32, h: i32, bgra: &[u32]) {
        let mut data = Vec::with_capacity(54 + bgra.len() * 4);
        data.extend_from_slice(b"BM");
        data.extend_from_slice(&(54 + bgra.len() as u32 * 4).to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&54u32.to_le_bytes());
        data.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER
        data.extend_from_slice(&w.to_le_bytes());
        data.extend_from_slice(&(-h).to_le_bytes()); // 负高度 = top-down
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&32u16.to_le_bytes());
        data.extend_from_slice(&[0u8; 24]); // BI_RGB + 分辨率/颜色数全 0
        for p in bgra {
            data.extend_from_slice(&p.to_le_bytes());
        }
        std::fs::write(path, data).unwrap();
    }

    /// 不需要真实窗口: 把面板在亮/暗两种主题下各渲染一遍存成 BMP, 供肉眼检查配色与截断。
    /// 用环境变量 TWINKLE_RS_RENDER_DIR 指定输出目录, 未设置时跳过。
    #[test]
    fn render_popup_in_both_themes() {
        let Ok(dir) = std::env::var("TWINKLE_RS_RENDER_DIR") else { return };
        let monitors = [
            MonitorInfo { name: "Philips 24M1N5500Z".into(), primary: true, brightness: 63, max: 100 },
            MonitorInfo { name: "Dell U2723QE".into(), primary: false, brightness: 45, max: 100 },
        ];
        for (label, dark) in [("light", false), ("dark", true)] {
            let theme = Theme { dark, taskbar_dark: dark, accent: [0x00, 0x78, 0xD7] };
            let (w, h) = popup_size(monitors.len(), 120);
            let mut cv = Canvas::new(w, h, 120).expect("创建离屏画布失败");
            draw(&mut cv, 120, &monitors, true, Hover::Nothing, None, Some(0), &theme, i18n::by_code("zh_Hans"));
            let px = unsafe { std::slice::from_raw_parts(cv.px, (w * h) as usize) };
            write_bmp(&std::path::Path::new(&dir).join(format!("popup_{label}.bmp")), w, h, px);
            // 边框内侧一点的像素应当正好是背景色
            let bg = bgra(theme.palette().bg, 255);
            assert_eq!(px[(h / 2 * w + w / 2) as usize], bg, "{label} 主题背景色不对");
        }
    }
}

