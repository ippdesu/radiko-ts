use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("区域受限：auth2 返回 OUT。radiko 免费收听仅限日本 IP，请确认代理出口位于日本，或改用 premium 账号")]
    GeoRestricted,
    #[error("在 {station} 的 {date} 节目中找不到开始时间 {cursor} 对应的节目")]
    ProgramNotFound {
        station: String,
        date: String,
        cursor: String,
    },
    #[error("服务端拒绝播放请求（HTTP {status}）：节目可能已过期、超出タイムフリー可听期限或不支持回放{detail}")]
    TimefreeUnavailable { status: u16, detail: String },
    #[error("节目尚未开播（{ft} 在未来，播出后 7 天内可录制）")]
    NotAired { ft: String },
    #[error("ffmpeg 未找到：请安装 ffmpeg 并加入 PATH，或用 --ffmpeg <path> 指定")]
    FfmpegNotFound,
}
