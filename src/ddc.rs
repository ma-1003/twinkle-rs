//! 显示器枚举与 DDC/CI 控制 (Windows Monitor Configuration API, dxva2.dll)。
//!
//! 调用序列对应 Twinkle Tray 的原生模块 node-ddcci (`tt_ddcci.cc`):
//! 1. `EnumDisplayMonitors` + `GetMonitorInfoW`             -> HMONITOR 与 GDI 名 (`\\.\DISPLAY1`)
//! 2. `GetPhysicalMonitorsFromHMONITOR`                     -> 物理监视器句柄 (DDC/CI 用)
//! 3. `EnumDisplayDevicesW(EDD_GET_DEVICE_INTERFACE_NAME)`  -> 设备键 (跨重启的稳定标识)
//! 4. `GetVCPFeatureAndVCPFeatureReply` / `SetVCPFeature`   -> 读写 VCP 码
//!
//! 所有调用都可能阻塞数十毫秒到数秒 (I2C 超时), 调用方应放在工作线程上执行。
//! 物理监视器句柄只在创建它的线程上使用: `Monitor` 的写操作要求 `&mut self`。

use std::fmt;
use std::thread::sleep;
use std::time::Duration;

use windows::core::{BSTR, HSTRING, PCWSTR};
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitor, DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
    GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR,
    GetVCPFeatureAndVCPFeatureReply, QueryDisplayConfig, SetMonitorBrightness, SetVCPFeature,
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, PHYSICAL_MONITOR, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{
    GetLastError, ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_CHECKSUM, ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND,
    ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_LENGTH, ERROR_GRAPHICS_DDCCI_MONITOR_RETURNED_INVALID_TIMING_STATUS_BYTE,
    ERROR_GRAPHICS_I2C_ERROR_RECEIVING_DATA, ERROR_GRAPHICS_I2C_ERROR_TRANSMITTING_DATA, HANDLE, LPARAM, LUID, RECT,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
};

/// 常用 VCP 码 (MCCS 2.2)
pub mod vcp {
    pub const NEW_CONTROL_VALUE: u8 = 0x02;
    pub const LUMINANCE: u8 = 0x10;
    pub const CONTRAST: u8 = 0x12;
    pub const BACKLIGHT_CONTROL: u8 = 0x13;
    pub const INPUT_SOURCE: u8 = 0x60;
    pub const AUDIO_SPEAKER_VOLUME: u8 = 0x62;
    pub const BACKLIGHT_LEVEL_WHITE: u8 = 0x6B;
    pub const POWER_MODE: u8 = 0xD6;
    pub const VERSION: u8 = 0xDF;

    /// VCP 0xD6 电源状态的取值
    pub const POWER_ON: u32 = 0x01;
    pub const POWER_STANDBY: u32 = 0x04;
    pub const POWER_OFF: u32 = 0x05;
}

/// DDC/CI 调用失败, 内含 `GetLastError` 返回的 Win32 错误码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DdcError(pub u32);

impl fmt::Display for DdcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DDC/CI 错误 0x{:08X}", self.0)
    }
}

/// 物理监视器句柄的 RAII 包装; 离开作用域时调用 `DestroyPhysicalMonitor`。
struct PhysMonitor(HANDLE);

impl Drop for PhysMonitor {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyPhysicalMonitor(self.0);
        }
    }
}

enum Backend {
    DdcLow(PhysMonitor),
    DdcHigh { handle: PhysMonitor, min: u32 },
    HdrSdr { adapter_id: LUID, target_id: u32 },
    Wmi { instance_name: String },
}

/// 一台可通过 DDC/CI、HDR SDR 白电平或 WMI 控制的显示器。
pub struct Monitor {
    /// 稳定标识: 设备接口路径去掉 `#{GUID}` 后缀, 如 `\\?\DISPLAY#PHLC28B#5&35b5b6a3&0&UID45317`
    pub id: String,
    /// 友好名称, 如 "Philips 24M1N5500Z"
    pub name: String,
    /// GDI 名, 如 `\\.\DISPLAY1`
    pub gdi: String,
    pub primary: bool,
    /// 亮度使用的 VCP 码: 优先 0x10 (Luminance), 显示器不支持时退回 0x13 / 0x6B
    pub vcp: u8,
    /// 亮度的原始最大值 (通常为 100)
    pub max: u32,
    /// 枚举时探测到的亮度原始值 (即 `enumerate()` 返回那一刻的读数)
    pub initial_brightness: u32,
    backend: Backend,
}

