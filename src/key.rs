use anyhow::Result;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use regex::Regex;
use reqwest::Client;
use std::sync::OnceLock;

/// 已知的 pc_html5 full key（playerCommon.js 提取失败时的回退值）
pub const FALLBACK_FULL_KEY: &str = "bcd151073c03b352e1ef2fd66c32209da9ca0afa";

const PLAYER_JS_URL: &str = "https://radiko.jp/apps/js/playerCommon.js";

fn key_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"RadikoJSPlayer\([^,]*,\s*['"]([^'"]*)['"],\s*['"]([0-9a-f]+)['"],\s*\{"#)
            .expect("full key regex")
    })
}

/// 优先从 playerCommon.js 动态提取 full key，失败时用已知常量
pub async fn full_key(client: &Client) -> String {
    match fetch_full_key(client).await {
        Ok(k) if !k.is_empty() => k,
        _ => FALLBACK_FULL_KEY.to_string(),
    }
}

async fn fetch_full_key(client: &Client) -> Result<String> {
    let js = client
        .get(PLAYER_JS_URL)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    Ok(key_re()
        .captures(&js)
        .filter(|c| c.get(1).map(|m| m.as_str() == "pc_html5").unwrap_or(false))
        .map(|c| c[2].to_string())
        .unwrap_or_default())
}

/// partial key = base64( full_key[offset..offset+length] )
pub fn partial_key(full: &str, offset: usize, length: usize) -> String {
    let slice = &full[offset..offset + length];
    B64.encode(slice.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_key_matches_probe() {
        // 验证向量：offset=8 length=16 -> M2MwM2IzNTJlMWVmMmZkNg==
        assert_eq!(
            partial_key(FALLBACK_FULL_KEY, 8, 16),
            "M2MwM2IzNTJlMWVmMmZkNg=="
        );
    }

    #[test]
    fn regex_matches_player_js_pattern() {
        let sample = "var x = new RadikoJSPlayer(a, 'pc_html5', 'bcd151073c03b352e1ef2fd66c32209da9ca0afa', {";
        let caps = key_re().captures(sample).expect("should match");
        assert_eq!(&caps[1], "pc_html5");
        assert_eq!(&caps[2], "bcd151073c03b352e1ef2fd66c32209da9ca0afa");
    }
}
