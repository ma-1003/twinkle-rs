#![windows_subsystem = "windows"]

fn main() {
    if let Err(e) = twinkle_rs::tray::run() {
        // 托盘程序没有控制台, 启动失败只能弹框告知
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                None,
                &windows::core::HSTRING::from(e),
                windows::core::w!("Twinkle RS"),
                windows::Win32::UI::WindowsAndMessaging::MB_OK | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
            );
        }
    }
}