impl Monitor {
    /// 读取亮度, 返回 (当前原始值, 最大值)。
    pub fn brightness(&self) -> Result<(u32, u32), DdcError> {
        match &self.backend {
            Backend::DdcLow(h) => unsafe { read_vcp(h.0, self.vcp) },
            Backend::DdcHigh { handle, min } => {
                let (cur, _, max) = unsafe { read_high_level(handle.0)? };
                Ok((cur.saturating_sub(*min), max.saturating_sub(*min).max(1)))
            }
            Backend::HdrSdr { adapter_id, target_id } => {
                let pct = read_sdr_white_level(*adapter_id, *target_id).ok_or(DdcError(1))?;
                Ok((pct, 100))
            }
            Backend::Wmi { instance_name } => {
                let cur = wmi_get_brightness(instance_name).ok_or(DdcError(1))?;
                Ok((cur, 100))
            }
        }
    }

    /// 写入亮度的原始值。
    pub fn set_brightness(&mut self, raw: u32) -> Result<(), DdcError> {
        let clamped = raw.min(self.max);
        match &self.backend {
            Backend::DdcLow(h) => unsafe { write_vcp(h.0, self.vcp, clamped) },
            Backend::DdcHigh { handle, min } => unsafe { write_high_level(handle.0, *min + clamped) },
            Backend::HdrSdr { adapter_id, target_id } => {
                write_sdr_white_level(*adapter_id, *target_id, clamped).then_some(()).ok_or(DdcError(1))
            }
            Backend::Wmi { instance_name } => {
                wmi_set_brightness(instance_name, clamped).then_some(()).ok_or(DdcError(1))
            }
        }
    }

    /// 读取任意 VCP 码, 返回 (当前值, 最大值)。
    pub fn get_vcp(&self, code: u8) -> Result<(u32, u32), DdcError> {
        let h = match &self.backend {
            Backend::DdcLow(h) | Backend::DdcHigh { handle: h, .. } => h.0,
            Backend::HdrSdr { .. } | Backend::Wmi { .. } => return Err(DdcError(0xC026_2584)),
        };
        unsafe { read_vcp(h, code) }
    }

    /// 写入任意 VCP 码。
    pub fn set_vcp(&mut self, code: u8, value: u32) -> Result<(), DdcError> {
        let h = match &self.backend {
            Backend::DdcLow(h) | Backend::DdcHigh { handle: h, .. } => h.0,
            Backend::HdrSdr { .. } | Backend::Wmi { .. } => return Err(DdcError(0xC026_2584)),
        };
        unsafe { write_vcp(h, code, value) }
    }

    /// 用 VCP 0xD6 让显示器进入待机。注意: 之后只能靠 DDC/CI 或显示器的实体按键唤醒。
    pub fn power_off(&mut self) -> Result<(), DdcError> {
        self.set_vcp(vcp::POWER_MODE, vcp::POWER_STANDBY)
    }

    /// 用 VCP 0xD6 唤醒显示器。
    pub fn power_on(&mut self) -> Result<(), DdcError> {
        self.set_vcp(vcp::POWER_MODE, vcp::POWER_ON)
    }
}

/// 可重试的瞬时 DDC/CI 错误 (I2C 总线抖动 / 报文损坏), 对应 `isTransientDdcError`。
fn is_transient(err: u32) -> bool {
    let e = err as i32;
    e == ERROR_GRAPHICS_I2C_ERROR_TRANSMITTING_DATA.0
        || e == ERROR_GRAPHICS_I2C_ERROR_RECEIVING_DATA.0
        || e == ERROR_GRAPHICS_DDCCI_MONITOR_RETURNED_INVALID_TIMING_STATUS_BYTE.0
        || e == ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND.0
        || e == ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_LENGTH.0
        || e == ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_CHECKSUM.0
}

