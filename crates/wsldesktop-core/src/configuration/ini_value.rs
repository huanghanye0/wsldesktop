pub fn parse_ini_bool(value: &str) -> Option<bool> {
    if value == "1" || value.eq_ignore_ascii_case("true") {
        Some(true)
    } else if value == "0" || value.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

pub fn parse_ini_integer(value: &str) -> Option<i32> {
    let value = value.trim_start_matches(c_whitespace);
    let (negative, digits) = if let Some(value) = value.strip_prefix('-') {
        (true, value)
    } else {
        (false, value.strip_prefix('+').unwrap_or(value))
    };
    let (radix, digits) = if let Some(value) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        (16, value)
    } else if digits.starts_with('0') {
        (8, digits)
    } else {
        (10, digits)
    };
    let magnitude = i64::from(u32::from_str_radix(digits, radix).ok()?);
    i32::try_from(if negative { -magnitude } else { magnitude }).ok()
}

pub fn parse_ini_size(value: &str) -> Option<u64> {
    let digits = value.trim_start_matches(c_whitespace);
    let digits = digits.strip_prefix('+').unwrap_or(digits);
    let end = digits
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(digits.len());
    let number = digits[..end].parse::<u64>().ok()?;
    let parsed_end = value.len() - digits.len() + end;
    if number == 0 && (!value.starts_with('0') || parsed_end != 1) {
        return None;
    }
    let factor = match &digits[end..] {
        "" | "B" => 1,
        "K" | "KB" => 1 << 10,
        "M" | "MB" => 1 << 20,
        "G" | "GB" => 1 << 30,
        "T" | "TB" => 1 << 40,
        _ => return None,
    };
    number.checked_mul(factor)
}

fn c_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

pub(super) fn canonical_value(key: &str, value: &str) -> String {
    let canonical = match key {
        "wsl2.memory" | "wsl2.swap" | "wsl2.defaultvhdsize" => {
            parse_ini_size(value).map(|value| value.to_string())
        }
        "wsl2.processors"
        | "wsl2.vmidletimeout"
        | "general.instanceidletimeout"
        | "experimental.initialautoproxytimeout"
        | "boot.inittimeout" => parse_ini_integer(value).map(|value| value.to_string()),
        "wsl2.localhostforwarding"
        | "wsl2.dnstunneling"
        | "wsl2.dnsproxy"
        | "wsl2.firewall"
        | "wsl2.autoproxy"
        | "wsl2.guiapplications"
        | "wsl2.gpusupport"
        | "wsl2.nestedvirtualization"
        | "wsl2.safemode"
        | "wsl2.debugconsole"
        | "wsl2.earlybootlogging"
        | "wsl2.isolatedistrocgroup"
        | "experimental.sparsevhd"
        | "experimental.hostaddressloopback"
        | "experimental.besteffortdnsparsing"
        | "boot.systemd"
        | "boot.protectbinfmt"
        | "automount.enabled"
        | "automount.mountfstab"
        | "automount.ldconfig"
        | "network.generatehosts"
        | "network.generateresolvconf"
        | "interop.enabled"
        | "interop.appendwindowspath"
        | "gpu.enabled"
        | "gpu.appendlibpath"
        | "time.usewindowstimezone" => parse_ini_bool(value).map(|value| value.to_string()),
        _ => None,
    };
    canonical.unwrap_or_else(|| value.into())
}
