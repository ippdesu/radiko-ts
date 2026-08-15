use anyhow::{anyhow, Result};
use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

/// JST 固定 +09:00（radiko 无夏令时）
pub fn jst() -> FixedOffset {
    FixedOffset::east_opt(9 * 3600).expect("JST offset")
}

pub fn now_jst() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&jst())
}

/// 解析 YYYYMMDDHHMMSS（JST）为 DateTime
pub fn parse_ts(s: &str) -> Result<DateTime<FixedOffset>> {
    let naive = NaiveDateTime::parse_from_str(s, "%Y%m%d%H%M%S")
        .map_err(|e| anyhow!("无法解析时间 {s}: {e}"))?;
    jst()
        .from_local_datetime(&naive)
        .single()
        .ok_or_else(|| anyhow!("JST 转换失败: {s}"))
}

pub fn fmt_ts(dt: &DateTime<FixedOffset>) -> String {
    dt.format("%Y%m%d%H%M%S").to_string()
}

/// 清理 Windows 非法文件名字符
pub fn sanitize_filename(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            out.push('_');
        } else {
            out.push(c);
        }
    }
    let t = out.trim();
    if t.is_empty() { "untitled".to_string() } else { t.to_string() }
}

/// 随机 16 进制串（lsid 用）
pub fn random_hex(n: usize) -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..n).map(|_| format!("{:x}", rng.gen_range(0..16))).collect()
}