/// 执行一次 DDC/CI 操作, 遇到瞬时错误最多尝试 3 次 (间隔 50ms)。
unsafe fn retry(mut op: impl FnMut() -> bool) -> Result<(), DdcError> {
    let mut last = 0;
    for attempt in 0..3 {
        if attempt > 0 {
            sleep(Duration::from_millis(50));
        }
        if op() {
            return Ok(());
        }
        last = GetLastError().0;
        if !is_transient(last) {
            break;
        }
    }
    Err(DdcError(last))
}

/// # Safety
/// `handle` 必须是有效的物理监视器句柄, 且期间没有其它线程并发使用它。
unsafe fn read_vcp(handle: HANDLE, code: u8) -> Result<(u32, u32), DdcError> {
    let (mut cur, mut max) = (0u32, 0u32);
    retry(|| GetVCPFeatureAndVCPFeatureReply(handle, code, None, &mut cur, Some(&mut max)) != 0)?;
    Ok((cur, max))
}

/// # Safety
/// 同 [`read_vcp`]。
unsafe fn write_vcp(handle: HANDLE, code: u8, value: u32) -> Result<(), DdcError> {
    retry(|| SetVCPFeature(handle, code, value) != 0)
}

/// High-Level Monitor API 读取亮度 (返回 cur, min, max)。
///
/// # Safety
/// `handle` 必须是有效的物理监视器句柄。
unsafe fn read_high_level(handle: HANDLE) -> Result<(u32, u32, u32), DdcError> {
    let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
    retry(|| GetMonitorBrightness(handle, &mut min, &mut cur, &mut max) != 0)?;
    Ok((cur, min, max))
}

/// High-Level Monitor API 写入亮度。
///
/// # Safety
/// `handle` 必须是有效的物理监视器句柄。
unsafe fn write_high_level(handle: HANDLE, value: u32) -> Result<(), DdcError> {
    retry(|| SetMonitorBrightness(handle, value) != 0)
}

/// Windows SDR 白电平 (1000..=6000, 对应 80..=480 nits) <-> 0..=100 百分比。
fn sdr_level_to_percent(level: u32) -> u32 {
    level.saturating_sub(1000).min(5000) / 50
}

fn percent_to_sdr_level(pct: u32) -> u32 {
    1000 + pct.min(100) * 50
}

#[repr(C)]
struct SetSdrWhiteLevelPacket {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    sdr_white_level: u32,
    final_value: u8,
}

const DISPLAYCONFIG_DEVICE_INFO_SET_SDR_WHITE_LEVEL: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-17);

struct HdrTarget {
    gdi: String,
    key: String,
    friendly: String,
    adapter_id: LUID,
    target_id: u32,
    initial_pct: u32,
}

fn read_sdr_white_level(adapter_id: LUID, target_id: u32) -> Option<u32> {
    unsafe {
        let mut sdr = DISPLAYCONFIG_SDR_WHITE_LEVEL {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                size: std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                adapterId: adapter_id,
                id: target_id,
            },
            SDRWhiteLevel: 0,
        };
        if DisplayConfigGetDeviceInfo(&mut sdr.header) != 0 {
            return None;
        }
        Some(sdr_level_to_percent(sdr.SDRWhiteLevel))
    }
}

fn write_sdr_white_level(adapter_id: LUID, target_id: u32, pct: u32) -> bool {
    unsafe {
        let pkt = SetSdrWhiteLevelPacket {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_SET_SDR_WHITE_LEVEL,
                size: std::mem::size_of::<SetSdrWhiteLevelPacket>() as u32,
                adapterId: adapter_id,
                id: target_id,
            },
            sdr_white_level: percent_to_sdr_level(pct),
            final_value: 1,
        };
        DisplayConfigSetDeviceInfo(&pkt.header) == 0
    }
}

