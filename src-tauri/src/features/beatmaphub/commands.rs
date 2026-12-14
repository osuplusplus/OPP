//! BeatmapHub 的 Tauri 命令薄层。
use tauri::State;
use uuid::{Uuid, Variant};

use crate::{
    error::{CommandError, CommandResult},
    infrastructure::logging::{finish_span, global},
    state::AppState,
};

use super::models::*;

/// 查询 BeatmapHub 认证状态与身份信息。
#[tauri::command]
pub fn get_beatmaphub_auth_status(state: State<'_, AppState>) -> CommandResult<AuthStatus> {
    state.beatmaphub.status()
}

/// 以当前 osu 登录身份连接 BeatmapHub。
#[tauri::command]
pub async fn login_beatmaphub(state: State<'_, AppState>) -> CommandResult<AuthStatus> {
    bootstrap_from_osu(&state).await
}

/// 与 `login_beatmaphub` 等价的兼容入口。
#[tauri::command]
pub async fn bootstrap_beatmaphub(state: State<'_, AppState>) -> CommandResult<AuthStatus> {
    bootstrap_from_osu(&state).await
}

/// 重置本地设备身份后重新连接 BeatmapHub。
#[tauri::command]
pub async fn reconnect_beatmaphub(state: State<'_, AppState>) -> CommandResult<AuthStatus> {
    let (user_id, username) = state
        .store
        .read(|persisted| (persisted.current_user_id, persisted.username.clone()))?;
    state
        .beatmaphub
        .reconnect(
            user_id.ok_or_else(crate::error::CommandError::auth_required)?,
            username.ok_or_else(crate::error::CommandError::auth_required)?,
        )
        .await
}

/// 从本地持久化读取 osu 身份并发起 bootstrap，未登录 osu 时报认证错误。
async fn bootstrap_from_osu(state: &AppState) -> CommandResult<AuthStatus> {
    let (user_id, username) = state
        .store
        .read(|persisted| (persisted.current_user_id, persisted.username.clone()))?;
    let user_id = user_id.ok_or_else(crate::error::CommandError::auth_required)?;
    let username = username.ok_or_else(crate::error::CommandError::auth_required)?;
    state.beatmaphub.bootstrap(user_id, username).await
}

/// 使用 PackHub 设备会话发送反馈，日志不记录正文。
#[tauri::command]
pub async fn submit_feedback(
    id: String,
    message: String,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    let span = global().map(|logger| logger.operation("feedback", "submit_feedback"));
    let result = async {
        let (id, message) = validate_feedback(&id, &message)?;
        match state.beatmaphub.send_feedback(id, message).await {
            Err(error) if error.code == "HUB_AUTH_REQUIRED" => {
                bootstrap_from_osu(&state).await?;
                state.beatmaphub.send_feedback(id, message).await
            }
            result => result,
        }
    }
    .await;
    finish_span(span, result)
}

fn validate_feedback<'a>(id: &str, message: &'a str) -> CommandResult<(Uuid, &'a str)> {
    let id = Uuid::parse_str(id)
        .ok()
        .filter(|id| id.get_version_num() == 4 && id.get_variant() == Variant::RFC4122)
        .ok_or_else(|| CommandError::new("INVALID_FEEDBACK", "反馈编号无效"))?;
    let message = message.trim();
    if message.is_empty()
        || message.chars().count() > 2_000
        || message
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n'))
    {
        return Err(CommandError::new("INVALID_FEEDBACK", "反馈正文无效"));
    }
    Ok((id, message))
}

#[cfg(test)]
mod feedback_tests {
    use super::validate_feedback;

