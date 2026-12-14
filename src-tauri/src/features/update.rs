//! 应用内更新：以 GitHub Tags 判断版本、以 Releases API 读取更新公告、
//! 以官方清单校验（受信公钥签名 + SHA256）并下载便携 EXE，
//! 交给便携更新助手完成原路径替换与重启。
use std::{
    env,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH, Signature, VerifyingKey};
use futures_util::StreamExt;
use reqwest::header::{ACCEPT, CACHE_CONTROL};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};
use tokio::{fs, io::AsyncWriteExt};

use crate::{
    domain::AppSettings,
    error::{CommandError, CommandResult},
    portable_update,
    state::AppState,
};

/// Releases 固定地址上的更新清单，含版本号、下载链接与 SHA256。
const LATEST_MANIFEST_URL: &str =
    "https://github.com/osuplusplus/OPP/releases/latest/download/latest.json";
/// 与清单配套的 Ed25519 分离签名文件；签名针对清单的原始字节。
const LATEST_MANIFEST_SIGNATURE_URL: &str =
    "https://github.com/osuplusplus/OPP/releases/latest/download/latest.json.sig";
/// 受信任的清单签名公钥（Ed25519 公钥，Base64 标准编码，32 字节）。
/// 这是内置的独立信任根：必须与 Release 工作流 secrets 中的
/// `RELEASE_MANIFEST_SIGNING_KEY` 私钥配对，且不得随清单或资产一同分发，
/// 否则同一发布渠道被攻破时可被替换。留空或非法时拒绝应用内自动更新。
const RELEASE_MANIFEST_PUBLIC_KEY: &str = "";
/// GitHub Tags API 地址；最新版本号以此为准。
const GITHUB_TAGS_URL: &str = "https://api.github.com/repos/osuplusplus/OPP/tags?per_page=100";
/// GitHub Releases API 地址前缀（按 tag 追加）；更新公告正文以此为准。
const GITHUB_RELEASE_URL: &str = "https://api.github.com/repos/osuplusplus/OPP/releases/tags/";
/// 国内 GitHub Release 镜像。版本检查仍直接访问 GitHub Tags API，只有大文件下载走镜像。
const RELEASE_MIRROR_PREFIX: &str = "https://gh-proxy.com/";
/// 便携 EXE 只允许来自官方 GitHub Release；清单被篡改时无法指向其他下载源。
const OFFICIAL_RELEASE_PREFIX: &str = "https://github.com/osuplusplus/OPP/releases/";
/// 更新包大小上限（1 GiB）：已知大小超限或流式累计超限都拒绝，防止写满磁盘。
const MAX_UPDATE_BYTES: u64 = 1024 * 1024 * 1024;
/// 向前端推送下载进度的全局事件名。
const UPDATE_PROGRESS_EVENT: &str = "update-progress";

/// 全局安装互斥标志；`UpdateGuard` 负责抢占与释放。
static UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// 官方 `latest.json` 清单结构。
#[derive(Debug, Clone, Deserialize)]
struct UpdateManifest {
    version: String,
    url: String,
    // 缺少 SHA256 时拒绝自动更新，见 parse_manifest_sha256。
    sha256: Option<String>,
}

/// Tags API 返回条目的最小子集（仅取名称）。
#[derive(Debug, Deserialize)]
struct GithubTag {
    name: String,
}

/// Releases API 返回条目的最小子集：发布名称、公告正文（Markdown）与发布时间。
#[derive(Debug, Deserialize)]
struct GithubRelease {
    name: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
}

/// 版本检查结果：展示用版本信息、发布页链接与是否可自动更新。
#[derive(Debug, Serialize)]
pub struct UpdateCheckResult {
    current_version: String,
    latest_version: String,
    latest_tag: String,
    is_latest: bool,
    release_name: Option<String>,
    release_url: String,
    published_at: Option<String>,
    release_notes: Option<String>,
    /// 平台是否支持便携 EXE 应用内更新（当前仅 Windows x64）。
    can_auto_update: bool,
    /// 检查阶段尚未下载，恒为 `None`。
    download_size: Option<u64>,
}

/// `update-progress` 事件的载荷：阶段、字节数与展示文案。
#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    phase: String,
    downloaded_bytes: u64,
    total_bytes: u64,
    message: String,
}

/// RAII 互斥守卫：获取时原子抢占安装标志，Drop 时复位，保证同一时刻只有一个安装任务。
struct UpdateGuard;

impl UpdateGuard {
    fn acquire() -> CommandResult<Self> {
        UPDATE_IN_PROGRESS
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| CommandError::new("UPDATE_ALREADY_RUNNING", "已有更新任务正在运行"))?;
        Ok(Self)
    }
}