/// 查询当前已开启 HDR 且支持 SDR 白电平调节的活动显示路径。
fn hdr_targets() -> Vec<HdrTarget> {
    let mut out = Vec::new();
    unsafe {
        let (mut n_paths, mut n_modes) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n_paths, &mut n_modes).0 != 0 {
            return out;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n_paths as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); n_modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut n_paths, paths.as_mut_ptr(), &mut n_modes, modes.as_mut_ptr(), None).0 != 0 {
            return out;
        }
        for p in &paths[..n_paths as usize] {
            let mut adv = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                    size: std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                    adapterId: p.targetInfo.adapterId,
                    id: p.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut adv.header) != 0 || (adv.Anonymous.value & 0x2) == 0 {
                continue;
            }
            let Some(initial_pct) = read_sdr_white_level(p.targetInfo.adapterId, p.targetInfo.id) else {
                continue;
            };
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: p.sourceInfo.adapterId,
                    id: p.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: p.targetInfo.adapterId,
                    id: p.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut tgt.header) != 0 {
                continue;
            }
            let path = utf16(&tgt.monitorDevicePath);
            let key = path.split("#{").next().unwrap_or(&path).to_owned();
            out.push(HdrTarget {
                gdi: utf16(&src.viewGdiDeviceName),
                key,
                friendly: utf16(&tgt.monitorFriendlyDeviceName),
                adapter_id: p.targetInfo.adapterId,
                target_id: p.targetInfo.id,
                initial_pct,
            });
        }
    }
    out
}

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize(); }
        }
    }
}

unsafe fn wmi_connect() -> Option<(ComGuard, IWbemServices)> {
    let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
    let guard = ComGuard(hr.is_ok());
    let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
    let ns = BSTR::from(r"root\WMI");
    let svc = locator.ConnectServer(&ns, &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None).ok()?;
    let _ = CoSetProxyBlanket(
        &svc,
        10, // RPC_C_AUTHN_WINNT
        0,  // RPC_C_AUTHZ_NONE
        None,
        RPC_C_AUTHN_LEVEL_CALL,
        RPC_C_IMP_LEVEL_IMPERSONATE,
        None,
        EOAC_NONE,
    );
    Some((guard, svc))
}

unsafe fn wmi_get_str(obj: &IWbemClassObject, prop: PCWSTR) -> Option<String> {
    let mut var = VARIANT::default();
    obj.Get(prop, 0, &mut var, None, None).ok()?;
    let bstr = &var.Anonymous.Anonymous.Anonymous.bstrVal;
    let s = bstr.to_string();
    Some(s)
}

unsafe fn wmi_get_u32(obj: &IWbemClassObject, prop: PCWSTR) -> Option<u32> {
    let mut var = VARIANT::default();
    obj.Get(prop, 0, &mut var, None, None).ok()?;
    let v = &var.Anonymous.Anonymous;
    // VT_UI1 = 17, VT_I4 = 3, VT_UI4 = 19
    match v.vt.0 {
        17 => Some(v.Anonymous.bVal as u32),
        3 => Some(v.Anonymous.lVal as u32),
        19 => Some(v.Anonymous.ulVal),
        _ => None,
    }
}

/// 将 WMI InstanceName (`DISPLAY\AUO1234\4&..._0`) 规范化为与设备键可比对的前缀 (`DISPLAY#AUO1234#4&...`)。
fn normalize_wmi_key(instance: &str) -> String {
    let trimmed = instance.strip_suffix("_0").unwrap_or(instance);
    trimmed.replace('\\', "#").to_ascii_uppercase()
}

fn wmi_enumerate() -> Vec<(String, u32)> {
    let mut out = Vec::new();
    unsafe {
        let Some((_guard, svc)) = wmi_connect() else { return out };
        let q = BSTR::from("SELECT InstanceName, CurrentBrightness FROM WmiMonitorBrightness");
        let Ok(enumerator) = svc.ExecQuery(&BSTR::from("WQL"), &q, WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None) else {
            return out;
        };
        let mut objs: [Option<IWbemClassObject>; 8] = [const { None }; 8];
        let mut ret = 0u32;
        if enumerator.Next(WBEM_INFINITE, &mut objs, &mut ret).is_ok() {
            for obj in objs[..ret as usize].iter().flatten() {
                if let (Some(inst), Some(cur)) = (
                    wmi_get_str(obj, windows::core::w!("InstanceName")),
                    wmi_get_u32(obj, windows::core::w!("CurrentBrightness")),
                ) {
                    out.push((inst, cur.min(100)));
                }
            }
        }
    }
    out
}