    #[test]
    fn validates_feedback_by_unicode_character() {
        let id = "98ad995c-6875-4d46-b89b-e5f43066ca37";
        let text = "🎵".repeat(2_000);
        let padded = format!("　{text}\r\n");
        assert_eq!(validate_feedback(id, &padded).unwrap().1, text);
        for bad in [" \t　", "中\0文", &format!("{text}💬")] {
            assert!(validate_feedback(id, bad).is_err());
        }
        assert!(validate_feedback("not-a-uuid", "测试").is_err());
        assert_eq!(validate_feedback(id, "标题\n正文").unwrap().1, "标题\n正文");
    }
}

/// 注销 BeatmapHub 会话（本地保留设备身份）。
#[tauri::command]
pub async fn logout_beatmaphub(state: State<'_, AppState>) -> CommandResult<()> {
    state.beatmaphub.logout().await
}

/// 获取当前用户资料与已绑定设备列表。
#[tauri::command]
pub async fn get_beatmaphub_profile(state: State<'_, AppState>) -> CommandResult<Profile> {
    state.beatmaphub.profile().await
}

/// 吊销指定设备。
#[tauri::command]
pub async fn revoke_beatmaphub_device(
    device_id: String,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    state.beatmaphub.revoke_device(&device_id).await
}

/// 按分享码获取曲包详情。
#[tauri::command]
pub async fn get_beatmaphub_pack(
    share_id: String,
    state: State<'_, AppState>,
) -> CommandResult<Pack> {
    state.beatmaphub.get_pack(&share_id).await
}

/// 获取推荐曲包，`limit` 缺省为 20。
#[tauri::command]
pub async fn get_beatmaphub_recommendations(
    limit: Option<u8>,
    state: State<'_, AppState>,
) -> CommandResult<Vec<Pack>> {
    state.beatmaphub.recommendations(limit.unwrap_or(20)).await
}

/// 按关键词搜索曲包，`limit` 缺省为 20。
#[tauri::command]
pub async fn search_beatmaphub_packs(
    query: String,
    limit: Option<u8>,
    state: State<'_, AppState>,
) -> CommandResult<Vec<Pack>> {
    state.beatmaphub.search(&query, limit.unwrap_or(20)).await
}

/// 预览曲包，返回本地已有/缺失谱面集的拆分结果。
#[tauri::command]
pub async fn preview_beatmaphub_pack(
    share_id: String,
    state: State<'_, AppState>,
) -> CommandResult<PackPreview> {
    state.beatmaphub.preview_pack(&state, &share_id).await
}

/// 将收藏夹发布为曲包。
#[tauri::command]
pub async fn publish_beatmaphub_pack(
    folder_id: String,
    title: String,
    description: String,
    is_private: bool,
    state: State<'_, AppState>,
) -> CommandResult<PublishResult> {
    state
        .beatmaphub
        .publish(&state, &folder_id, title, description, is_private)
        .await
}

/// 用收藏夹内容更新已有曲包。
#[tauri::command]
pub async fn update_beatmaphub_pack(
    share_id: String,
    folder_id: String,
    title: String,
    description: String,
    is_private: bool,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    state
        .beatmaphub
        .update_pack(
            &state,
            &share_id,
            &folder_id,
            title,
            description,
            is_private,
        )
        .await
}

/// 删除曲包。
#[tauri::command]
pub async fn delete_beatmaphub_pack(
    share_id: String,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    state.beatmaphub.delete_pack(&share_id).await
}

/// 为曲包打 1 到 5 星评分。
#[tauri::command]
pub async fn rate_beatmaphub_pack(
    share_id: String,
    score: u8,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    state.beatmaphub.rate(&share_id, score).await
}

/// 收藏或取消收藏曲包。
#[tauri::command]
pub async fn favorite_beatmaphub_pack(
    share_id: String,
    enabled: bool,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    state.beatmaphub.favorite(&share_id, enabled).await
}

/// 点赞或取消点赞曲包。
#[tauri::command]
pub async fn like_beatmaphub_pack(
    share_id: String,
    enabled: bool,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    state.beatmaphub.like(&share_id, enabled).await
}