impl Drop for UpdateGuard {
    fn drop(&mut self) {
        UPDATE_IN_PROGRESS.store(false, Ordering::Release);
    }
}

/// 解析 Release tag 为语义化版本，容忍可选的 `v`/`V` 前缀。
fn parse_release_version(value: &str) -> Result<Version, semver::Error> {
    Version::parse(value.trim().trim_start_matches(['v', 'V']))
}

/// 受信任公钥是否已配置；生产信任根缺失时整体降级为仅提示手动下载，
/// 避免给用户一个注定失败的安装入口。
fn trust_root_configured() -> bool {
    parse_trusted_public_key(RELEASE_MANIFEST_PUBLIC_KEY).is_ok()
}

/// 便携 EXE 自动更新仅支持 Windows x64 且信任根已配置；其余情况提示手动下载。
fn supports_auto_update() -> bool {
    cfg!(all(target_os = "windows", target_arch = "x86_64")) && trust_root_configured()
}

/// 由清单构造检查结果：校验两侧版本号与下载地址合法性，`is_latest` 按语义化比较。
fn build_update_result(
    current_version: &str,
    manifest: UpdateManifest,
    can_auto_update: bool,
) -> CommandResult<UpdateCheckResult> {
    let latest = parse_release_version(&manifest.version).map_err(|_| {
        CommandError::new(
            "INVALID_RELEASE_TAG",
            format!("更新清单版本号无效：{}", manifest.version),
        )
    })?;
    let current = parse_release_version(current_version).map_err(|_| {
        CommandError::new(
            "INVALID_APP_VERSION",
            format!("当前应用版本号无效：{current_version}"),
        )
    })?;
    validate_download_url(&manifest.url)?;

    let latest_version = latest.to_string();
    Ok(UpdateCheckResult {
        current_version: current_version.to_string(),
        latest_tag: format!("v{latest_version}"),
        is_latest: current >= latest,
        release_name: Some(format!("OPP v{latest_version}")),
        release_url: format!("https://github.com/osuplusplus/OPP/releases/tag/v{latest_version}"),
        published_at: None,
        release_notes: None,
        can_auto_update,
        download_size: None,
        latest_version,
    })
}

/// 强制下载地址为 HTTPS 且位于官方 GitHub Release 前缀之下。
fn validate_download_url(value: &str) -> CommandResult<()> {
    let url = reqwest::Url::parse(value)
        .map_err(|error| CommandError::new("INVALID_UPDATE_URL", error.to_string()))?;
    if url.scheme() != "https" {
        return Err(CommandError::new(
            "INVALID_UPDATE_URL",
            "更新包下载地址必须使用 HTTPS",
        ));
    }
    if !value.starts_with(OFFICIAL_RELEASE_PREFIX) {
        return Err(CommandError::new(
            "INVALID_UPDATE_URL",
            "更新包下载地址必须指向官方 GitHub Release",
        ));
    }
    Ok(())
}

/// 绑定清单版本与下载地址：官方下载路径（`/releases/download/<tag>/<资产>`）
/// 中的发布 tag 必须与已签版本一致，防止已签内容被指向另一个版本的资产。
fn validate_download_target(version: &Version, url: &str) -> CommandResult<()> {
    let invalid = || {
        CommandError::new(
            "INVALID_UPDATE_URL",
            "更新包下载地址与清单版本不一致，已拒绝安装",
        )
    };
    let parsed = reqwest::Url::parse(url).map_err(|_| invalid())?;
    let parts: Vec<&str> = parsed.path().split('/').collect();
    let tag = parts
        .get(5)
        .copied()
        .filter(|_| parts.get(4) == Some(&"download"))
        .ok_or_else(invalid)?;
    let tag_version = parse_release_version(tag).map_err(|_| invalid())?;
    if tag_version != *version {
        return Err(invalid());
    }
    Ok(())
}

/// 为官方下载地址追加国内镜像前缀；已是镜像地址则原样返回，避免重复拼接。
fn mirror_download_url(value: &str) -> CommandResult<String> {
    if let Some(inner) = value.strip_prefix(RELEASE_MIRROR_PREFIX) {
        validate_download_url(inner)?;
        return Ok(value.to_string());
    }
    validate_download_url(value)?;
    Ok(format!("{RELEASE_MIRROR_PREFIX}{value}"))
}