fn wmi_get_brightness(instance_name: &str) -> Option<u32> {
    wmi_enumerate().into_iter().find(|(inst, _)| inst == instance_name).map(|(_, cur)| cur)
}

fn wmi_set_brightness(instance_name: &str, pct: u32) -> bool {
    unsafe {
        let Some((_guard, svc)) = wmi_connect() else { return false };
        let class_name = BSTR::from("WmiMonitorBrightnessMethods");
        let mut class_obj: Option<IWbemClassObject> = None;
        if svc.GetObject(&class_name, Default::default(), None, Some(&mut class_obj), None).is_err() {
            return false;
        }
        let Some(class_obj) = class_obj else { return false };
        let method_name = BSTR::from("WmiSetBrightness");
        let mut in_sig: Option<IWbemClassObject> = None;
        if class_obj.GetMethod(&method_name, 0, &mut in_sig, std::ptr::null_mut()).is_err() {
            return false;
        }
        let Some(in_sig) = in_sig else { return false };
        let Ok(in_params) = in_sig.SpawnInstance(0) else { return false };

        let mut v_timeout = VARIANT::default();
        (*v_timeout.Anonymous.Anonymous).vt = windows::Win32::System::Variant::VT_I4;
        (*v_timeout.Anonymous.Anonymous).Anonymous.lVal = 1;
        let _ = in_params.Put(windows::core::w!("Timeout"), 0, &v_timeout, 0);

        let mut v_bright = VARIANT::default();
        (*v_bright.Anonymous.Anonymous).vt = windows::Win32::System::Variant::VT_UI1;
        (*v_bright.Anonymous.Anonymous).Anonymous.bVal = pct.min(100) as u8;
        let _ = in_params.Put(windows::core::w!("Brightness"), 0, &v_bright, 0);

        let path = BSTR::from(format!("WmiMonitorBrightnessMethods.InstanceName='{}'", instance_name.replace('\\', "\\\\")));
        svc.ExecMethod(&path, &method_name, Default::default(), None, &in_params, None, None).is_ok()
    }
}

/// 亮度 VCP 码的候选顺序, 同 `determineBrightnessVCPCode`。
const BRIGHTNESS_CODES: [u8; 3] = [vcp::LUMINANCE, vcp::BACKLIGHT_CONTROL, vcp::BACKLIGHT_LEVEL_WHITE];

/// # Safety
/// 同 [`read_vcp`]。
unsafe fn probe_brightness(handle: HANDLE) -> Option<(u8, u32, u32)> {
    BRIGHTNESS_CODES
        .into_iter()
        .find_map(|code| read_vcp(handle, code).ok().map(|(cur, max)| (code, cur, max)))
}

struct DisplayDev {
    name: String,
    adapter: String,
    key: String,
}

