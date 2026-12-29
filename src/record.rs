use crate::auth;
use crate::download;
use crate::error::AppError;
use crate::hls::{self, M3u8Params};
use crate::mux;
use crate::program;
use crate::util;
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Duration as ChronoDuration, FixedOffset};
use indicatif::ProgressBar;
use reqwest::Client;
use std::path::{Path, PathBuf};
use std::time::Duration as StdDuration;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OutputFormat {
    Aac,
    M4a,
    Mp3,
}

impl OutputFormat {
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "aac" => Ok(Self::Aac),
            "m4a" => Ok(Self::M4a),
            "mp3" => Ok(Self::Mp3),
            other => bail!("不支持的格式: {other}（可选 aac/m4a/mp3）"),
        }
    }
    pub fn ext(&self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::M4a => "m4a",
            Self::Mp3 => "mp3",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// seek 快进：几分钟内抓完整个节目（默认）
    Fast,
    /// 约实时节奏：每窗口间隔 15s，请求更温和（长节目推荐）
    Realtime,
}

pub struct RecordOptions {
    pub station: String,
    pub start: DateTime<FixedOffset>,
    pub out: Option<PathBuf>,
    pub out_dir: Option<PathBuf>,
    pub format: OutputFormat,
    pub proxy: Option<String>,
    pub concurrency: usize,
    pub mode: Mode,
    pub ffmpeg: Option<PathBuf>,
    pub dry_run: bool,
}

pub fn build_client(proxy: Option<&str>) -> Result<Client> {
    let mut b = Client::builder()
        .user_agent(util::USER_AGENT)
        .connect_timeout(StdDuration::from_secs(15))
        .timeout(StdDuration::from_secs(90));
    if let Some(p) = proxy {
        let p = if p.contains("://") {
            p.to_string()
        } else {
            format!("http://{p}")
        };
        b = b.proxy(reqwest::Proxy::all(&p).with_context(|| format!("代理解析失败: {p}"))?);
    }
    Ok(b.build()?)
}