/// 下载前必须拿到清单中的 SHA256，缺失或格式非法都拒绝安装；
/// 第三方镜像（gh-proxy）由此只承载字节，不承载信任。
fn parse_manifest_sha256(manifest: &UpdateManifest) -> CommandResult<[u8; 32]> {
    let invalid = || {
        CommandError::new(
            "UPDATE_MANIFEST_INCOMPLETE",
            "更新清单缺少有效的 SHA256 校验值，请稍后重试或手动下载更新",
        )
    };
    let raw = manifest.sha256.as_deref().unwrap_or_default().trim();
    let bytes = raw.as_bytes();
    if raw.len() != 64 {
        return Err(invalid());
    }
    let mut digest = [0_u8; 32];
    for (index, slot) in digest.iter_mut().enumerate() {
        match (
            (bytes[index * 2] as char).to_digit(16),
            (bytes[index * 2 + 1] as char).to_digit(16),
        ) {
            (Some(high), Some(low)) => *slot = (high * 16 + low) as u8,
            _ => return Err(invalid()),
        }
    }
    Ok(digest)
}

/// 解析内置的受信公钥；未配置或格式非法时返回信任根缺失错误（fail closed）。
fn parse_trusted_public_key(value: &str) -> CommandResult<VerifyingKey> {
    let invalid = || {
        CommandError::new(
            "UPDATE_TRUST_ROOT_MISSING",
            "更新清单签名公钥未配置，已拒绝自动更新",
        )
    };
    let raw = value.trim();
    if raw.is_empty() {
        return Err(invalid());
    }
    let bytes = STANDARD
        .decode(raw)
        .ok()
        .filter(|bytes| bytes.len() == PUBLIC_KEY_LENGTH)
        .and_then(|bytes| <[u8; PUBLIC_KEY_LENGTH]>::try_from(bytes).ok())
        .ok_or_else(invalid)?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| invalid())
}

/// 用受信公钥验证清单原始字节的 Ed25519 签名；签名或内容不符一律拒绝。
/// 这道独立于清单下载渠道的验证确保：即使 GitHub 账号或清单固定地址被篡改，
/// 没有签名私钥的攻击者也无法让客户端接受伪造的更新。
fn verify_manifest_signature_with_key(
    raw_manifest: &[u8],
    signature: &str,
    public_key: &VerifyingKey,
) -> CommandResult<()> {
    let invalid = || {
        CommandError::new(
            "UPDATE_SIGNATURE_INVALID",
            "更新清单签名验证失败，已取消安装（请稍后重试或手动下载更新）",
        )
    };
    let bytes = STANDARD
        .decode(signature.trim())
        .ok()
        .filter(|bytes| bytes.len() == SIGNATURE_LENGTH)
        .ok_or_else(invalid)?;
    let signature = Signature::from_slice(&bytes).map_err(|_| invalid())?;
    public_key
        .verify_strict(raw_manifest, &signature)
        .map_err(|_| invalid())
}

/// 读取内置信任根并验证清单签名。
fn verify_manifest_signature(raw_manifest: &[u8], signature: &str) -> CommandResult<()> {
    let public_key = parse_trusted_public_key(RELEASE_MANIFEST_PUBLIC_KEY)?;
    verify_manifest_signature_with_key(raw_manifest, signature, &public_key)
}

/// 构造更新专用 HTTP 客户端，User-Agent 携带版本号便于服务端区分来源。
fn http_client(current_version: &str) -> CommandResult<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        // 只限制单次读取停顿，避免网络较慢时整个大文件被总时限中断。
        .read_timeout(Duration::from_secs(60))
        .user_agent(format!("OPP/{current_version}"))
        .build()
        .map_err(|error| CommandError::network(format!("无法创建更新请求：{error}")))
}

/// 拉取官方 `latest.json` 更新清单的原始字节；签名验证与解析都基于这些字节。
async fn fetch_manifest_bytes(client: &reqwest::Client) -> CommandResult<Vec<u8>> {
    let response = client
        .get(LATEST_MANIFEST_URL)
        .header(ACCEPT, "application/json")
        .header(CACHE_CONTROL, "no-cache")
        .send()
        .await
        .map_err(|error| CommandError::network(format!("无法连接 GitHub：{error}")))?;
    if !response.status().is_success() {
        return Err(CommandError::network(format!(
            "GitHub 更新清单读取失败（HTTP {}）",
            response.status()
        )));
    }
    response
        .bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|error| {
            CommandError::new("INVALID_RELEASE_DATA", format!("无法读取更新清单：{error}"))
        })
}

