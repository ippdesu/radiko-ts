# radiko-ts

radiko.jp タイムフリー（时移回放）节目抓取工具。Rust 实现，编译产物为单文件可执行程序，无外部运行时依赖。

## 功能

- **手动抓取**（`record`）：通过节目 URL 或电台+时间定位节目并下载；默认将分片拼接为 AAC（不转码），亦可调用本机 ffmpeg 转码为 m4a / mp3。
- **定时录制**（`schedule`）：按配置文件定期巡检，自动录制 7 天可听窗口内符合条件的节目，通过状态文件避免重复录制；支持与系统计划任务集成。

## 工作原理

1. 认证：GET `radiko.jp/v2/api/auth1`（请求头 `x-radiko-app: pc_html5`、`x-radiko-app-version: 0.0.1`），获取 token 与密钥偏移量；
2. 密钥：partial key = `base64(full_key[offset..offset+length])`，full key 从 `playerCommon.js` 动态提取（失败时回退到已知常量）；
3. 区域校验：GET `radiko.jp/v2/api/auth2` 返回收听区域代码，`OUT` 表示区域外（免费收听仅限日本 IP）；
4. 节目定位：解析 `v3/program/station/date/{yyyyMMdd}/{station}.xml` 获取节目起止时间（ft/to）。广播日自 05:00 起算，凌晨节目需查询前一日的节目表；
5. 播放源：解析 `v3/station/stream/pc_html5/{station}.xml` 获取 timefree 播放源；
6. 流获取：请求 `playlist.m3u8`（参数 `station_id` / `start_at` / `ft` / `end_at` / `to` / `seek` / `l` / `lsid` / `type`）获得 master 清单，进而获取 `medialist`，每次返回约 15 秒的滑动窗口分片；
7. 快进策略：逐窗口推进 `seek`（每次为上一窗口末片时间 +5 秒），直至 `seek >= to` 时服务端返回 `EXT-X-ENDLIST`，从而在数分钟内完成整段节目下载；
8. 分片为 HE-AAC 格式，可并发下载；按时间顺序拼接为单个 AAC（ADTS 流可直接拼接）。

> 注：以上流程基于 radiko 网页播放器现行协议，可能随官方变更而失效，可参考 [yt-dlp 的 radiko 提取器](https://github.com/yt-dlp/yt-dlp/blob/master/yt_dlp/extractor/radiko.py) 跟踪更新。

## 构建

```bash
cargo build --release     # 产物：target/release/radiko-ts（单文件）
cargo test                # 运行单元测试
```

## 使用方法

```bash
# 抓取单个节目（默认输出 AAC，不转码）
radiko-ts record --url "https://radiko.jp/#!/ts/QRR/20260101010000"

# 等价形式：电台 + 开始时间
radiko-ts record --station QRR --start 20260101010000

# 指定输出路径与并发数
radiko-ts record --url ... --out D:\radio\program.aac --concurrency 8

# 转码（需本机安装 ffmpeg）
radiko-ts record --url ... --format m4a    # 无损转封装
radiko-ts record --url ... --format mp3    # 重编码

# 仅解析节目信息，不下载
radiko-ts record --url ... --dry-run

# 代理
radiko-ts record --url ... --proxy http://127.0.0.1:<port>
radiko-ts record --url ... --proxy socks5://127.0.0.1:<port>
```

### 参数说明

| 参数 | 说明 |
|---|---|
| `--url` / `--station --start` | 指定节目（URL 形如 `#!/ts/{station}/{YYYYMMDDHHMMSS}`） |
| `--format` | `aac`（默认，拼接不转码）/ `m4a` / `mp3` |
| `--out` | 输出路径，缺省按 `{时间}_{电台}_{标题}.{ext}` 命名 |
| `--proxy` | HTTP / SOCKS5 代理；亦可使用环境变量 `RADIKO_PROXY` |
| `--concurrency` | 分片下载并发数（默认 4） |
| `--mode` | `fast`（默认，seek 快进）/ `realtime`（约实时节奏，请求更温和） |
| `--dry-run` | 仅解析并显示节目信息，不下载 |

### 代理要求

radiko 免费收听仅限日本 IP：`auth2` 会校验收听区域，区域外将报错。请确保代理出口位于日本。

## 定时录制

配置文件示例见 `jobs.example.json`：

```json
{
  "interval_min": 30,
  "jobs": [
    {
      "name": "example-weekly-show",
      "station": "QRR",
      "title": "番組名（部分一致）",
      "start_time": "2300",
      "days": ["mon", "wed", "fri"],
      "out_dir": "recordings",
      "format": "aac"
    },
    {
      "name": "example-title-match",
      "station": "QRR",
      "title": "キーワード",
      "out_dir": "recordings",
      "format": "m4a"
    }
  ]
}
```

### 字段说明

| 字段 | 说明 |
|---|---|
| `interval_min` | 守护模式巡检间隔（分钟，默认 30） |
| `name` | 任务名称 |
| `station` | 电台 ID |
| `start_time` | 节目开始时间 `HHMM`（JST）；与 `title` 至少提供一项 |
| `days` | 播出星期：`mon`..`sun` 或 `1`..`7`（1=周一），缺省为每天 |
| `title` | 节目标题子串匹配；与 `start_time` 同时提供时用于校验时段节目 |
| `out_dir` | 输出目录（相对配置文件所在目录解析） |
| `format` | 输出格式：`aac`（默认）/ `m4a` / `mp3` |
| `proxy` | 任务级代理（覆盖命令行 `--proxy`） |

### 运行说明

- タイムフリー 可听窗口为播出后 7 天；巡检会抓取窗口内所有符合条件且尚未录制的节目（错过播出时间可补录）。
- 录制记录保存在 `schedule-state.json`（与配置文件同目录），已录节目不会重复录制。
- 未配置 `start_time` 时，按 `title` 扫描近 7 天节目表。

```bash
# 常驻守护
radiko-ts schedule --config jobs.json --proxy http://127.0.0.1:<port>

# 单次巡检后退出（适合系统计划任务）
radiko-ts schedule --config jobs.json --proxy http://127.0.0.1:<port> --run-once
```

Windows 计划任务示例（每 30 分钟执行一次单次巡检）：

```bat
schtasks /Create /TN "radiko-ts" /SC MINUTE /MO 30 /F ^
  /TR "\"D:\tools\radiko-ts.exe\" schedule --config \"D:\radio\jobs.json\" --run-once"
```

## 故障排查

| 提示 | 原因与对策 |
|---|---|
| 区域受限 | 代理出口不在日本，请更换日本节点；或使用 premium 账号 |
| 服务端拒绝播放请求 | 服务端判定节目不可回放（可能已过 05:00 JST 广播日边界、超出 タイムフリー 可听期限或不支持回放） |
| 节目尚未开播 | 节目尚未播出；播出后 7 天内均可录制 |
| ffmpeg 未找到 | 使用 `--format m4a/mp3` 需要 ffmpeg：安装并加入 PATH，或使用 `--ffmpeg <path>` |
| 节目不存在 | 该时间无节目，请核对电台 ID 与时间 |

## 免责声明

本工具仅供个人收听与备份用途。请遵守 radiko 服务条款，勿公开分发录制内容。
