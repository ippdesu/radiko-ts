use crate::program;
use crate::record::{self, Mode, OutputFormat, RecordOptions};
use crate::util;
use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveTime, Weekday};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
pub struct ScheduleConfig {
    #[serde(default = "default_interval")]
    pub interval_min: u64,
    #[serde(default)]
    pub jobs: Vec<Job>,
}

fn default_interval() -> u64 {
    30
}

#[derive(Debug, Deserialize)]
pub struct Job {
    pub name: String,
    pub station: String,
    /// 标题子串匹配（与 start_time 至少给一个；都给了则先按时间定位再校验标题）
    #[serde(default)]
    pub title: Option<String>,
    /// 节目开始时间 "HHMM"（JST）
    #[serde(default)]
    pub start_time: Option<String>,
    /// 播出星期，如 ["mon","wed"] 或 ["1","3"]（1=周一）；缺省为每天
    #[serde(default)]
    pub days: Option<Vec<String>>,
    /// 输出目录（相对配置文件所在目录解析）
    #[serde(default = "default_out_dir")]
    pub out_dir: String,
    /// aac(默认) | m4a | mp3
    #[serde(default)]
    pub format: Option<String>,
    /// 本 job 专用代理（覆盖命令行 --proxy）
    #[serde(default)]
    pub proxy: Option<String>,
}

fn default_out_dir() -> String {
    "recordings".into()
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ScheduleState {
    /// "station|YYYYMMDDHHMMSS" -> 已录制的文件路径
    #[serde(default)]
    pub recorded: HashMap<String, String>,
}

/// 调度入口：--run-once 单次巡检；否则常驻循环
pub async fn run(
    config_path: &Path,
    run_once: bool,
    interval_min: Option<u64>,
    proxy: Option<&str>,
) -> Result<()> {
    let text = std::fs::read_to_string(config_path)
        .with_context(|| format!("读取配置失败: {}", config_path.display()))?;
    let cfg: ScheduleConfig =
        serde_json::from_str(&text).with_context(|| "配置 JSON 解析失败")?;
    let interval = interval_min.unwrap_or(cfg.interval_min).max(1);
    let base_dir = config_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));

    loop {
        let before = std::time::Instant::now();
        if let Err(e) = run_pass(&cfg, &base_dir, proxy).await {
            eprintln!("[schedule] 巡检出错: {e:#}");
        }
        if run_once {
            return Ok(());
        }
        let elapsed = before.elapsed();
        let wait = (interval * 60).saturating_sub(elapsed.as_secs());
        eprintln!("[schedule] 下次巡检: {interval} 分钟后（Ctrl+C 退出）");
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_secs(wait)) => {}
            _ = tokio::signal::ctrl_c() => {
                eprintln!("[schedule] 已退出");
                return Ok(());
            }
        }
    }
}