/// 拉取与清单配套的分离签名（Base64 文本）。签名文件很小，与清单一样
/// 始终直连官方固定地址，不经过国内镜像。
async fn fetch_manifest_signature(client: &reqwest::Client) -> CommandResult<String> {
    let response = client
        .get(LATEST_MANIFEST_SIGNATURE_URL)
        .header(ACCEPT, "text/plain")
        .header(CACHE_CONTROL, "no-cache")
        .send()
        .await
        .map_err(|error| CommandError::network(format!("无法连接 GitHub：{error}")))?;
    if !response.status().is_success() {
        return Err(CommandError::network(format!(
            "更新清单签名读取失败（HTTP {}）",
            response.status()
        )));
    }
    response.text().await.map_err(|error| {
        CommandError::new(
            "INVALID_RELEASE_DATA",
            format!("无法读取更新清单签名：{error}"),
        )
    })
}

/// 从 Tags API 中选出语义化版本最高的 tag 作为最新版本；无法解析的 tag 被忽略。
async fn fetch_latest_tag(client: &reqwest::Client) -> CommandResult<String> {
    let response = client
        .get(GITHUB_TAGS_URL)
        .header(ACCEPT, "application/vnd.github+json")
        .header(CACHE_CONTROL, "no-cache")
        .send()
        .await
        .map_err(|error| CommandError::network(format!("无法连接 GitHub Tags：{error}")))?;
    if !response.status().is_success() {
        return Err(CommandError::network(format!(
            "GitHub Tags 读取失败（HTTP {}）",
            response.status()
        )));
    }
    let tags = response.json::<Vec<GithubTag>>().await.map_err(|error| {
        CommandError::new(
            "INVALID_RELEASE_DATA",
            format!("无法读取 GitHub Tags：{error}"),
        )
    })?;
    tags.into_iter()
        .filter_map(|tag| {
            parse_release_version(&tag.name)
                .ok()
                .map(|version| (version, tag.name))
        })
        .max_by(|left, right| left.0.cmp(&right.0))
        .map(|(_, name)| name)
        .ok_or_else(|| CommandError::new("NO_RELEASE_TAG", "GitHub 没有可用的版本 Tag"))
}

/// 拉取指定 tag 的 Release 元信息（名称 / 公告正文 / 发布时间）。
/// 公告属于展示性信息：获取失败只记日志并返回 `None`，不影响版本判断。
async fn fetch_release(client: &reqwest::Client, tag: &str) -> Option<GithubRelease> {
    let result = async {
        let response = client
            .get(format!("{GITHUB_RELEASE_URL}{tag}"))
            .header(ACCEPT, "application/vnd.github+json")
            .header(CACHE_CONTROL, "no-cache")
            .send()
            .await
            .map_err(|error| CommandError::network(format!("无法连接 GitHub Releases：{error}")))?;
        if !response.status().is_success() {
            return Err(CommandError::network(format!(
                "GitHub Release 读取失败（HTTP {}）",
                response.status()
            )));
        }
        response.json::<GithubRelease>().await.map_err(|error| {
            CommandError::new("INVALID_RELEASE_DATA", format!("无法读取 Release：{error}"))
        })
    };
    match result.await {
        Ok(release) => Some(release),
        Err(error) => {
            crate::log_warn!("update", "读取更新公告失败：{}", error.message);
            None
        }
    }
}

#[tauri::command]
/// 读取 GitHub Tags 并比较当前版本；启动检查失败不会阻塞其他功能。
pub async fn check_for_updates(app: AppHandle) -> CommandResult<UpdateCheckResult> {
    let current_version = app.package_info().version.to_string();
    let client = http_client(&current_version)?;
    // 版本判断只依赖 GitHub Tags；下载清单在用户确认安装时再读取。
    let latest_tag = fetch_latest_tag(&client).await?;
    let release = fetch_release(&client, &latest_tag).await;
    let manifest = UpdateManifest {
        version: latest_tag.clone(),
        url: format!("https://github.com/osuplusplus/OPP/releases/tag/{latest_tag}"),
        sha256: None,
    };
    let mut result = build_update_result(&current_version, manifest, supports_auto_update())?;
    if let Some(release) = release {
        // 优先展示 Release 页面本身的名称与公告；正文为空时保留前端兜底文案。
        result.release_name = release
            .name
            .filter(|name| !name.trim().is_empty())
            .or(result.release_name);
        result.release_notes = release.body.filter(|body| !body.trim().is_empty());
        result.published_at = release.published_at;
    }
    Ok(result)
}

