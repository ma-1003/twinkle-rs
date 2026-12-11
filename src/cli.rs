//! 命令行接口 (`twinkle-rs-cli`)。
//!
//! ```text
//! twinkle-rs-cli list                         列出显示器
//! twinkle-rs-cli get  [显示器]                读取亮度
//! twinkle-rs-cli set  <0-100> [显示器]        设置亮度 (百分比)
//! twinkle-rs-cli off  [显示器]                待机 (VCP 0xD6=4; 之后需用 on 或实体按键唤醒)
//! twinkle-rs-cli on   [显示器]                唤醒 (VCP 0xD6=1)
//! twinkle-rs-cli sleep                        让 Windows 关闭显示器 (动一下鼠标即唤醒)
//! twinkle-rs-cli vcp get <码> [显示器]        读取任意 VCP 码
//! twinkle-rs-cli vcp set <码> <值> [显示器]   写入任意 VCP 码
//! ```
//!
//! "显示器" 可以是 `list` 输出里的序号 (从 1 开始), 或名称/设备键的一部分; 省略时作用于全部显示器。

use windows::Win32::System::Console::SetConsoleOutputCP;

use crate::ddc::{self, Monitor};
use crate::tray::{percent, raw_value};

const USAGE: &str = "\
用法: twinkle-rs-cli <命令> [参数]
  list                        列出可用 DDC/CI 控制的显示器
  get   [显示器]              读取亮度
  set   <0-100> [显示器]      设置亮度 (百分比)
  off   [显示器]              显示器待机 (VCP 0xD6=4; 之后需用 on 或实体按键唤醒)
  on    [显示器]              唤醒显示器 (VCP 0xD6=1)
  sleep                       让 Windows 关闭显示器 (动一下鼠标即唤醒)
  vcp get <码> [显示器]       读取 VCP 码
  vcp set <码> <值> [显示器]  写入 VCP 码
显示器: list 里的序号, 或名称/设备键的一部分; 省略时为全部。码与值可用 0x 前缀的十六进制。";

/// 解析命令行 (跳过程序名)。出错时返回给用户看的提示。
pub fn run(args: &[String]) -> Result<String, String> {
    let cmd = args.first().ok_or(USAGE.to_string())?;
    match cmd.as_str() {
        "list" | "ls" => {
            let monitors = ddc::enumerate();
            if monitors.is_empty() {
                return Err("没有检测到支持 DDC/CI 的显示器".into());
            }
            let mut out = String::from("序号  名称                              亮度     VCP   设备键\n");
            for (i, m) in monitors.iter().enumerate() {
                let level = m.brightness().map(|(cur, max)| format!("{cur}/{max}")).unwrap_or_else(|_| "读取失败".into());
                out.push_str(&format!(
                    "{:<4}  {:<32}  {:<8}  0x{:02X}  {}\n",
                    i + 1,
                    format!("{}{}", m.name, if m.primary { " (主)" } else { "" }),
                    level,
                    m.vcp,
                    m.id
                ));
            }
            Ok(out)
        }
        "get" => {
            let mut monitors = ddc::enumerate();
            let mut out = String::new();
            for i in select(&monitors, args.get(1).map(String::as_str))? {
                let m = &mut monitors[i];
                let (cur, max) = m.brightness().map_err(|e| format!("{}: {e}", m.name))?;
                out.push_str(&format!("{}: {cur}/{max} ({}%)\n", m.name, percent(cur, max)));
            }
            Ok(out)
        }
        "set" => {
            let value = parse_number(args.get(1)).ok_or("用法: twinkle-rs-cli set <0-100> [显示器]")?;
            if value > 100 {
                return Err("亮度是百分比, 取值范围为 0 到 100".into());
            }
            let mut monitors = ddc::enumerate();
            let mut out = String::new();
            for i in select(&monitors, args.get(2).map(String::as_str))? {
                let m = &mut monitors[i];
                let raw = raw_value(value, m.max);
                m.set_brightness(raw).map_err(|e| format!("{}: 写入失败, {e}", m.name))?;
                // 回读确认
                match m.brightness() {
                    Ok((cur, max)) => out.push_str(&format!("{}: {} -> {cur}/{max} ({}%)\n", m.name, value, percent(cur, max))),
                    Err(e) => out.push_str(&format!("{}: 已写入 {raw}, 但回读失败 ({e})\n", m.name)),
                }
            }
            Ok(out)
        }
        "off" | "on" => {
            let mut monitors = ddc::enumerate();
            let mut out = String::new();
            for i in select(&monitors, args.get(1).map(String::as_str))? {
                let m = &mut monitors[i];
                let result = if cmd == "off" { m.power_off() } else { m.power_on() };
                result.map_err(|e| format!("{}: {e}", m.name))?;
                out.push_str(&format!("{}: {}\n", m.name, if cmd == "off" { "已待机" } else { "已唤醒" }));
            }
            Ok(out)
        }
        "sleep" => {
            sleep_displays();
            Ok("已发送关闭显示器指令, 动一下鼠标即可唤醒\n".into())
        }
        "vcp" => {
            let action = args.get(1).ok_or(USAGE)?;
            let code = u8::try_from(parse_number(args.get(2)).ok_or(USAGE)?).map_err(|_| "VCP 码必须在 0 到 255 之间".to_string())?;
            let mut monitors = ddc::enumerate();
            let mut out = String::new();
            match action.as_str() {
                "get" => {
                    for i in select(&monitors, args.get(3).map(String::as_str))? {
                        let (cur, max) = monitors[i].get_vcp(code).map_err(|e| format!("{}: 0x{code:02X} 读取失败, {e}", monitors[i].name))?;
                        out.push_str(&format!("{}: vcp 0x{code:02X} = {cur} (最大 {max})\n", monitors[i].name));
                    }
                }
                "set" => {
                    let value = parse_number(args.get(3)).ok_or(USAGE)?;
                    if value > u32::from(u16::MAX) {
                        return Err("VCP 取值必须在 0 到 65535 之间".into());
                    }
                    for i in select(&monitors, args.get(4).map(String::as_str))? {
                        monitors[i].set_vcp(code, value).map_err(|e| format!("{}: 0x{code:02X} 写入失败, {e}", monitors[i].name))?;
                        out.push_str(&format!("{}: vcp 0x{code:02X} = {value}\n", monitors[i].name));
                    }
                }
                _ => return Err(USAGE.into()),
            }
            Ok(out)
        }
        "help" | "--help" | "-h" | "/?" => Ok(format!("{USAGE}\n")),
        _ => Err(format!("未知命令: {cmd}\n\n{USAGE}")),
    }
}

