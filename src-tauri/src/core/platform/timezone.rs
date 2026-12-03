//! 系统时区 → IANA 名。
//!
//! MiniMax 的签到接口要求带 `timezone_id`（IANA 名，如 `Asia/Shanghai`），
//! 否则返回 `1406010011 invalid timezone_id`。两端取时区的方式不同：
//!
//! | 平台 | 来源 |
//! |---|---|
//! | Windows | 注册表 `TimeZoneKeyName`（如 `China Standard Time`），再查映射表 |
//! | macOS | `/etc/localtime` 符号链接指向 `.../zoneinfo/Asia/Shanghai`，本身就是 IANA 名 |
//!
//! 系统名查不到时返回 `None`，由调用方决定兜底（见 `core/tz.rs`）。

/// 当前系统时区的 IANA 名；识别不出来时 `None`。
#[cfg(windows)]
pub fn hint() -> Option<String> {
    let key = windows_tz_key_name()?;
    map_windows_to_iana(&key).map(|s| s.to_string())
}

#[cfg(target_os = "macos")]
pub fn hint() -> Option<String> {
    parse_zoneinfo(std::path::Path::new("/etc/localtime"))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn hint() -> Option<String> {
    None
}

/// 从 `/etc/localtime` 的链接目标里取出 IANA 名。
///
/// 常见形态：`/var/db/timezone/zoneinfo/Asia/Shanghai`。
/// 少数机器上 `/etc/localtime` 是实体文件（不是链接），此时读不到名字，返回 `None`。
#[cfg(target_os = "macos")]
fn parse_zoneinfo(path: &std::path::Path) -> Option<String> {
    const MARK: &str = "zoneinfo/";
    let target = std::fs::read_link(path).ok()?;
    let text = target.to_string_lossy();
    let idx = text.find(MARK)?;
    let name = text[idx + MARK.len()..].trim_matches('/');
    (!name.is_empty()).then(|| name.to_string())
}

/// 注册表里的 Windows 时区名（`China Standard Time` 这类）。
#[cfg(windows)]
fn windows_tz_key_name() -> Option<String> {
    // 直接读注册表（winreg），不起 reg.exe 子进程 —— 既是 GUI 无控制台应用，
    // 起控制台子进程会闪 cmd 窗，而且 reg 输出还有控制台编码问题
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let key = hklm
        .open_subkey(r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation")
        .ok()?;
    let value: String = key.get_value("TimeZoneKeyName").ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Windows 时区名 → IANA。表里没有的返回 `None`。
#[cfg(windows)]
fn map_windows_to_iana(key: &str) -> Option<&'static str> {
    let table: &[(&str, &str)] = &[
        ("China Standard Time", "Asia/Shanghai"),
        ("Taipei Standard Time", "Asia/Taipei"),
        ("Tokyo Standard Time", "Asia/Tokyo"),
        ("Korea Standard Time", "Asia/Seoul"),
        ("Singapore Standard Time", "Asia/Singapore"),
        ("SE Asia Standard Time", "Asia/Bangkok"),
        ("W. Australia Standard Time", "Australia/Perth"),
        ("AUS Eastern Standard Time", "Australia/Sydney"),
        ("India Standard Time", "Asia/Kolkata"),
        ("Eastern Standard Time", "America/New_York"),
        ("Central Standard Time", "America/Chicago"),
        ("Mountain Standard Time", "America/Denver"),
        ("Pacific Standard Time", "America/Los_Angeles"),
        ("GMT Standard Time", "Europe/London"),
        ("W. Europe Standard Time", "Europe/Berlin"),
        ("Romance Standard Time", "Europe/Paris"),
        ("Russian Standard Time", "Europe/Moscow"),
        ("UTC", "UTC"),
    ];
    table
        .iter()
        .find(|(win, _)| win.eq_ignore_ascii_case(key))
        .map(|(_, iana)| *iana)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn 从zoneinfo链接解析出iana名() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("zoneinfo").join("Asia").join("Shanghai");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, b"TZif").unwrap();
        let link = dir.path().join("localtime");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(parse_zoneinfo(&link).as_deref(), Some("Asia/Shanghai"));
    }

    #[test]
    fn 非链接的localtime不瞎猜() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("localtime");
        std::fs::write(&file, b"TZif").unwrap();
        assert_eq!(parse_zoneinfo(&file), None);
    }

    #[test]
    fn 本机时区能被识别() {
        // 真机断言只要求「能取到且像 IANA 名」，不绑定具体时区（CI runner 是 UTC）
        let zone = hint().expect("macOS 上应能从 /etc/localtime 解析出时区");
        assert!(zone == "UTC" || zone.contains('/'), "不像 IANA 名：{zone}");
    }
}