fn utf16(s: &[u16]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

/// 已连接到桌面的显示设备。
///
/// # Safety
/// 无前置条件 (内部调用 Win32 API)。
unsafe fn display_devices() -> Vec<DisplayDev> {
    let mut out = Vec::new();
    let mut adapter = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    let mut i = 0;
    while EnumDisplayDevicesW(None, i, &mut adapter, 0).as_bool() {
        i += 1;
        let adapter_name = utf16(&adapter.DeviceName);
        let mut dev = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let mut j = 0;
        while EnumDisplayDevicesW(PCWSTR::from_raw(adapter.DeviceName.as_ptr()), j, &mut dev, 1 /* EDD_GET_DEVICE_INTERFACE_NAME */).as_bool() {
            j += 1;
            // 只保留已连接到桌面、且不是镜像驱动的设备
            if dev.StateFlags.0 & 0x1 == 0 || dev.StateFlags.0 & 0x8 != 0 {
                continue;
            }
            let id = utf16(&dev.DeviceID);
            out.push(DisplayDev {
                name: utf16(&dev.DeviceName),
                adapter: adapter_name.clone(),
                key: id.split("#{").next().unwrap_or(&id).to_owned(),
            });
        }
    }
    out
}

unsafe extern "system" fn collect_monitor(hmon: HMONITOR, _hdc: HDC, _rc: *mut RECT, data: LPARAM) -> windows::core::BOOL {
    // SAFETY: data 指向 enumerate() 栈上的 Vec, 回调只在 EnumDisplayMonitors 调用期间同步执行
    let list = &mut *(data.0 as *mut Vec<HMONITOR>);
    list.push(hmon);
    windows::core::BOOL(1)
}

/// 枚举所有可控显示器: 优先识别已开启 HDR 的显示器 (DisplayConfig SDR 白电平) 与笔记本内置屏 (WMI),
/// 其余外接显示器优先走 DDC/CI Low-Level (0x10 / 0x13 / 0x6B), 失败时回退到 High-Level Monitor API。
pub fn enumerate() -> Vec<Monitor> {
    unsafe {
        let devices = display_devices();
        let hdrs = hdr_targets();
        let wmis = wmi_enumerate();

        let mut hmons: Vec<HMONITOR> = Vec::new();
        let _ = EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM(&mut hmons as *mut _ as isize));

        let disp_word = crate::i18n::current().display;
        let mut out = Vec::new();
        let mut seen_wmi = vec![false; wmis.len()];

        for hmon in hmons {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if !GetMonitorInfoW(hmon, &mut mi.monitorInfo).as_bool() {
                continue;
            }
            let gdi = utf16(&mi.szDevice);
            let primary = mi.monitorInfo.dwFlags & 1 /* MONITORINFOF_PRIMARY */ != 0;

            let mut n = 0u32;
            if GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut n).is_err() || n == 0 {
                continue;
            }
            let mut phys = vec![PHYSICAL_MONITOR::default(); n as usize];
            if GetPhysicalMonitorsFromHMONITOR(hmon, &mut phys).is_err() {
                continue;
            }

            for (i, pm) in phys.iter().enumerate() {
                let handle = PhysMonitor(pm.hPhysicalMonitor);
                let full = format!(r"{}\Monitor{}", gdi, i);
                let dev = devices.iter().find(|d| d.name == full).or_else(|| devices.iter().filter(|d| d.adapter == gdi).nth(i));
                let Some(dev) = dev else { continue };
                let dev_upper = dev.key.to_ascii_uppercase();

                // 1. HDR 模式: 通过 DisplayConfig SDR 白电平控制
                if let Some(hdr) = hdrs.iter().find(|h| h.key.eq_ignore_ascii_case(&dev.key) || h.gdi == gdi) {
                    let name = friendly_name(&dev.key)
                        .or_else(|| (!hdr.friendly.is_empty()).then_some(hdr.friendly.clone()))
                        .unwrap_or_else(|| format!("{disp_word} {}", out.len() + 1));
                    out.push(Monitor {
                        id: dev.key.clone(),
                        name: format!("{name} (HDR)"),
                        gdi: gdi.clone(),
                        primary,
                        vcp: vcp::LUMINANCE,
                        max: 100,
                        initial_brightness: hdr.initial_pct,
                        backend: Backend::HdrSdr { adapter_id: hdr.adapter_id, target_id: hdr.target_id },
                    });
                    continue;
                }

                // 2. 笔记本内置屏: 通过 WMI 控制
                if let Some((wi, (inst, cur))) = wmis.iter().enumerate().find(|(_, (inst, _))| dev_upper.contains(&normalize_wmi_key(inst))) {
                    seen_wmi[wi] = true;
                    out.push(Monitor {
                        id: dev.key.clone(),
                        name: friendly_name(&dev.key).unwrap_or_else(|| "内置显示器".into()),
                        gdi: gdi.clone(),
                        primary,
                        vcp: vcp::LUMINANCE,
                        max: 100,
                        initial_brightness: *cur,
                        backend: Backend::Wmi { instance_name: inst.clone() },
                    });
                    continue;
                }

                // 3. 标准外接屏: DDC/CI Low-Level -> High-Level 回退
                if let Some((vcp, initial, max)) = probe_brightness(handle.0) {
                    out.push(Monitor {
                        id: dev.key.clone(),
                        name: friendly_name(&dev.key).unwrap_or_else(|| format!("{disp_word} {}", out.len() + 1)),
                        gdi: gdi.clone(),
                        primary,
                        vcp,
                        max: max.max(1),
                        initial_brightness: initial,
                        backend: Backend::DdcLow(handle),
                    });
                } else if let Ok((cur, min, max)) = read_high_level(handle.0) {
                    if max > min {
                        out.push(Monitor {
                            id: dev.key.clone(),
                            name: friendly_name(&dev.key).unwrap_or_else(|| format!("{disp_word} {}", out.len() + 1)),
                            gdi: gdi.clone(),
                            primary,
                            vcp: vcp::LUMINANCE,
                            max: max - min,
                            initial_brightness: cur.saturating_sub(min),
                            backend: Backend::DdcHigh { handle, min },
                        });
                    }
                }
            }
        }

        // 兜底: 某些笔记本内置屏没有匹配到 PhysicalMonitor 时, 仍然把未归属的 WMI 屏幕暴露出来
        for (wi, (inst, cur)) in wmis.into_iter().enumerate() {
            if !seen_wmi[wi] {
                let norm = normalize_wmi_key(&inst);
                let matched_dev = devices.iter().find(|d| d.key.to_ascii_uppercase().contains(&norm));
                let id = matched_dev.map(|d| d.key.clone()).unwrap_or_else(|| format!(r"\\?\{norm}"));
                let name = friendly_name(&id).unwrap_or_else(|| "内置显示器".into());
                out.push(Monitor {
                    id,
                    name,
                    gdi: matched_dev.map(|d| d.adapter.clone()).unwrap_or_default(),
                    primary: out.is_empty(),
                    vcp: vcp::LUMINANCE,
                    max: 100,
                    initial_brightness: cur,
                    backend: Backend::Wmi { instance_name: inst },
                });
            }
        }
        out
    }
}