/// 解析十进制或 `0x` 前缀的十六进制数。
fn parse_number(s: Option<&String>) -> Option<u32> {
    let s = s?.trim();
    let (radix, digits) = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(rest) => (16, rest),
        None => (10, s),
    };
    u32::from_str_radix(digits, radix).ok()
}

/// 把用户给的 "显示器" 参数解析成下标列表。省略时为全部显示器。
fn select(monitors: &[Monitor], target: Option<&str>) -> Result<Vec<usize>, String> {
    let all = || (0..monitors.len()).collect::<Vec<_>>();
    let Some(target) = target else { return Ok(all()) };
    let target = target.trim();
    if target.is_empty() {
        return Ok(all());
    }
    if let Ok(n) = target.parse::<usize>() {
        if n >= 1 && n <= monitors.len() {
            return Ok(vec![n - 1]);
        }
    }
    let needle = target.to_lowercase();
    let hits: Vec<usize> = (0..monitors.len())
        .filter(|&i| monitors[i].name.to_lowercase().contains(&needle) || monitors[i].id.to_lowercase().contains(&needle))
        .collect();
    match hits.as_slice() {
        [i] => Ok(vec![*i]),
        [] => Err(format!("没有匹配 \"{target}\" 的显示器")),
        _ => Err(format!("\"{target}\" 匹配到多台显示器, 请改用序号")),
    }
}

/// 与托盘菜单的 "关闭显示器" 相同的实现。
fn sleep_displays() {
    // 复用托盘模块的实现; 两个二进制都链接同一个库
    crate::tray::sleep_displays();
}

/// 命令行入口: 输出按 UTF-8 编码写到控制台, 失败信息写到标准错误。
pub fn main() -> ! {
    // 让控制台按 UTF-8 解码输出, 否则中文的显示器名会乱码
    unsafe {
        let _ = SetConsoleOutputCP(65001);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&args) {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(text) => {
            eprintln!("{text}");
            1
        }
    };
    std::process::exit(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_decimal_and_hex() {
        assert_eq!(parse_number(Some(&"50".to_string())), Some(50));
        assert_eq!(parse_number(Some(&"0x10".to_string())), Some(16));
        assert_eq!(parse_number(Some(&" 0XD6 ".to_string())), Some(0xD6));
        assert_eq!(parse_number(Some(&"-1".to_string())), None);
        assert_eq!(parse_number(Some(&"".to_string())), None);
        assert_eq!(parse_number(None), None);
    }
}
