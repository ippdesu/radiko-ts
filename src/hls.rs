use crate::auth::Auth;
use crate::error::AppError;
use crate::util;
use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, FixedOffset};
use reqwest::Client;

#[derive(Debug, Clone)]
pub struct Segment {
    pub url: String,
    /// 从分片 URL 文件名解析出的 JST 时间（用于排序与去重）
    pub ts: DateTime<FixedOffset>,
}

pub struct M3u8Params {
    pub station: String,
    /// YYYYMMDDHHMMSS
    pub ft: String,
    /// YYYYMMDDHHMMSS
    pub to: String,
    pub lsid: String,
}

pub struct Window {
    pub segments: Vec<Segment>,
    pub endlist: bool,
}

/// 拉取一个时间窗口（master -> medialist），返回窗口内分片
/// 窗口固定约 3 片（15s），seek 可任意快进；seek >= to 时返回 EXT-X-ENDLIST
pub async fn fetch_window(
    client: &Client,
    pcu: &str,
    params: &M3u8Params,
    seek: &DateTime<FixedOffset>,
    auth: &Auth,
) -> Result<Window> {
    let sep = if pcu.contains('?') { '&' } else { '?' };
    let url = format!(
        "{pcu}{sep}station_id={}&start_at={}&ft={}&end_at={}&to={}&seek={}&l=15&lsid={}&type=b",
        params.station,
        params.ft,
        params.ft,
        params.to,
        params.to,
        util::fmt_ts(seek),
        params.lsid
    );
    let body = get_with_auth(client, &url, auth).await?;

    // master 清单：取第一个 http 行作为 medialist 地址
    if let Some(variant) = body.lines().find(|l| l.trim().starts_with("http")) {
        let variant = variant.trim().to_string();
        if body.contains("#EXT-X-STREAM-INF") {
            let media = get_with_auth(client, &variant, auth).await?;
            return parse_media(&media);
        }
        // 罕见情况：直接就是 media playlist
        return parse_media(&body);
    }
    bail!("playlist 响应中没有找到流地址: {pcu}");
}

pub fn parse_media(text: &str) -> Result<Window> {
    let mut segs = Vec::new();
    let mut endlist = false;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if l.starts_with("#EXT-X-ENDLIST") {
            endlist = true;
        } else if l.starts_with('#') {
            continue;
        } else if l.starts_with("http") {
            segs.push(Segment {
                url: l.to_string(),
                ts: ts_from_url(l)?,
            });
        }
    }
    Ok(Window { segments: segs, endlist })
}

/// 从分片 URL 解析时间：.../20260101_010000_xxx.aac
fn ts_from_url(url: &str) -> Result<DateTime<FixedOffset>> {
    let name = url.rsplit('/').next().unwrap_or("");
    let ts = name
        .get(..15)
        .ok_or_else(|| anyhow!("分片 URL 无法解析时间: {url}"))?;
    util::parse_ts(&ts.replace('_', "")).map_err(|e| anyhow!("分片时间解析失败 {url}: {e}"))
}

fn classify_http_error(status: u16, body: &str) -> anyhow::Error {
    let normalized = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let snippet = if normalized.chars().count() > 200 {
        let s: String = normalized.chars().take(200).collect();
        format!("{s}...")
    } else {
        normalized
    };
    let detail = if snippet.is_empty() {
        String::new()
    } else {
        format!("（{snippet}）")
    };
    if matches!(status, 400 | 403 | 404) {
        anyhow!(AppError::TimefreeUnavailable { status, detail })
    } else {
        anyhow!("playlist 请求失败: HTTP {status}{detail}")
    }
}

async fn get_with_auth(client: &Client, url: &str, auth: &Auth) -> Result<String> {
    let resp = client
        .get(url)
        .header("X-Radiko-AreaId", &auth.area)
        .header("X-Radiko-AuthToken", &auth.token)
        .header("Origin", "https://radiko.jp")
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(classify_http_error(status.as_u16(), &text));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_media_playlist() {
        let text = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:5\n\
#EXT-X-MEDIA-SEQUENCE:26698641\n#EXT-X-PROGRAM-DATE-TIME:2026-01-01T01:00:00.040+09:00\n\
#EXTINF:5.035,\nhttps://tf-f-rpaa-radiko.smartstream.ne.jp/tf/segments/o/B/QRR/20260101/20260101_010000_abcde.aac\n\
#EXTINF:5.035,\nhttps://tf-f-rpaa-radiko.smartstream.ne.jp/tf/segments/o/B/QRR/20260101/20260101_010005_fghij.aac\n\
#EXT-X-ENDLIST\n";
        let w = parse_media(text).unwrap();
        assert_eq!(w.segments.len(), 2);
        assert!(w.endlist);
        assert_eq!(
            w.segments[0].ts.format("%Y%m%d%H%M%S").to_string(),
            "20260101010000"
        );
    }

    #[test]
    fn classifies_http_errors() {
        let err = classify_http_error(403, "  forbidden\n  expired  ");
        let app = err.downcast_ref::<AppError>().expect("should be TimefreeUnavailable");
        match app {
            AppError::TimefreeUnavailable { status, detail } => {
                assert_eq!(*status, 403);
                assert_eq!(detail, "（forbidden expired）");
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let err_empty = classify_http_error(403, "   \n\t  ");
        let msg_empty = err_empty.to_string();
        assert!(msg_empty.contains("HTTP 403"));
        assert!(!msg_empty.contains("（  "));

        let err_404 = classify_http_error(404, "not found");
        assert!(matches!(
            err_404.downcast_ref::<AppError>(),
            Some(AppError::TimefreeUnavailable { status: 404, .. })
        ));

        let err_500 = classify_http_error(500, "internal error");
        assert!(err_500.downcast_ref::<AppError>().is_none());
        assert_eq!(
            err_500.to_string(),
            "playlist 请求失败: HTTP 500（internal error）"
        );

        let long_body = "a".repeat(250);
        let err_long = classify_http_error(400, &long_body);
        match err_long.downcast_ref::<AppError>().unwrap() {
            AppError::TimefreeUnavailable { status, detail } => {
                assert_eq!(*status, 400);
                assert_eq!(detail, &format!("（{}...）", "a".repeat(200)));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }
}
