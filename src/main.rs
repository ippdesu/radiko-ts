mod auth;
mod cli;
mod download;
mod error;
mod hls;
mod key;
mod mux;
mod program;
mod record;
mod schedule;
mod util;

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, FixedOffset};
use clap::Parser;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = cli::Cli::parse();
    match cli.cmd {
        cli::Cmd::Record {
            url,
            station,
            start,
            out,
            format,
            proxy,
            concurrency,
            mode,
            ffmpeg,
            dry_run,
        } => {
            let (station, start) = parse_target(url, station, start)?;
            let opts = record::RecordOptions {
                station,
                start,
                out,
                out_dir: None,
                format: record::OutputFormat::parse(&format)?,
                proxy: proxy.or_else(|| std::env::var("RADIKO_PROXY").ok()),
                concurrency,
                mode: match mode.as_str() {
                    "fast" => record::Mode::Fast,
                    "realtime" => record::Mode::Realtime,
                    m => bail!("未知模式: {m}（可选 fast/realtime）"),
                },
                ffmpeg,
                dry_run,
            };
            record::record(&opts).await?;
        }
        cli::Cmd::Schedule {
            config,
            run_once,
            interval_min,
            proxy,
        } => {
            let proxy = proxy.or_else(|| std::env::var("RADIKO_PROXY").ok());
            schedule::run(&config, run_once, interval_min, proxy.as_deref()).await?;
        }
    }
    Ok(())
}

/// 解析 --url（#!/ts/STATION/TIMESTRING）或 --station + --start
fn parse_target(
    url: Option<String>,
    station: Option<String>,
    start: Option<String>,
) -> Result<(String, DateTime<FixedOffset>)> {
    if let Some(u) = url {
        let rest = u
            .split("#!/ts/")
            .nth(1)
            .ok_or_else(|| anyhow!("URL 格式不对（需要包含 #!/ts/）: {u}"))?;
        let mut it = rest.split('/');
        let st = it.next().unwrap_or("").trim().to_string();
        let ts = it.next().unwrap_or("").trim().to_string();
        if st.is_empty() || ts.len() != 14 {
            bail!("URL 解析失败: {u}");
        }
        return Ok((st, util::parse_ts(&ts)?));
    }
    let st = station.ok_or_else(|| anyhow!("需要 --url 或 --station + --start"))?;
    let ts = start.ok_or_else(|| anyhow!("需要 --url 或 --station + --start"))?;
    if ts.len() != 14 {
        bail!("--start 格式应为 YYYYMMDDHHMMSS");
    }
    Ok((st, util::parse_ts(&ts)?))
}
