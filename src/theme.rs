//! 系统主题 (亮/暗色、强调色) 与软件光栅化的托盘图标。

use windows::core::{BOOL, HSTRING};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, SetBitmapBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const DWM: &str = r"Software\Microsoft\Windows\DWM";

/// 读取 HKCU 下的 REG_DWORD; 键或值不存在时返回 None。
fn reg_dword(subkey: &str, value: &str) -> Option<u32> {
    let (hsub, hval) = (HSTRING::from(subkey), HSTRING::from(value));
    let mut data = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    // SAFETY: 缓冲区类型/长度匹配
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, &hsub, &hval, RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut len)) };
    (rc.0 == 0).then_some(data)
}

/// RGB 颜色 (与通道顺序无关的普通三元组)。
pub type Rgb = [u8; 3];

/// 当前系统主题。`dark` 决定面板配色, `taskbar_dark` 决定托盘图标用白色还是黑色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub dark: bool,
    pub taskbar_dark: bool,
    pub accent: Rgb,
}

impl Theme {
    pub fn load() -> Theme {
        // Win10 默认是深色任务栏; 值缺失 (旧系统) 时按浅色应用 + 深色任务栏处理
        let dark = reg_dword(PERSONALIZE, "AppsUseLightTheme") == Some(0);
        let taskbar_dark = reg_dword(PERSONALIZE, "SystemUsesLightTheme") != Some(1);
        // AccentColor 的布局是 0xAABBGGRR
        let accent = reg_dword(DWM, "AccentColor").map(|c| [c as u8, (c >> 8) as u8, (c >> 16) as u8]).unwrap_or([0x00, 0x78, 0xD7]);
        Theme { dark, taskbar_dark, accent }
    }

    /// 面板配色: 背景、边框、主文字、次级文字、滑条底色。
    pub fn palette(&self) -> Palette {
        if self.dark {
            Palette { bg: [0x2B, 0x2B, 0x2B], border: [0x00, 0x00, 0x00], text: [0xFF, 0xFF, 0xFF], secondary: [0xA0, 0xA0, 0xA0], track_rest: [0x54, 0x54, 0x54] }
        } else {
            Palette { bg: [0xF3, 0xF3, 0xF3], border: [0xAB, 0xAB, 0xAB], text: [0x1A, 0x1A, 0x1A], secondary: [0x6E, 0x6E, 0x6E], track_rest: [0xBF, 0xBF, 0xBF] }
        }
    }

    /// 托盘图标的前景色: 深色任务栏用白色, 浅色任务栏用黑色。
    pub fn icon_color(&self) -> Rgb {
        if self.taskbar_dark { [0xFF, 0xFF, 0xFF] } else { [0x1A, 0x1A, 0x1A] }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Rgb,
    pub border: Rgb,
    pub text: Rgb,
    pub secondary: Rgb,
    pub track_rest: Rgb,
}

/// `COLORREF` 的布局是 0x00BBGGRR。
pub fn colorref(rgb: Rgb) -> COLORREF {
    COLORREF(rgb[0] as u32 | (rgb[1] as u32) << 8 | (rgb[2] as u32) << 16)
}

/// 32 位 DIB 里一个像素在内存中的布局是 BGRA, 即 u32 的 0xAARRGGBB。
#[inline]
pub fn bgra(rgb: Rgb, alpha: u8) -> u32 {
    (alpha as u32) << 24 | (rgb[0] as u32) << 16 | (rgb[1] as u32) << 8 | rgb[2] as u32
}

#[inline]
fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    let (pax, pay, bax, bay) = (px - ax, py - ay, bx - ax, by - ay);
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay)).clamp(0.0, 1.0);
    ((pax - bax * h).hypot(pay - bay * h)) - r
}

/// 中心在原点、半宽 `hw`、半高 `hh`、圆角半径 `r` 的圆角矩形的有向距离场。
#[inline]
pub(crate) fn sd_round_box(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let (qx, qy) = (px.abs() - (hw - r), py.abs() - (hh - r));
    (qx.max(0.0)).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// "太阳" 图标的有向距离场, 定义在 16x16 的设计坐标系里 (中心圆 + 8 条射线)。
/// 负值在图形内部。纯函数, 便于测试。
pub fn sun_sdf(x: f32, y: f32) -> f32 {
    let (px, py) = (x - 8.0, y - 8.0);
    let mut d = px.hypot(py) - 3.2;
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::TAU / 8.0;
        let (c, s) = (a.cos(), a.sin());
        d = d.min(sd_segment(px, py, c * 5.0, s * 5.0, c * 6.8, s * 6.8, 0.62));
    }
    d
}

