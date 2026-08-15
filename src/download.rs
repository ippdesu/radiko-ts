use crate::auth::Auth;
use crate::hls::Segment;
use anyhow::{anyhow, Result};
use indicatif::ProgressBar;
use reqwest::Client;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

/// 并发下载分片到 dir（文件名 = 分片时间戳 .aac），带重试
pub async fn download_segments(
    client: &Client,
    segs: Vec<Segment>,
    auth: &Auth,
    dir: &Path,
    concurrency: usize,
    pb: &ProgressBar,
) -> Result<Vec<Segment>> {
    if segs.is_empty() {
        return Ok(Vec::new());
    }
    let sem = Arc::new(Semaphore::new(concurrency.max(1)));
    let mut set = JoinSet::new();
    for seg in segs {
        let client = client.clone();
        let area = auth.area.clone();
        let token = auth.token.clone();
        let sem = sem.clone();
        let dir = dir.to_path_buf();
        let pb = pb.clone();
        set.spawn(async move {
            let _permit = sem
                .acquire_owned()
                .await
                .map_err(|e| anyhow!("semaphore: {e}"))?;
            let path = dir.join(seg_path(&seg));
            let mut last_err: Option<anyhow::Error> = None;
            for attempt in 0..3 {
                let result = client
                    .get(&seg.url)
                    .header("X-Radiko-AreaId", &area)
                    .header("X-Radiko-AuthToken", &token)
                    .send()
                    .await
                    .and_then(|r| r.error_for_status());
                match result {
                    Ok(r) => match r.bytes().await {
                        Ok(bytes) => {
                            tokio::fs::write(&path, &bytes).await?;
                            pb.inc(1);
                            return Ok(seg);
                        }
                        Err(e) => last_err = Some(e.into()),
                    },
                    Err(e) => last_err = Some(e.into()),
                }
                tokio::time::sleep(Duration::from_millis(300 * (attempt as u64 + 1))).await;
            }
            Err(last_err.unwrap_or_else(|| anyhow!("分片下载失败: {}", seg.url)))
        });
    }
    let mut out = Vec::with_capacity(set.len());
    while let Some(res) = set.join_next().await {
        match res {
            Ok(Ok(seg)) => out.push(seg),
            Ok(Err(e)) => return Err(e),
            Err(e) => return Err(anyhow!("下载任务异常: {e}")),
        }
    }
    Ok(out)
}

pub fn seg_path(seg: &Segment) -> String {
    format!("{}.aac", seg.ts.format("%Y%m%d_%H%M%S"))
}