#[tauri::command]
/// 下载最新便携 EXE，随后启动临时助手完成原路径替换和重启。
pub async fn download_and_install_update(
    app: AppHandle,
    expected_version: String,
) -> CommandResult<()> {
    let _guard = UpdateGuard::acquire()?;
    if !supports_auto_update() {
        return Err(CommandError::new(
            "AUTO_UPDATE_UNSUPPORTED",
            "当前平台暂不支持便携 EXE 应用内更新",
        ));
    }

    let current_version = app.package_info().version.to_string();
    let client = http_client(&current_version)?;
    // 安装前重新读取清单，避免检查后 latest 指向了另一个版本。
    // 清单必须先通过内置公钥的 Ed25519 签名验证，才被接受和解析。
    let raw_manifest = fetch_manifest_bytes(&client).await?;
    let signature = fetch_manifest_signature(&client).await?;
    if let Err(error) = verify_manifest_signature(&raw_manifest, &signature) {
        crate::log_warn!("update", "更新清单签名验证失败：{}", error.message);
        return Err(error);
    }
    // 已签清单是权威来源：版本、地址与哈希全部取自验签后的字节，不再被
    // 外部 Tags API 覆盖；发布 tag 必须与清单版本一致，防止下载地址与
    // 已签内容张冠李戴。
    let manifest: UpdateManifest = serde_json::from_slice(&raw_manifest).map_err(|error| {
        CommandError::new("INVALID_RELEASE_DATA", format!("无法读取更新清单：{error}"))
    })?;
    let latest = parse_release_version(&manifest.version)
        .map_err(|_| CommandError::new("INVALID_RELEASE_TAG", "更新清单版本号无效"))?;
    validate_download_target(&latest, &manifest.url)?;
    let expected = parse_release_version(&expected_version)
        .map_err(|_| CommandError::new("INVALID_UPDATE_VERSION", "目标更新版本号无效"))?;
    let current = parse_release_version(&current_version)
        .map_err(|_| CommandError::new("INVALID_APP_VERSION", "当前应用版本号无效"))?;
    if latest != expected || latest <= current {
        return Err(CommandError::new(
            "UPDATE_VERSION_CHANGED",
            "最新版本已经变化，请重新检查更新",
        ));
    }
    let download_url = mirror_download_url(&manifest.url)?;
    let expected_sha256 = parse_manifest_sha256(&manifest)?;

    let current_exe = env::current_exe().map_err(|error| {
        CommandError::new("UPDATE_PATH_ERROR", format!("无法定位当前程序：{error}"))
    })?;
    let paths = portable_update::paths_for(&current_exe, &latest.to_string()).map_err(|error| {
        CommandError::new("UPDATE_PATH_ERROR", format!("无法准备更新路径：{error}"))
    })?;
    let partial = paths.staged.with_extension("exe.part");
    remove_file_if_exists(&partial).await?;
    remove_file_if_exists(&paths.staged).await?;

    let downloaded =
        match download_asset(&app, &client, &download_url, &partial, expected_sha256).await {
            Ok(downloaded) => downloaded,
            Err(error) => {
                let _ = fs::remove_file(&partial).await;
                return Err(error);
            }
        };
    emit_progress(
        &app,
        "preparing",
        downloaded,
        downloaded,
        "正在准备替换程序文件",
    );

    if let Err(error) = fs::rename(&partial, &paths.staged).await {
        let _ = fs::remove_file(&partial).await;
        return Err(CommandError::new(
            "UPDATE_STAGE_FAILED",
            format!("无法保存更新包：{error}"),
        ));
    }
    if let Err(error) = portable_update::launch_helper(&paths) {
        let _ = fs::remove_file(&paths.staged).await;
        return Err(CommandError::new(
            "UPDATE_HELPER_FAILED",
            format!("无法启动更新助手：{error}"),
        ));
    }
    emit_progress(
        &app,
        "restarting",
        downloaded,
        downloaded,
        "更新已就绪，正在重启 OPP",
    );
    app.exit(0);
    Ok(())
}

