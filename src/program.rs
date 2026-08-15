use crate::error::AppError;
use crate::util;
use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, FixedOffset, NaiveDate};
use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::Client;

#[derive(Debug, Clone)]
pub struct Prog {
    pub ft: String,
    pub to: String,
    pub title: String,
    pub info: String,
    pub pfm: String,
}

/// 日粒度节目表：https://radiko.jp/v3/program/station/date/{yyyyMMdd}/{station}.xml
pub async fn fetch_program_list(client: &Client, station: &str, date: NaiveDate) -> Result<Vec<Prog>> {
    let url = format!(
        "https://radiko.jp/v3/program/station/date/{}/{station}.xml",
        date.format("%Y%m%d")
    );
    let xml = client.get(&url).send().await?.error_for_status()?.text().await?;
    parse_programs(&xml)
}

/// 周粒度节目表（日粒度失败时的回退）
pub async fn fetch_weekly_programs(client: &Client, station: &str) -> Result<Vec<Prog>> {
    let url = format!("https://radiko.jp/v3/program/station/weekly/{station}.xml");
    let xml = client.get(&url).send().await?.error_for_status()?.text().await?;
    parse_programs(&xml)
}

/// 找到包含 cursor 的节目（ft <= cursor < to）
/// 注意：广播日通常从 05:00 开始，凌晨节目属于"前一天"的日表，
/// 因此依次查 当天 -> 前一天 -> 周粒度表。
pub async fn find_program(
    client: &Client,
    station: &str,
    cursor: DateTime<FixedOffset>,
) -> Result<Prog> {
    let date = cursor.date_naive();
    let day_str = date.format("%Y%m%d").to_string();
    for probe in [date, date - chrono::Days::new(1)] {
        if let Ok(list) = fetch_program_list(client, station, probe).await {
            if let Some(p) = prog_at(&list, cursor) {
                return Ok(p);
            }
        }
    }
    let week = fetch_weekly_programs(client, station).await?;
    let day_list: Vec<_> = week
        .into_iter()
        .filter(|p| p.ft.starts_with(&day_str))
        .collect();
    if let Some(p) = prog_at(&day_list, cursor) {
        return Ok(p);
    }
    bail!(AppError::ProgramNotFound {
        station: station.to_string(),
        date: day_str,
        cursor: util::fmt_ts(&cursor),
    });
}

fn prog_at(list: &[Prog], cursor: DateTime<FixedOffset>) -> Option<Prog> {
    list.iter()
        .find(|p| {
            util::parse_ts(&p.ft).map(|ft| ft <= cursor).unwrap_or(false)
                && util::parse_ts(&p.to).map(|to| cursor < to).unwrap_or(false)
        })
        .cloned()
}

/// 播放源列表：stream XML 中 timefree="1" 的 playlist_create_url（保持 XML 顺序）
pub async fn fetch_stream_sources(client: &Client, station: &str) -> Result<Vec<String>> {
    let url = format!("https://radiko.jp/v3/station/stream/pc_html5/{station}.xml");
    let xml = client.get(&url).send().await?.error_for_status()?.text().await?;
    let mut reader = Reader::from_str(&xml);
    reader.config_mut().trim_text(true);
    let mut out = Vec::new();
    let mut in_tf = false;
    let mut in_pcu = false;
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let q = e.name();
                let name = q.as_ref();
                if name == b"url" {
                    let mut tf = None;
                    for a in e.attributes().with_checks(false).flatten() {
                        if a.key.as_ref() == b"timefree" {
                            tf = Some(
                                a.decode_and_unescape_value(reader.decoder())
                                    .unwrap_or_default()
                                    .into_owned(),
                            );
                        }
                    }
                    in_tf = tf.as_deref() == Some("1");
                } else if name == b"playlist_create_url" && in_tf {
                    in_pcu = true;
                }
            }
            Ok(Event::Text(t)) => {
                if in_pcu {
                    out.push(t.unescape().unwrap_or_default().into_owned());
                }
            }
            Ok(Event::End(e)) => {
                let q = e.name();
                let name = q.as_ref();
                if name == b"url" {
                    in_tf = false;
                } else if name == b"playlist_create_url" {
                    in_pcu = false;
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(anyhow!("stream XML 解析失败: {e}")),
        }
        buf.clear();
    }
    Ok(out)
}

