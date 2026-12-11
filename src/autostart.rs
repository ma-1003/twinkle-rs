//! 开机自启: 写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (仅当前用户, 不需要管理员)。

use windows::core::HSTRING;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "twinkle-rs";

/// 当前可执行文件的完整路径。
fn exe_path() -> Result<String, String> {
    let mut buf = [0u16; 1024];
    // SAFETY: 缓冲区长度与传入的一致
    let n = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
    if n == 0 || n >= buf.len() {
        return Err("无法获取程序路径".into());
    }
    Ok(String::from_utf16_lossy(&buf[..n]))
}

/// Run 值里应写入的命令行: 路径带引号, 避免带空格的路径被截断。
fn run_command(path: &str) -> String {
    format!("\"{path}\"")
}

/// 是否已设置开机自启。
pub fn enabled() -> bool {
    let (hsub, hval) = (HSTRING::from(RUN_KEY), HSTRING::from(VALUE_NAME));
    // SAFETY: 只查询长度, 不写缓冲区
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, &hsub, &hval, RRF_RT_REG_SZ, None, None, None) };
    rc.0 == 0
}

/// 打开或关闭开机自启。
pub fn set(enable: bool) -> Result<(), String> {
    let (hsub, hval) = (HSTRING::from(RUN_KEY), HSTRING::from(VALUE_NAME));
    unsafe {
        if !enable {
            let rc = RegDeleteKeyValueW(HKEY_CURRENT_USER, &hsub, &hval);
            // 值本来就不存在也算成功
            return if rc.0 == 0 || rc.0 == 2 { Ok(()) } else { Err(format!("删除 Run 值失败 (Win32 错误 {})", rc.0)) };
        }
        let mut key = HKEY::default();
        let rc = RegCreateKeyW(HKEY_CURRENT_USER, &hsub, &mut key);
        if rc.0 != 0 {
            return Err(format!("打开 Run 键失败 (Win32 错误 {})", rc.0));
        }
        let command = run_command(&exe_path()?);
        let data: Vec<u8> = command.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect();
        let rc = RegSetValueExW(key, &hval, None, REG_SZ, Some(&data));
        let _ = RegCloseKey(key);
        if rc.0 != 0 {
            return Err(format!("写入 Run 值失败 (Win32 错误 {})", rc.0));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_command_quotes_path() {
        assert_eq!(run_command(r"C:\Tools With Space\twinkle-rs.exe"), r#""C:\Tools With Space\twinkle-rs.exe""#);
    }

    #[test]
    fn exe_path_points_at_this_binary() {
        let p = exe_path().unwrap();
        assert!(p.to_ascii_lowercase().ends_with(".exe"), "{p}");
    }
}