/// 拉取曲包评论，`limit` 缺省为 50。
#[tauri::command]
pub async fn get_beatmaphub_comments(
    share_id: String,
    limit: Option<u8>,
    state: State<'_, AppState>,
) -> CommandResult<Vec<PackComment>> {
    state
        .beatmaphub
        .comments(&share_id, limit.unwrap_or(50))
        .await
}

/// 发表曲包评论。
#[tauri::command]
pub async fn create_beatmaphub_comment(
    share_id: String,
    content: String,
    state: State<'_, AppState>,
) -> CommandResult<PackComment> {
    state.beatmaphub.create_comment(&share_id, content).await
}

/// 编辑自己发表的评论。
#[tauri::command]
pub async fn update_beatmaphub_comment(
    comment_id: String,
    content: String,
    state: State<'_, AppState>,
) -> CommandResult<PackComment> {
    state.beatmaphub.update_comment(&comment_id, content).await
}

/// 删除评论。
#[tauri::command]
pub async fn delete_beatmaphub_comment(
    comment_id: String,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    state.beatmaphub.delete_comment(&comment_id).await
}

/// 导入曲包为本地收藏夹，`resolved` 为前端解析的谱面集元数据。
#[tauri::command]
pub async fn import_beatmaphub_pack(
    share_id: String,
    resolved: Vec<ResolvedBeatmapset>,
    state: State<'_, AppState>,
) -> CommandResult<ImportResult> {
    state
        .beatmaphub
        .import_pack(&state, &share_id, resolved)
        .await
}

/// 把本地谱面集 ID 列表整体上传为云端备份（覆盖式替换）。
#[tauri::command]
pub async fn upload_beatmap_backup(
    state: State<'_, AppState>,
) -> CommandResult<BackupUploadResult> {
    state.beatmaphub.upload_backup(&state).await
}

/// 读取云端谱面备份，返回与本地库的已有 / 缺失统计。
#[tauri::command]
pub async fn get_beatmap_backup(state: State<'_, AppState>) -> CommandResult<BeatmapBackup> {
    state.beatmaphub.get_backup(&state).await
}

/// 删除云端谱面备份。
#[tauri::command]
pub async fn delete_beatmap_backup(state: State<'_, AppState>) -> CommandResult<()> {
    state.beatmaphub.delete_backup().await
}

/// 把云端谱面备份恢复为新的本地收藏夹。
#[tauri::command]
pub async fn restore_beatmap_backup(
    state: State<'_, AppState>,
) -> CommandResult<BackupRestoreResult> {
    state.beatmaphub.restore_backup(&state).await
}

/// 按关键词与排序搜索 osu!Collector 收藏集合（直连，无需身份）；
/// 空关键词即按最新上传浏览全部，`cursor` 透传上一页游标实现加载更多。
#[tauri::command]
pub async fn get_osu_collector_collections(
    search: Option<String>,
    sort_by: Option<String>,
    order_by: Option<String>,
    cursor: Option<i64>,
    per_page: Option<u32>,
    state: State<'_, AppState>,
) -> CommandResult<super::collector::CollectorListPage> {
    state
        .osu_collector
        .search(super::collector::CollectorSearch {
            search,
            sort_by,
            order_by,
            cursor,
            per_page,
        })
        .await
}

/// 查看 osu!Collector 收藏集合详情，附本地已有/缺失统计与难度样本。
#[tauri::command]
pub async fn get_osu_collector_collection(
    collection_id: i64,
    state: State<'_, AppState>,
) -> CommandResult<super::collector::CollectorCollectionDetail> {
    state.osu_collector.detail(&state, collection_id).await
}

/// 把 osu!Collector 收藏集合导入为新的本地收藏夹；进度经
/// `collector-import-progress` 事件广播，导入按页节流避免打挂源站。
#[tauri::command]
pub async fn import_osu_collector_collection(
    collection_id: i64,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<ImportResult> {
    state
        .osu_collector
        .import(&app, &state, collection_id)
        .await
}