fn parse_programs(xml: &str) -> Result<Vec<Prog>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut out: Vec<Prog> = Vec::new();
    let mut cur: Option<Prog> = None;
    let mut field: Option<&'static str> = None;
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let q = e.name();
                let name = q.as_ref();
                match name {
                    b"prog" => {
                        let mut ft = String::new();
                        let mut to = String::new();
                        for a in e.attributes().with_checks(false).flatten() {
                            let k = a.key.as_ref();
                            let v = a.decode_and_unescape_value(reader.decoder()).unwrap_or_default();
                            if k == b"ft" {
                                ft = v.into_owned();
                            } else if k == b"to" {
                                to = v.into_owned();
                            }
                        }
                        cur = Some(Prog {
                            ft,
                            to,
                            title: String::new(),
                            info: String::new(),
                            pfm: String::new(),
                        });
                    }
                    b"title" => field = Some("title"),
                    b"info" => field = Some("info"),
                    b"pfm" => field = Some("pfm"),
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                if let (Some(p), Some(f)) = (cur.as_mut(), field) {
                    let s = t.unescape().unwrap_or_default().into_owned();
                    match f {
                        "title" => p.title.push_str(&s),
                        "info" => p.info.push_str(&s),
                        _ => p.pfm.push_str(&s),
                    }
                }
            }
            Ok(Event::End(e)) => {
                let q = e.name();
                let name = q.as_ref();
                match name {
                    b"title" | b"info" | b"pfm" => field = None,
                    b"prog" => {
                        if let Some(p) = cur.take() {
                            out.push(p);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(anyhow!("program XML 解析失败: {e}")),
        }
        buf.clear();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_program_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<radiko><stations><station><id>QRR</id><name>文化放送</name>
<progs>
<prog ft="20260101010000" to="20260101013000"><title>テスト番組A</title><info>情報</info><pfm>パーソナリティ</pfm></prog>
<prog ft="20260101013000" to="20260101020000"><title>テスト番組B</title><info></info><pfm></pfm></prog>
</progs></station></stations></radiko>"#;
        let progs = parse_programs(xml).unwrap();
        assert_eq!(progs.len(), 2);
        assert_eq!(progs[0].title, "テスト番組A");
        assert_eq!(progs[0].ft, "20260101010000");
        assert_eq!(progs[0].to, "20260101013000");
    }

    #[test]
    fn parses_stream_sources() {
        let xml = r#"<radiko>
<url timefree="0"><playlist_create_url>https://si-f-radiko.smartstream.ne.jp/so/playlist.m3u8</playlist_create_url></url>
<url timefree="1"><playlist_create_url>https://tf-f-rpaa-radiko.smartstream.ne.jp/tf/playlist.m3u8</playlist_create_url></url>
<url timefree="1"><playlist_create_url>https://dr-wowza.radiko-cf.com/tf/playlist.m3u8</playlist_create_url></url>
</radiko>"#;
        let mut reader = Reader::from_str(xml);
        reader.config_mut().trim_text(true);
        let mut out = Vec::new();
        let mut in_tf = false;
        let mut in_pcu = false;
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => {
                    let q = e.name();
                let name = q.as_ref();
                    if name == b"url" {
                        let mut tf = None;
                        for a in e.attributes().with_checks(false).flatten() {
                            if a.key.as_ref() == b"timefree" {
                                tf = Some(a.decode_and_unescape_value(reader.decoder()).unwrap_or_default().into_owned());
                            }
                        }
                        in_tf = tf.as_deref() == Some("1");
                    } else if name == b"playlist_create_url" && in_tf {
                        in_pcu = true;
                    }
                }
                Ok(Event::Text(t)) => {
                    if in_pcu {
                        out.push(t.unescape().unwrap_or_default().into_owned());
                    }
                }
                Ok(Event::End(e)) => {
                    let q = e.name();
                let name = q.as_ref();
                    if name == b"url" {
                        in_tf = false;
                    } else if name == b"playlist_create_url" {
                        in_pcu = false;
                    }
                }
                Ok(Event::Eof) => break,
                Ok(_) => {}
                Err(_) => panic!("parse error"),
            }
            buf.clear();
        }
        assert_eq!(out.len(), 2);
        assert!(out[0].contains("tf-f-rpaa"));
    }
}
