use crate::error::AppError;
use crate::key;
use anyhow::{anyhow, bail, Result};
use reqwest::Client;

pub struct Auth {
    pub token: String,
    pub area: String,
}

const AUTH1_URL: &str = "https://radiko.jp/v2/api/auth1";
const AUTH2_URL: &str = "https://radiko.jp/v2/api/auth2";

/// 现行认证流程（2026 实测）：
/// 1. GET auth1（x-radiko-app: pc_html5, version: 0.0.1）-> token + keyoffset/keylength
/// 2. partial key = base64(full_key[offset..offset+len])
/// 3. GET auth2 -> 返回 "JP14,神奈川県,..."；OUT 表示区域外
pub async fn authenticate(client: &Client) -> Result<Auth> {
    let r = client
        .get(AUTH1_URL)
        .header("x-radiko-app", "pc_html5")
        .header("x-radiko-app-version", "0.0.1")
        .header("x-radiko-device", "pc")
        .header("x-radiko-user", "dummy_user")
        .send()
        .await?
        .error_for_status()?;
    let token = r
        .headers()
        .get("x-radiko-authtoken")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow!("auth1 响应缺少 X-Radiko-AuthToken"))?;
    let offset: usize = parse_hdr(r.headers(), "x-radiko-keyoffset")?;
    let length: usize = parse_hdr(r.headers(), "x-radiko-keylength")?;

    let full = key::full_key(client).await;
    let partial = key::partial_key(&full, offset, length);

    let r2 = client
        .get(AUTH2_URL)
        .header("x-radiko-device", "pc")
        .header("x-radiko-user", "dummy_user")
        .header("x-radiko-authtoken", &token)
        .header("x-radiko-partialkey", &partial)
        .send()
        .await?
        .error_for_status()?;
    let body = r2.text().await?;
    let area = body.split(',').next().unwrap_or("").trim().to_string();
    if area == "OUT" {
        bail!(AppError::GeoRestricted);
    }
    if area.is_empty() {
        bail!("auth2 响应异常: {body}");
    }
    Ok(Auth { token, area })
}

fn parse_hdr(h: &reqwest::header::HeaderMap, name: &str) -> Result<usize> {
    h.get(name)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| anyhow!("auth1 响应缺少 {name}"))?
        .trim()
        .parse::<usize>()
        .map_err(|e| anyhow!("{name} 解析失败: {e}"))
}