/// 抓取一个节目并输出文件，返回输出路径
pub async fn record(opts: &RecordOptions) -> Result<PathBuf> {
    let client = build_client(opts.proxy.as_deref())?;
    let auth = auth::authenticate(&client).await?;
    eprintln!("[auth] area={}", auth.area);

    let prog = program::find_program(&client, &opts.station, opts.start).await?;
    let ft = util::parse_ts(&prog.ft)?;
    let to = util::parse_ts(&prog.to)?;
    let now = util::now_jst();

    if now < ft {
        bail!(AppError::NotAired { ft: prog.ft.clone() });
    }
    if now > to + ChronoDuration::days(7) {
        eprintln!(
            "[warn] 节目结束时间已超过 7 天（结束 {}，当前 {}），跳过本地过期判定，交由服务端决定是否可下载",
            prog.to,
            now.format("%Y-%m-%d %H:%M:%S")
        );
    }
    if now < to {
        eprintln!(
            "[warn] 节目可能仍在播出中（当前 {} < 结束 {}），タイムフリー 通常播出结束后才开放；若后续请求失败请稍后重试",
            now.format("%Y-%m-%d %H:%M:%S"),
            prog.to
        );
    }

    let duration = to - ft;
    eprintln!(
        "[info] {}（{}） {} ~ {}  时长 {}分{}秒",
        prog.title,
        opts.station,
        prog.ft,
        prog.to,
        duration.num_minutes(),
        duration.num_seconds() % 60
    );

    if opts.dry_run {
        eprintln!("[dry-run] 仅解析节目信息，不下载。输出格式: {}", opts.format.ext());
        return Ok(PathBuf::new());
    }

    let sources = program::fetch_stream_sources(&client, &opts.station).await?;
    if sources.is_empty() {
        bail!("{} 的 stream XML 中没有 timefree 播放源", opts.station);
    }

    // 临时目录存放分片
    let tmp = std::env::temp_dir().join(format!("radiko-ts-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).with_context(|| format!("创建临时目录失败: {}", tmp.display()))?;

    let lsid = util::random_hex(32);
    let params = M3u8Params {
        station: opts.station.clone(),
        ft: prog.ft.clone(),
        to: prog.to.clone(),
        lsid,
    };

    let est = ((duration.num_seconds() as usize) / 5).max(1) as u64;
    let pb = ProgressBar::new(est);
    pb.set_message("下载分片");

    let mut all: Vec<hls::Segment> = Vec::new();
    let mut last_err: Option<anyhow::Error> = None;
    let mut ok = false;
    for pcu in &sources {
        eprintln!("[info] 播放源: {pcu}");
        match walk(&client, pcu, &params, &auth, opts, &tmp, &pb).await {
            Ok(mut segs) => {
                segs.sort_by_key(|s| s.ts);
                segs.dedup_by_key(|s| s.ts);
                all = segs;
                ok = true;
                break;
            }
            Err(e) => {
                eprintln!("[warn] 该播放源失败: {e:#}");
                last_err = Some(e);
            }
        }
    }
    if !ok {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(last_err.unwrap_or_else(|| anyhow!("所有播放源均失败")));
    }
    if all.is_empty() {
        let _ = std::fs::remove_dir_all(&tmp);
        bail!("未下载到任何分片");
    }
    pb.finish_with_message(format!("共 {} 片", all.len()));

    // 输出路径
    let out_path = match &opts.out {
        Some(p) => p.clone(),
        None => {
            let name = format!(
                "{}_{}_{}.{}",
                prog.ft,
                opts.station,
                util::sanitize_filename(&prog.title),
                opts.format.ext()
            );
            opts.out_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(name)
        }
    };
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    // 拼接
    let tmp_aac = tmp.join("program.aac");
    mux::concat_aac(&all, &tmp, &tmp_aac).await?;

    if let (Some(first), Some(last)) = (all.first(), all.last()) {
        eprintln!(
            "[info] 拼接完成: {} 片，跨度约 {} 秒",
            all.len(),
            (last.ts - first.ts).num_seconds()
        );
    }

    if opts.format == OutputFormat::Aac {
        // 临时目录可能与输出盘不同（rename 跨盘失败），用 copy
        std::fs::copy(&tmp_aac, &out_path)
            .with_context(|| format!("写入输出文件失败: {}", out_path.display()))?;
        let _ = std::fs::remove_dir_all(&tmp);
        eprintln!("[ok] 已生成 AAC（未转码）: {}", out_path.display());
        if mux::ffmpeg_available(&opts.ffmpeg) {
            eprintln!("[hint] 本机已检测到 ffmpeg：如需转码，请用 --format m4a（无损转封装）或 --format mp3（重编码）重新录制");
        } else {
            eprintln!("[hint] 如需转码为 m4a/mp3，请安装 ffmpeg 并加入 PATH，或使用 --ffmpeg <path>");
        }
    } else {
        if !mux::ffmpeg_available(&opts.ffmpeg) {
            bail!(AppError::FfmpegNotFound);
        }
        eprintln!("[info] 使用 ffmpeg 转码为 {} ...", opts.format.ext());
        mux::transcode(&tmp_aac, &out_path, opts.format.ext(), &opts.ffmpeg)?;
        let _ = std::fs::remove_file(&tmp_aac);
        let _ = std::fs::remove_dir_all(&tmp);
        eprintln!("[ok] 已生成 {}: {}", opts.format.ext(), out_path.display());
    }
    Ok(out_path)
}

/// 窗口步进抓取：seek 每次跳到上一个窗口末片 +5s，直到 EXT-X-ENDLIST
async fn walk(
    client: &Client,
    pcu: &str,
    params: &M3u8Params,
    auth: &auth::Auth,
    opts: &RecordOptions,
    tmp: &Path,
    pb: &ProgressBar,
) -> Result<Vec<hls::Segment>> {
    let mut seek = opts.start;
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut all: Vec<hls::Segment> = Vec::new();
    let ft = util::parse_ts(&params.ft)?;
    let to = util::parse_ts(&params.to)?;
    let cap = ((to - ft).num_seconds() as usize / 5) + 20;
    let mut ended = false;

    for _ in 0..cap {
        let win = hls::fetch_window(client, pcu, params, &seek, auth).await?;
        let new: Vec<_> = win
            .segments
            .into_iter()
            .filter(|s| seen.insert(s.url.clone()))
            .collect();
        let downloaded = download::download_segments(client, new, auth, tmp, opts.concurrency, pb).await?;
        if let Some(d) = downloaded.last() {
            seek = d.ts + ChronoDuration::seconds(5);
        }
        all.extend(downloaded);
        if win.endlist {
            ended = true;
            break;
        }
        if opts.mode == Mode::Realtime {
            tokio::time::sleep(StdDuration::from_secs(15)).await;
        } else {
            tokio::time::sleep(StdDuration::from_millis(100)).await;
        }
    }
    if !ended {
        eprintln!("[warn] 达到迭代上限，可能未完整下载（已获 {} 片）", all.len());
    }
    Ok(all)
}