/// 常见 EDID 厂商码。
fn manufacturer(code: &str) -> &str {
    match code {
        "PHL" => "Philips",
        "DEL" => "Dell",
        "SAM" | "SEC" => "Samsung",
        "AOC" => "AOC",
        "ACI" | "AUS" => "ASUS",
        "BNQ" => "BenQ",
        "GSM" | "GWL" => "LG",
        "HWP" | "HPN" => "HP",
        "NEC" => "NEC",
        "MSK" => "MSI",
        "GSK" => "GIGABYTE",
        "VSC" => "ViewSonic",
        "ENC" => "EIZO",
        "SHP" => "Sharp",
        "SNY" => "Sony",
        "LEN" => "Lenovo",
        "HKC" => "HKC",
        "XMI" => "小米",
        other => other,
    }
}

/// 从 128 字节 EDID 中取出显示器型号, 并把开头的厂商码展开为厂商名 ("PHL24M1N5500Z" -> "Philips 24M1N5500Z")。
fn edid_name(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 {
        return None;
    }
    // 偏移 8-9: 厂商 ID, 三个 5 位字母 (1 基编码: 1 = 'A')
    let m = ((edid[8] as u16) << 8) | edid[9] as u16;
    let mfg: String = (0..3).map(|i| char::from(b'@' + ((m >> (10 - 5 * i)) & 0x1F) as u8)).collect();

    // 4 个详细描述符, 偏移 54 + 18*i; 标签 0xFC 为显示器名称
    let mut model = None;
    for i in 0..4 {
        let d = &edid[54 + 18 * i..54 + 18 * (i + 1)];
        if d[0..3] == [0, 0, 0] && d[3] == 0xFC {
            let text: String = d[5..18].iter().map(|&b| b as char).filter(|c| c.is_ascii_graphic()).collect();
            if !text.is_empty() {
                model = Some(text);
                break;
            }
        }
    }
    let model = model?;
    let vendor = manufacturer(&mfg);
    // 型号名通常以厂商码开头 ("PHL24M1N5500Z"), 把厂商码换成完整的厂商名
    Some(match model.strip_prefix(&mfg) {
        Some(rest) => format!("{vendor} {rest}"),
        None => format!("{vendor} {model}"),
    })
}