/// 流式下载更新包到 `.part` 文件：边下边算 SHA256、双重限制大小、
/// 节流推送进度，完成后校验哈希是否与清单一致。
async fn download_asset(
    app: &AppHandle,
    client: &reqwest::Client,
    url: &str,
    destination: &Path,
    expected_sha256: [u8; 32],
) -> CommandResult<u64> {
    let response = client
        .get(url)
        .header(CACHE_CONTROL, "no-cache")
        .send()
        .await
        .map_err(|error| CommandError::network(format!("更新包下载失败：{error}")))?;
    if !response.status().is_success() {
        return Err(CommandError::network(format!(
            "更新包下载失败（HTTP {}）",
            response.status()
        )));
    }

    let total_bytes = response.content_length().unwrap_or(0);
    if total_bytes > MAX_UPDATE_BYTES {
        return Err(CommandError::new(
            "UPDATE_SIZE_LIMIT",
            "更新包大小超出允许范围",
        ));
    }
    emit_progress(app, "downloading", 0, total_bytes, "正在下载新版本");

    let mut file = fs::File::create(destination).await.map_err(|error| {
        CommandError::new(
            "UPDATE_DIRECTORY_NOT_WRITABLE",
            format!("当前程序目录不可写：{error}"),
        )
    })?;
    let mut stream = response.bytes_stream();
    let mut hasher = Sha256::new();
    let mut downloaded = 0_u64;
    let mut last_progress = Instant::now();
    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|error| CommandError::network(format!("更新包下载中断：{error}")))?;
        hasher.update(&chunk);
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > MAX_UPDATE_BYTES || (total_bytes > 0 && downloaded > total_bytes) {
            return Err(CommandError::new(
                "UPDATE_SIZE_LIMIT",
                "更新包实际大小超出允许范围",
            ));
        }
        file.write_all(&chunk).await.map_err(|error| {
            CommandError::new("UPDATE_WRITE_FAILED", format!("更新包写入失败：{error}"))
        })?;
        // 限制前端事件频率，避免高速下载时每个网络分片都触发一次 React 更新。
        if (total_bytes > 0 && downloaded == total_bytes)
            || last_progress.elapsed() >= Duration::from_millis(100)
        {
            emit_progress(
                app,
                "downloading",
                downloaded,
                total_bytes,
                "正在下载新版本",
            );
            last_progress = Instant::now();
        }
    }
    file.flush().await.map_err(|error| {
        CommandError::new("UPDATE_WRITE_FAILED", format!("更新包写入失败：{error}"))
    })?;
    file.sync_all().await.map_err(|error| {
        CommandError::new("UPDATE_WRITE_FAILED", format!("更新包落盘失败：{error}"))
    })?;
    if total_bytes > 0 && downloaded != total_bytes {
        return Err(CommandError::new(
            "UPDATE_DOWNLOAD_INCOMPLETE",
            "更新包下载不完整",
        ));
    }
    let actual_sha256: [u8; 32] = hasher.finalize().into();
    if actual_sha256 != expected_sha256 {
        return Err(CommandError::new(
            "UPDATE_HASH_MISMATCH",
            "更新包 SHA256 校验失败，已取消安装（下载内容与官方发布不一致）",
        ));
    }
    // 服务端未返回 Content-Length 时也补发一次最终进度。
    emit_progress(
        app,
        "downloading",
        downloaded,
        if total_bytes > 0 {
            total_bytes
        } else {
            downloaded
        },
        "正在下载新版本",
    );
    Ok(downloaded)
}

/// 向前端发射一次进度事件；发射失败仅忽略，不打断下载流程。
fn emit_progress(
    app: &AppHandle,
    phase: &str,
    downloaded_bytes: u64,
    total_bytes: u64,
    message: &str,
) {
    let _ = app.emit(
        UPDATE_PROGRESS_EVENT,
        UpdateProgress {
            phase: phase.into(),
            downloaded_bytes,
            total_bytes,
            message: message.into(),
        },
    );
}

/// 删除文件，不存在视为成功；其余失败转为可展示错误。
async fn remove_file_if_exists(path: &Path) -> CommandResult<()> {
    match fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(CommandError::new(
            "UPDATE_FILE_CLEANUP_FAILED",
            format!("无法清理旧更新文件：{error}"),
        )),
    }
}

#[tauri::command]
/// 记录用户忽略的版本；忽略只影响启动自动提示，不影响手动检查。
pub fn ignore_update_version(
    version: String,
    state: State<'_, AppState>,
) -> CommandResult<AppSettings> {
    let normalized = parse_release_version(&version)
        .map_err(|_| CommandError::new("INVALID_UPDATE_VERSION", "要忽略的更新版本号无效"))?;
    state.store.update(|persisted| {
        persisted.settings.ignored_update_version = Some(normalized.to_string());
        persisted.settings.clone()
    })
}

#[cfg(test)]
mod tests {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use ed25519_dalek::{Signer, SigningKey, VerifyingKey};

    use super::{
        UpdateManifest, build_update_result, mirror_download_url, parse_release_version,
        parse_trusted_public_key, validate_download_target, validate_download_url,
        verify_manifest_signature_with_key,
    };

