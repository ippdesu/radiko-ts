use crate::error::AppError;
use crate::hls::Segment;
use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use tokio::io::AsyncWriteExt;

/// 按时间顺序把分片拼接为单个 AAC（ADTS 流可直接拼接）
pub async fn concat_aac(segs: &[Segment], dir: &Path, out: &Path) -> Result<()> {
    let mut file = tokio::fs::File::create(out).await?;
    for seg in segs {
        let p = dir.join(crate::download::seg_path(seg));
        let bytes = tokio::fs::read(&p)
            .await
            .map_err(|e| anyhow!("读取分片 {} 失败: {e}", p.display()))?;
        file.write_all(&bytes).await?;
    }
    file.flush().await?;
    Ok(())
}

/// ffmpeg 是否可用（PATH 或显式路径）
pub fn ffmpeg_available(ffmpeg: &Option<PathBuf>) -> bool {
    let mut cmd = Command::new(ffmpeg.as_deref().unwrap_or(Path::new("ffmpeg")));
    cmd.arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

/// 用 ffmpeg 转封装/转码：m4a = copy 封装，mp3 = libmp3lame 重编码
pub fn transcode(input: &Path, output: &Path, format: &str, ffmpeg: &Option<PathBuf>) -> Result<()> {
    let mut cmd = Command::new(ffmpeg.as_deref().unwrap_or(Path::new("ffmpeg")));
    cmd.arg("-y")
        .arg("-loglevel")
        .arg("error")
        .arg("-i")
        .arg(input);
    match format {
        "m4a" => {
            cmd.arg("-c").arg("copy");
        }
        "mp3" => {
            cmd.arg("-c:a").arg("libmp3lame").arg("-q:a").arg("4");
        }
        _ => bail!("不支持的格式: {format}"),
    }
    cmd.arg(output);
    let out = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::FfmpegNotFound.into()
        } else {
            anyhow!("ffmpeg 启动失败: {e}")
        }
    })?;
    if !out.status.success() {
        return Err(anyhow!(
            "ffmpeg 执行失败: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}
