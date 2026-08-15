use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "radiko-ts",
    version,
    about = "radiko.jp タイムフリー 节目抓取器（支持手动抓取与定时录制）"
)]
pub struct Cli {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// 抓取单个タイムフリー节目
    Record {
        /// radiko 节目 URL，如 https://radiko.jp/#!/ts/QRR/20260101010000
        #[arg(long)]
        url: Option<String>,
        /// 电台 ID（与 --start 配合）
        #[arg(long)]
        station: Option<String>,
        /// 节目开始时间 YYYYMMDDHHMMSS（JST）
        #[arg(long)]
        start: Option<String>,
        /// 输出文件路径（默认: {日期}_{电台}_{标题}.{ext}）
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// 输出格式: aac(默认, 纯拼接不转码) | m4a | mp3
        #[arg(long, default_value = "aac")]
        format: String,
        /// 代理，如 http://127.0.0.1:<port> 或 socks5://127.0.0.1:<port>（也可用环境变量 RADIKO_PROXY）
        #[arg(long)]
        proxy: Option<String>,
        /// 分片并发下载数
        #[arg(long, default_value_t = 4)]
        concurrency: usize,
        /// 抓取模式: fast(seek 快进, 默认) | realtime(约实时节奏, 请求更温和)
        #[arg(long, default_value = "fast")]
        mode: String,
        /// ffmpeg 可执行文件路径（默认从 PATH 查找）
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
        /// 仅解析节目信息，不下载
        #[arg(long)]
        dry_run: bool,
    },
    /// 定时录制：巡检 7 天窗口内未录的节目（按配置防重复）
    Schedule {
        /// 配置文件 (JSON)
        #[arg(long)]
        config: PathBuf,
        /// 只巡检一次后退出（适合 Windows 计划任务）
        #[arg(long)]
        run_once: bool,
        /// 守护模式巡检间隔（分钟，默认取配置 interval_min）
        #[arg(long)]
        interval_min: Option<u64>,
        /// 默认代理（可被 job 内 proxy 字段覆盖）
        #[arg(long)]
        proxy: Option<String>,
    },
}