    /// 测试专用密钥材料（种子字节 1..=32），仅用于单测，不是生产信任根。
    const TEST_PUBLIC_KEY_B64: &str = "ebVWLo/mVPlAeLES6KmLp5AfhTrmlb7X4OORC60ElmQ=";
    const TEST_MANIFEST: &str = r#"{"version":"1.2.3","url":"https://github.com/osuplusplus/OPP/releases/download/v1.2.3/OPP_1.2.3_windows_x64_portable.exe","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
    /// 由 scripts/sign-update-manifest.mjs（Node crypto）对 TEST_MANIFEST 签出的签名。
    const PIPELINE_SIGNATURE_B64: &str =
        "O2xA2Jk1QkF1ujCIsk7WFdxst7ddk4da0C5enzBkHmYYHoXIX/t+vFlVO/7Y1NWFhpjVWPkDF4waF8u3SUGABg==";

    fn manifest(version: &str) -> UpdateManifest {
        UpdateManifest {
            version: version.into(),
            url: format!("https://github.com/osuplusplus/OPP/releases/download/v{version}/OPP.exe"),
            sha256: Some("a".repeat(64)),
        }
    }

    #[test]
    fn parses_release_tags_with_optional_v_prefix() {
        assert_eq!(
            parse_release_version("v1.2.3").unwrap().to_string(),
            "1.2.3"
        );
        assert_eq!(
            parse_release_version("V2.0.0").unwrap().to_string(),
            "2.0.0"
        );
    }

    #[test]
    fn follows_semantic_version_ordering() {
        let current = parse_release_version("0.10.0").unwrap();
        let older = parse_release_version("v0.9.9").unwrap();
        assert!(current > older);
    }

    #[test]
    fn maps_manifest_to_an_installable_update() {
        let result =
            build_update_result("1.0.0", manifest("1.1.0"), true).expect("build update result");

        assert!(!result.is_latest);
        assert!(result.can_auto_update);
        assert_eq!(result.latest_version, "1.1.0");
        assert_eq!(result.download_size, None);
        assert_eq!(result.release_notes, None);
    }

    #[test]
    fn rejects_non_https_download_urls() {
        let error = validate_download_url("http://example.test/OPP.exe")
            .expect_err("non-HTTPS URL must fail");

        assert_eq!(error.code, "INVALID_UPDATE_URL");
    }

    #[test]
    fn rejects_non_github_asset_urls() {
        let error = validate_download_url("https://example.test/OPP.exe")
            .expect_err("non-GitHub URL must fail");

        assert_eq!(error.code, "INVALID_UPDATE_URL");
    }

    #[test]
    fn rejects_manifests_without_sha256() {
        let mut item = manifest("1.1.0");
        item.sha256 = None;

        let error = super::parse_manifest_sha256(&item).expect_err("missing hash must fail");

        assert_eq!(error.code, "UPDATE_MANIFEST_INCOMPLETE");
    }

    #[test]
    fn rejects_malformed_manifest_sha256() {
        let mut short = manifest("1.1.0");
        short.sha256 = Some("zz".into());

        let error = super::parse_manifest_sha256(&short).expect_err("malformed hash must fail");

        assert_eq!(error.code, "UPDATE_MANIFEST_INCOMPLETE");

        // 大写十六进制同样接受，摘要按字节比较。
        let mut upper = manifest("1.1.0");
        upper.sha256 = Some("ABCD".repeat(16));
        assert!(super::parse_manifest_sha256(&upper).is_ok());
    }

    #[test]
    fn prefixes_release_downloads_with_domestic_mirror() {
        let mirrored = mirror_download_url(
            "https://github.com/osuplusplus/OPP/releases/download/v1.2.3/OPP.exe",
        )
        .expect("valid GitHub URL should be mirrored");
        assert_eq!(
            mirrored,
            "https://gh-proxy.com/https://github.com/osuplusplus/OPP/releases/download/v1.2.3/OPP.exe"
        );
    }

    #[test]
    fn does_not_double_prefix_mirrored_downloads() {
        let url = "https://gh-proxy.com/https://github.com/osuplusplus/OPP/releases/download/v1.2.3/OPP.exe";
        assert_eq!(mirror_download_url(url).unwrap(), url);
    }

    #[test]
    fn rejects_invalid_manifest_versions() {
        let error = build_update_result("1.0.0", manifest("latest"), true)
            .expect_err("invalid version should fail");

        assert_eq!(error.code, "INVALID_RELEASE_TAG");
    }

    fn pipeline_test_key() -> VerifyingKey {
        let bytes: [u8; 32] = STANDARD
            .decode(TEST_PUBLIC_KEY_B64)
            .expect("test public key must decode")
            .try_into()
            .expect("test public key must be 32 bytes");
        VerifyingKey::from_bytes(&bytes).expect("test public key must be valid")
    }