/// 按有向距离场填充一个抗锯齿的形状。`px` 是 BGRA 像素缓冲 (top-down, 宽 `w`)。
///
/// # Safety
/// `px` 必须至少有 `w * h` 个元素。
pub unsafe fn fill_sdf(px: *mut u32, w: usize, h: usize, bbox: [i32; 4], color: Rgb, sdf: impl Fn(f32, f32) -> f32) {
    let [x0, y0, x1, y1] = bbox;
    let x0 = x0.max(0) as usize;
    let y0 = y0.max(0) as usize;
    let x1 = (x1 as usize).min(w);
    let y1 = (y1 as usize).min(h);
    for y in y0..y1 {
        for x in x0..x1 {
            let d = sdf(x as f32 + 0.5, y as f32 + 0.5);
            let a = (0.5 - d).clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let dst = px.add(y * w + x);
            let old = dst.read();
            let blend = |shift: u32, c: u8| ((old >> shift & 0xFF) as f32 * (1.0 - a) + c as f32 * a + 0.5) as u32;
            dst.write(0xFF00_0000 | blend(16, color[0]) << 16 | blend(8, color[1]) << 8 | blend(0, color[2]));
        }
    }
}

/// 生成 `size` x `size` 的太阳图标 (带 alpha 通道), 用于托盘。
pub fn tray_icon(size: i32, color: Rgb) -> windows::core::Result<HICON> {
    unsafe {
        let n = size.max(1) as usize;
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = n as i32;
        bmi.bmiHeader.biHeight = -(n as i32); // 负高度 = top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color_bmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;

        let mask = CreateBitmap(n as i32, n as i32, 1, 1, None);
        let zeros = vec![0u8; n * n / 8 + 1];
        SetBitmapBits(mask, zeros.len() as u32, zeros.as_ptr() as *const std::ffi::c_void);

        if !bits.is_null() {
            let px = std::slice::from_raw_parts_mut(bits as *mut u32, n * n);
            // 设计坐标 -> 像素: 距离按比例换算, 保证任意尺寸下都是 1px 宽的抗锯齿
            let k = 16.0 / n as f32;
            for y in 0..n {
                for x in 0..n {
                    let d = sun_sdf(x as f32 * k, y as f32 * k) * k;
                    let a = ((0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    px[y * n + x] = bgra(color, a);
                }
            }
        }

        let info = ICONINFO { fIcon: BOOL(1), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color_bmp };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(color_bmp.into());
        icon
    }
}

/// 销毁图标。`HICON` 为空时什么也不做。
///
/// # Safety
/// `icon` 必须是由本模块的 `tray_icon` 创建、且尚未被销毁 (或交给系统共享) 的图标句柄。
pub unsafe fn destroy_icon(icon: HICON) {
    if !icon.is_invalid() {
        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_is_solid_at_center_and_empty_in_corners() {
        assert!(sun_sdf(8.0, 8.0) < 0.0);
        assert!(sun_sdf(0.5, 0.5) > 0.0);
        assert!(sun_sdf(15.5, 15.5) > 0.0);
    }

    #[test]
    fn sun_has_eight_rays() {
        // 右侧射线 (角度 0) 的中点应在图形内, 两条射线之间 (22.5°) 应在图形外
        let (a, b) = (std::f32::consts::PI / 8.0, 5.9);
        assert!(sun_sdf(8.0 + 5.9, 8.0) < 0.0);
        assert!(sun_sdf(8.0 + a.cos() * b, 8.0 + a.sin() * b) > 0.0);
    }

    #[test]
    fn accent_color_is_abgr() {
        let c = 0xFFD7_7800u32; // AccentColor 的布局
        let rgb = [c as u8, (c >> 8) as u8, (c >> 16) as u8];
        assert_eq!(rgb, [0x00, 0x78, 0xD7]);
    }

    #[test]
    fn bgra_pixel_layout() {
        assert_eq!(bgra([0x11, 0x22, 0x33], 0xAA), 0xAA11_2233);
        assert_eq!(colorref([0x11, 0x22, 0x33]).0, 0x33_2211);
    }
}