async fn run_pass(cfg: &ScheduleConfig, base_dir: &Path, proxy: Option<&str>) -> Result<()> {
    let state_path = base_dir.join("schedule-state.json");
    let mut state: ScheduleState = std::fs::read_to_string(&state_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let client = record::build_client(proxy)?;
    let now = util::now_jst();
    eprintln!(
        "[schedule] 巡检开始: {} (JST)",
        now.format("%Y-%m-%d %H:%M")
    );

    for job in &cfg.jobs {
        eprintln!("[schedule] job: {} ({})", job.name, job.station);
        let out_dir = base_dir.join(&job.out_dir);
        let format = match &job.format {
            Some(f) => OutputFormat::parse(f)?,
            None => OutputFormat::Aac,
        };
        let job_proxy = job
            .proxy
            .clone()
            .or_else(|| proxy.map(|s| s.to_string()));

        if let Some(ht) = &job.start_time {
            // 按固定时段定位（凌晨节目在"前一天"的广播日表里，两个日期都查）
            for cand in start_candidates(job, ht, now) {
                let key = format!("{}|{}", job.station, util::fmt_ts(&cand));
                if state.recorded.contains_key(&key) {
                    continue;
                }
                let mut found: Option<program::Prog> = None;
                for probe in [cand.date_naive(), cand.date_naive() - chrono::Days::new(1)] {
                    match program::fetch_program_list(&client, &job.station, probe).await {
                        Ok(list) => {
                            if let Some(p) = list.into_iter().find(|p| {
                                util::parse_ts(&p.ft).map(|f| f == cand).unwrap_or(false)
                            }) {
                                found = Some(p);
                                break;
                            }
                        }
                        Err(e) => {
                            eprintln!("[schedule] 获取节目表失败: {e:#}");
                            continue;
                        }
                    }
                }
                let Some(prog) = found else { continue };
                if let Some(t) = &job.title {
                    if !prog.title.contains(t) {
                        eprintln!(
                            "[schedule] 时段 {} 的节目「{}」标题不匹配「{}」，跳过",
                            prog.ft, prog.title, t
                        );
                        continue;
                    }
                }
                if let Err(e) = record_one(job, &prog, &format, &out_dir, job_proxy.as_deref(), &mut state, &state_path).await {
                    eprintln!("[schedule] 录制失败: {e:#}");
                }
            }
        } else if let Some(t) = &job.title {
            // 按标题扫描近 8 天（多一天覆盖广播日偏移）
            for d in 0..8 {
                let day = now.date_naive() - Duration::days(d);
                let list = match program::fetch_program_list(&client, &job.station, day).await {
                    Ok(l) => l,
                    Err(e) => {
                        eprintln!("[schedule] 获取节目表失败: {e:#}");
                        continue;
                    }
                };
                for prog in list.iter().filter(|p| p.title.contains(t)) {
                    if let Err(e) = record_one(job, prog, &format, &out_dir, job_proxy.as_deref(), &mut state, &state_path).await {
                        eprintln!("[schedule] 录制失败: {e:#}");
                    }
                }
            }
        } else {
            eprintln!("[schedule] job「{}」需要 start_time 或 title 至少一项", job.name);
        }
    }
    Ok(())
}

/// 近 8 天内符合 start_time + days 的候选时间（JST，多一天覆盖 05:00 广播日边界）
fn start_candidates(job: &Job, ht: &str, now: DateTime<FixedOffset>) -> Vec<DateTime<FixedOffset>> {
    let mut out = Vec::new();
    let Some(hm) = NaiveTime::parse_from_str(ht, "%H%M").ok() else {
        eprintln!("[schedule] 无法解析 start_time: {ht}");
        return out;
    };
    for d in 0..8 {
        let day = now.date_naive() - Duration::days(d);
        if !day_ok(job, day.weekday()) {
            continue;
        }
        if let Some(cand) = day.and_time(hm).and_local_timezone(util::jst()).single() {
            if cand <= now {
                out.push(cand);
            }
        }
    }
    out
}

fn day_ok(job: &Job, wd: Weekday) -> bool {
    let Some(days) = &job.days else { return true };
    if days.is_empty() {
        return true;
    }
    days.iter().any(|d| {
        let v = d.trim().to_ascii_lowercase();
        let m = match v.as_str() {
            "1" | "mon" | "monday" => Some(Weekday::Mon),
            "2" | "tue" | "tuesday" => Some(Weekday::Tue),
            "3" | "wed" | "wednesday" => Some(Weekday::Wed),
            "4" | "thu" | "thursday" => Some(Weekday::Thu),
            "5" | "fri" | "friday" => Some(Weekday::Fri),
            "6" | "sat" | "saturday" => Some(Weekday::Sat),
            "7" | "sun" | "sunday" => Some(Weekday::Sun),
            _ => None,
        };
        m == Some(wd)
    })
}

async fn record_one(
    job: &Job,
    prog: &program::Prog,
    format: &OutputFormat,
    out_dir: &Path,
    proxy: Option<&str>,
    state: &mut ScheduleState,
    state_path: &Path,
) -> Result<()> {
    let key = format!("{}|{}", job.station, prog.ft);
    if state.recorded.contains_key(&key) {
        return Ok(());
    }
    let now = util::now_jst();
    let ft = match util::parse_ts(&prog.ft) {
        Ok(f) => f,
        Err(_) => return Ok(()),
    };
    if now < ft {
        return Ok(());
    }
    eprintln!("[schedule] 录制: {} - 「{}」", prog.ft, prog.title);
    let opts = RecordOptions {
        station: job.station.clone(),
        start: ft,
        out: None,
        out_dir: Some(out_dir.to_path_buf()),
        format: *format,
        proxy: proxy.map(|s| s.to_string()),
        concurrency: 4,
        mode: Mode::Fast,
        ffmpeg: None,
        dry_run: false,
    };
    match record::record(&opts).await {
        Ok(path) => {
            state.recorded.insert(key, path.display().to_string());
            save_state(state_path, state);
            eprintln!("[schedule] 完成: {}", path.display());
        }
        Err(e) => eprintln!("[schedule] 录制失败 {}: {e:#}", prog.ft),
    }
    Ok(())
}

fn save_state(path: &Path, state: &ScheduleState) {
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = std::fs::write(path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_candidates_includes_broadcast_day_boundary() {
        let job = Job {
            name: "test".into(),
            station: "YFM".into(),
            title: None,
            start_time: Some("0100".into()),
            days: Some(vec!["wed".into()]),
            out_dir: "recordings".into(),
            format: None,
            proxy: None,
        };
        let now = util::parse_ts("20261230022318").unwrap();
        let cands: Vec<String> = start_candidates(&job, "0100", now)
            .iter()
            .map(util::fmt_ts)
            .collect();
        assert_eq!(cands, vec!["20261230010000", "20261223010000"]);
    }
}