    #[test]
    fn accepts_manifest_signed_by_release_pipeline_key() {
        // 跨实现一致性：发布流水线用 Node crypto 签发，客户端用 ed25519-dalek 验证。
        verify_manifest_signature_with_key(
            TEST_MANIFEST.as_bytes(),
            PIPELINE_SIGNATURE_B64,
            &pipeline_test_key(),
        )
        .expect("pipeline-generated signature must verify");
    }

    #[test]
    fn rust_signing_matches_pipeline_signature_deterministically() {
        // Ed25519 按规范确定性签名：同一密钥与内容得到逐字节相同的签名。
        let mut seed = [0_u8; 32];
        for (index, byte) in seed.iter_mut().enumerate() {
            *byte = (index + 1) as u8;
        }
        let signature = SigningKey::from_bytes(&seed).sign(TEST_MANIFEST.as_bytes());
        assert_eq!(
            STANDARD.encode(signature.to_bytes()),
            PIPELINE_SIGNATURE_B64
        );
    }

    #[test]
    fn rejects_tampered_manifest() {
        let tampered = TEST_MANIFEST.replace("\"1.2.3\"", "\"9.9.9\"");
        assert_ne!(tampered, TEST_MANIFEST);

        let error = verify_manifest_signature_with_key(
            tampered.as_bytes(),
            PIPELINE_SIGNATURE_B64,
            &pipeline_test_key(),
        )
        .expect_err("tampered manifest must fail");

        assert_eq!(error.code, "UPDATE_SIGNATURE_INVALID");
    }

    #[test]
    fn rejects_signature_from_untrusted_key() {
        let forged = STANDARD.encode(
            SigningKey::from_bytes(&[7_u8; 32])
                .sign(TEST_MANIFEST.as_bytes())
                .to_bytes(),
        );

        let error = verify_manifest_signature_with_key(
            TEST_MANIFEST.as_bytes(),
            &forged,
            &pipeline_test_key(),
        )
        .expect_err("untrusted key signature must fail");

        assert_eq!(error.code, "UPDATE_SIGNATURE_INVALID");
    }

    #[test]
    fn rejects_malformed_signatures() {
        let key = pipeline_test_key();
        let cases = ["", "not-base64!!", "AAAA", &"aa".repeat(64)];
        for signature in cases {
            let error =
                verify_manifest_signature_with_key(TEST_MANIFEST.as_bytes(), signature, &key)
                    .expect_err("malformed signature must fail");

            assert_eq!(error.code, "UPDATE_SIGNATURE_INVALID");
        }
    }

    #[test]
    fn ignores_surrounding_whitespace_in_signature() {
        let padded = format!("{PIPELINE_SIGNATURE_B64}\n");

        verify_manifest_signature_with_key(TEST_MANIFEST.as_bytes(), &padded, &pipeline_test_key())
            .expect("trimmed signature must verify");
    }

    #[test]
    fn trust_root_must_be_configured_and_valid() {
        let cases = ["", "   ", "not-base64!!", &"aa".repeat(20)];
        for value in cases {
            let error = parse_trusted_public_key(value).expect_err("invalid trust root must fail");

            assert_eq!(error.code, "UPDATE_TRUST_ROOT_MISSING");
        }
        parse_trusted_public_key(TEST_PUBLIC_KEY_B64).expect("valid trust root must parse");
    }

    #[test]
    fn binds_manifest_version_to_download_tag() {
        let version = parse_release_version("1.2.3").expect("version must parse");
        validate_download_target(
            &version,
            "https://github.com/osuplusplus/OPP/releases/download/v1.2.3/OPP_1.2.3_windows_x64_portable.exe",
        )
        .expect("matching tag must pass");

        let mismatch = validate_download_target(
            &version,
            "https://github.com/osuplusplus/OPP/releases/download/v9.9.9/OPP.exe",
        )
        .expect_err("version/tag mismatch must fail");
        assert_eq!(mismatch.code, "INVALID_UPDATE_URL");

        let page = validate_download_target(
            &version,
            "https://github.com/osuplusplus/OPP/releases/tag/v1.2.3",
        )
        .expect_err("release page URL must fail");
        assert_eq!(page.code, "INVALID_UPDATE_URL");

        let untagged = validate_download_target(
            &version,
            "https://github.com/osuplusplus/OPP/releases/download/latest/OPP.exe",
        )
        .expect_err("non-semantic tag must fail");
        assert_eq!(untagged.code, "INVALID_UPDATE_URL");
    }
}