/// 由设备键推导注册表路径, 读取 EDID 得到友好名称。
/// 设备键形如 `\\?\DISPLAY#PHLC28B#5&35b5b6a3&0&UID45317`。
fn friendly_name(device_key: &str) -> Option<String> {
    let mut parts = device_key.strip_prefix(r"\\?\")?.split('#');
    let (class, pnp_id, instance) = (parts.next()?, parts.next()?, parts.next()?);
    let path = format!(r"SYSTEM\CurrentControlSet\Enum\{class}\{pnp_id}\{instance}\Device Parameters");
    let (hsub, hval) = (HSTRING::from(path), HSTRING::from("EDID"));
    let mut buf = [0u8; 256];
    let mut len = buf.len() as u32;
    // SAFETY: 参数均为有效的指针与长度
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &hsub,
            &hval,
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        )
    };
    if rc.0 != 0 || len as usize > buf.len() {
        return None;
    }
    edid_name(&buf[..len as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本机显示器 (Philips 24M1N5500Z) 的 EDID 头部与描述符。
    fn sample_edid() -> Vec<u8> {
        let mut e = vec![0u8; 128];
        // 厂商 ID: 'P'(16)<<10 | 'H'(8)<<5 | 'L'(12) = 0x410C
        e[8] = 0x41;
        e[9] = 0x0C;
        // 第 2 个详细描述符, 标签 0xFC = 显示器名称 (与本机实际 EDID 一致)
        let name = b"PHL24M1N5500Z";
        e[54 + 18 * 2..54 + 18 * 2 + 3].fill(0);
        e[54 + 18 * 2 + 3] = 0xFC;
        e[54 + 18 * 2 + 5..54 + 18 * 2 + 5 + name.len()].copy_from_slice(name);
        e
    }

    #[test]
    fn edid_name_expands_manufacturer_code() {
        assert_eq!(edid_name(&sample_edid()).as_deref(), Some("Philips 24M1N5500Z"));
    }

    #[test]
    fn edid_name_rejects_short_input() {
        assert!(edid_name(&[0u8; 64]).is_none());
    }

    #[test]
    fn transient_errors_are_classified() {
        assert!(is_transient(0xC0262582)); // ERROR_GRAPHICS_I2C_ERROR_TRANSMITTING_DATA
        assert!(is_transient(0xC026258B)); // ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_CHECKSUM
        assert!(!is_transient(0xC0262584)); // ERROR_GRAPHICS_DDCCI_VCP_NOT_SUPPORTED
        assert!(!is_transient(0));
    }

    #[test]
    fn utf16_stops_at_nul() {
        assert_eq!(utf16(&[0x41, 0x42, 0, 0x43]), "AB");
        assert_eq!(utf16(&[0x41, 0x42]), "AB");
    }

    #[test]
    fn sdr_white_level_round_trip() {
        assert_eq!(sdr_level_to_percent(1000), 0);
        assert_eq!(sdr_level_to_percent(6000), 100);
        assert_eq!(percent_to_sdr_level(50), 3500);
        assert_eq!(sdr_level_to_percent(percent_to_sdr_level(63)), 63);
    }

    #[test]
    fn wmi_key_normalizes_for_device_matching() {
        let inst = r"DISPLAY\AUO1234\4&1234abcd&0&UID265988_0";
        assert_eq!(normalize_wmi_key(inst), "DISPLAY#AUO1234#4&1234ABCD&0&UID265988");
    }
}
