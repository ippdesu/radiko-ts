# radiko-ts

radiko.jp タイムフリー（时移回放）节目抓取器，纯 Rust 实现，单文件可执行。

- `record`：手动抓取一个节目（默认纯拼接输出 AAC 不转码；`--format m4a/mp3` 时调用本机 ffmpeg）
- `schedule`：定时录制（配置 JSON + 状态防重复；`--run-once` 可配合 Windows 计划任务）

## 原理（2026-08 实测）

1. GET `radiko.jp/v2/api/auth1`（`x-radiko-app: pc_html5`、`x-radiko-app-version: 0.0.1`）→ token + key offset/length
2. partial key = `base64(full_key[offset..offset+length])`，full key 从 `playerCommon.js` 动态提取（回退常量）
3. GET `radiko.jp/v2/api/auth2` → 区域 ID（`JP14` 等；`OUT` = 区域外，免费区仅限日本 IP）
4. `v3/program/station/date/{yyyyMMdd}/{station}.xml` 定位节目 ft/to
5. `v3/station/stream/pc_html5/{station}.xml` 取 timefree 播放源
6. HLS：`playlist.m3u8?station_id=&start_at=&ft=&end_at=&to=&seek=&l=15&lsid=&type=b` → master → `medialist?session=...` → 滑动窗口分片（约 3 片/窗口）
7. **seek 可任意快进**：逐窗口推进 seek（每步 = 末片 +5s），几分钟抓完整个节目；`seek >= to` 返回 `EXT-X-ENDLIST`
8. 分片（HE-AAC .aac）无需鉴权头，可并发下载；按时间顺序拼接为单个 AAC（ADTS 可直接拼接）

## 构建

```bash
cargo build --release
# 产物：target/release/radiko-ts.exe（单文件，静态链接 CRT，无外部依赖）
cargo test        # 单元测试
```

## 使用

```bash
# 抓取单个节目（默认 AAC，不转码；完成后会提示可用 --format 转码）
radiko-ts.exe record --url "https://radiko.jp/#!/ts/QRR/20260101010000" --proxy http://127.0.0.1:7897

# 指定电台 + 时间（等价）
radiko-ts.exe record --station QRR --start 20260101010000 --proxy http://127.0.0.1:7897

# 转码为 m4a（ffmpeg 无损转封装）或 mp3（重编码）
radiko-ts.exe record --url ... --format m4a
radiko-ts.exe record --url ... --format mp3 --out 节目.mp3

# 指定输出路径 / 并发 / 代理 / 仅解析
radiko-ts.exe record --url ... --out D:\radio\节目.aac --concurrency 8
radiko-ts.exe record --url ... --dry-run
radiko-ts.exe record --url ... --proxy socks5://127.0.0.1:7897

# 环境变量 RADIKO_PROXY 可代替 --proxy
set RADIKO_PROXY=http://127.0.0.1:7897
```

代理说明：radiko 免费收听仅限**日本 IP**（auth2 返回区域，非日本会报区域受限）。
请确保代理出口在日本（如 Clash 选日本节点）。

## 定时录制

配置文件 `jobs.json`（可参考 `jobs.example.json`）：

```json
{
  "interval_min": 30,
  "jobs": [
    {
      "name": "每周固定时段番组",
      "station": "QRR",
      "title": "番組名（部分一致）",
      "start_time": "2300",
      "days": ["wed"],
      "out_dir": "recordings",
      "format": "aac"
    },
    {
      "name": "按标题匹配任意节目",
      "station": "QRR",
      "title": "キーワード",
      "out_dir": "recordings",
      "format": "m4a"
    }
  ]
}
```

- `start_time`：节目开始时间 `HHMM`（JST）；`days`：星期（`mon`..`sun` 或 `1`..`7`，1=周一），缺省每天
- `title`：标题子串匹配（与 `start_time` 至少给一项；都给则先按时间定位再校验标题）
- 无 `start_time` 时按标题扫描近 7 天所有节目
- 状态文件 `schedule-state.json` 记录已录节目，**不会重复录制**
- タイムフリー 窗口：播出后 7 天内；巡检会抓取窗口内所有未录的符合条件的节目（错过播出时间也能补录）

运行方式：

```bash
# 常驻守护
radiko-ts.exe schedule --config jobs.json --proxy http://127.0.0.1:7897

# 单次巡检（配合系统计划任务）
radiko-ts.exe schedule --config jobs.json --proxy http://127.0.0.1:7897 --run-once
```

Windows 计划任务示例（每 30 分钟跑一次单次巡检，最稳）：

```bat
schtasks /Create /TN "radiko-ts" /SC MINUTE /MO 30 /F ^
  /TR "\"D:\tools\radiko-ts.exe\" schedule --config \"D:\radio\jobs.json\" --run-once"
```

## 实测记录（2026-08，代理出口东京/JP14）

| 项目 | 结果 |
|---|---|
| 目标节目 | 某 FM 电台深夜 30 分钟节目 |
| 分片 | 361 片（~5s/片，HE-AAC 48kHz 立体声），并发 4 |
| 抓取耗时 | 约 1–2 分钟（fast 模式，seek 快进） |
| AAC 输出 | 10.6MB，解码实测时长 **29:59.97** |
| m4a 输出 | ffmpeg `-c copy` 转封装，ffprobe 时长 **1799.98s** |
| schedule 巡检 | 自动定位固定时段节目并录制；二次巡检跳过（状态防重复） |

## 常见错误

| 提示 | 原因 / 解决 |
|---|---|
| `区域受限` | 代理出口不在日本，换日本节点；或使用 premium 账号 |
| `节目已过期` | 超过播出后 7 天，タイムフリー 已失效 |
| `节目尚未开播` | 时间在未来；等播出后再录（7 天内均可） |
| `ffmpeg 未找到` | 用 `--format m4a/mp3` 需要 ffmpeg：安装并加入 PATH，或 `--ffmpeg <path>` |
| `节目不存在` | 该时间没有节目（station 或时间不对） |

## 免责声明

仅供个人收听/备份用途，请遵守 radiko 服务条款，勿公开分发录制内容。
