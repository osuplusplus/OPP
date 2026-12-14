//! 镜像适配层：抹平各下载/元数据镜像的 URL 与响应差异，
//! 统一超时、限速与取消处理，并提供健康状态探测。

use std::{
    io::Cursor,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use reqwest::{Response, StatusCode, header::CONTENT_DISPOSITION};
use serde_json::Value;

use crate::error::{CommandError, CommandResult};
use crate::infrastructure::http::{HttpClientSpec, http_client};
use crate::infrastructure::logging::{finish_span, global};
use crate::tools::archive_guard::read_limited;

// 镜像响应体统一上限：Content-Length 与实际累计字节双重校验。
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
// 单难度 .osu 元数据文件的读取上限，与下载校验（download.rs）一致。
const MAX_OSU_FILE_BYTES: u64 = 16 * 1024 * 1024;
// 元数据压缩包（如 Nerinyan 整包 .osz）条目数上限。
const MAX_METADATA_ARCHIVE_ENTRIES: usize = 10_000;

// 支持的镜像基址与官方 `.osu` 元数据端点；各源路径差异在 `osz_with_progress` 中逐源映射。
pub const NERINYAN_BASE_URL: &str = "https://api.nerinyan.moe";
pub const CATBOY_BASE_URL: &str = "https://catboy.best";
pub const HINAI_BASE_URL: &str = "https://mirror.hinamizawa.ai";
pub const SAYOBOT_BASE_URL: &str = "https://dl.sayobot.cn";
pub const OSU_DIRECT_BASE_URL: &str = "https://osu.direct";
pub const NEKOHA_BASE_URL: &str = "https://mirror.nekoha.moe";
pub const OSU_METADATA_URL: &str = "https://osu.ppy.sh/osu";

/// 单个镜像的健康与能力快照，供前端下载源选择器展示。
/// `retry_after_seconds` 取自限速响应的 `Retry-After` 头，用于提示稍后重试。
#[derive(Debug, Clone, serde::Serialize)]
pub struct ProviderStatus {
    pub id: String,
    pub label: String,
    pub online: bool,
    pub supports_search: bool,
    pub supports_metadata: bool,
    pub supports_osu_download: bool,
    pub supports_osz_download: bool,
    pub retry_after_seconds: Option<u64>,
    pub message: Option<String>,
}

/// 镜像返回的原始内容；`suggested_filename` 来自 `Content-Disposition`（可能缺失），
/// `source` 记录实际命中的镜像，供日志与文件命名使用。
#[derive(Debug, Clone)]
pub struct ProviderBytes {
    pub bytes: Vec<u8>,
    pub suggested_filename: Option<String>,
    pub source: String,
}

/// 所有镜像共用的 HTTP 注册表；复用同一客户端以共享连接池与统一超时配置。
#[derive(Clone)]
pub struct ProviderRegistry {
    client: reqwest::Client,
}

impl ProviderRegistry {
    /// 构建镜像客户端：连接 10 秒、整体 120 秒超时，防止单个镜像拖垮批量下载。
    pub fn new() -> CommandResult<Self> {
        let client = http_client(HttpClientSpec {
            connect_timeout: Some(Duration::from_secs(10)),
            timeout: Some(Duration::from_secs(120)),
            ua_note: " (beatmap adapters)",
        })?;
        Ok(Self { client })
    }

    /// 查询单个难度（beatmap）的 Nerinyan 元数据。
    pub async fn nerinyan_beatmap(&self, id: u64) -> CommandResult<Value> {
        self.json_get(
            &format!("{NERINYAN_BASE_URL}/v2/beatmaps/{id}"),
            "NERINYAN_METADATA_FAILED",
        )
        .await
    }

    /// 下载整个谱面集的 Nerinyan `.osz` 压缩包。
    pub async fn nerinyan_osz(&self, id: u64) -> CommandResult<ProviderBytes> {
        self.bytes_get(
            &format!("{NERINYAN_BASE_URL}/d/{id}"),
            "NERINYAN_DOWNLOAD_FAILED",
            "nerinyan",
        )
        .await
    }

    /// 下载 `.osz` 并以累计字节数回调进度。
    /// 各镜像的“无视频”参数形态不同：Sayobot 用路径段 `full/novideo`，
    /// Hinai/Catboy 用 `?novideo=true`，Nerinyan/osu.direct 用 `?noVideo=true`，
    /// Nekoha 用 `?noVideo=1`。
    pub async fn osz_with_progress<F>(
        &self,
        id: u64,
        provider: &str,
        include_video: bool,
        cancel: &AtomicBool,
        on_progress: &mut F,
    ) -> CommandResult<ProviderBytes>
    where
        F: FnMut(u64, Option<u64>),
    {
        let span = global().map(|logger| {
            logger.operation("beatmap.provider", format!("download:{provider}:{id}"))
        });
        let result = async {
            let (url, code, fallback_name) = match provider {
                "sayobot" => (
                    format!(
                        "{SAYOBOT_BASE_URL}/beatmaps/download/{}/{id}",
                        if include_video { "full" } else { "novideo" }
                    ),
                    "SAYOBOT_DOWNLOAD_FAILED",
                    Some(format!("{id}.osz")),
                ),
                "hinai" => (
                    format!(
                        "{HINAI_BASE_URL}/api/v1/hinai/d/{id}{}",
                        if include_video { "" } else { "?novideo=true" }
                    ),
                    "HINAI_DOWNLOAD_FAILED",
                    None,
                ),
                "catboy" => (
                    format!(
                        "{CATBOY_BASE_URL}/d/{id}{}",
                        if include_video { "" } else { "?novideo=true" }
                    ),
                    "CATBOY_DOWNLOAD_FAILED",
                    Some(format!("{id}.osz")),
                ),
                "osudirect" => (
                    format!(
                        "{OSU_DIRECT_BASE_URL}/api/d/{id}{}",
                        if include_video { "" } else { "?noVideo=true" }
                    ),
                    "OSUDIRECT_DOWNLOAD_FAILED",
                    Some(format!("{id}.osz")),
                ),
                "nekoha" => (
                    format!(
                        "{NEKOHA_BASE_URL}/api/download/{id}{}",
                        if include_video { "" } else { "?noVideo=1" }
                    ),
                    "NEKOHA_DOWNLOAD_FAILED",
                    Some(format!("{id}.osz")),
                ),
                "nerinyan" => (
                    format!(
                        "{NERINYAN_BASE_URL}/d/{id}{}",
                        if include_video { "" } else { "?noVideo=true" }
                    ),
                    "NERINYAN_DOWNLOAD_FAILED",
                    None,
                ),
                _ => unreachable!("download adapter list only contains registered providers"),
            };
            // 20 秒内未收到响应头即判定该镜像失败，交由上层切换备用源。
            let request = tokio::time::timeout(Duration::from_secs(20), self.client.get(&url).send());
            tokio::pin!(request);
            // 等待响应期间每 50ms 轮询一次取消标志，保证取消能及时生效。
            let response = loop {
                tokio::select! {
                    result = &mut request => {
                        break result
                            .map_err(|_| CommandError::new("DOWNLOAD_TIMEOUT", "下载源 20 秒内未返回响应，切换备用源"))?
                            .map_err(|error| CommandError::network(error.to_string()))?;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(50)) => {
                        if cancel.load(Ordering::Relaxed) {
                            return Err(CommandError::new("DOWNLOAD_CANCELLED", "下载已取消"));
                        }
                    }
                }
            };
            if let Some(ref span) = span { span.http_request("GET", &url, Some(response.status().as_u16())); }
            let suggested_filename = filename(&response).or(fallback_name);
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_string();
            let bytes =
                parse_bytes_with_progress(response, code, provider, cancel, on_progress).await?;
            // 个别镜像会把文件字节包装成 JSON 数组（`data` 字段）返回，这里还原为二进制。
            let bytes = if content_type.contains("json") {
                serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|value| value.get("data").and_then(Value::as_array).cloned())
                    .map(|data| {
                        data.iter()
                            .filter_map(Value::as_u64)
                            .map(|value| value as u8)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or(bytes)
            } else {
                bytes
            };
            Ok(ProviderBytes { bytes, suggested_filename, source: provider.into() })
        }
        .await;
        finish_span(span, result)
    }

    /// 下载单个难度的 `.osu` 文件；Catboy 可能以 JSON 数组形式返回内容。
    pub async fn catboy_osu(&self, id: u64) -> CommandResult<ProviderBytes> {
        self.bytes_or_json_get(
            &format!("{CATBOY_BASE_URL}/osu/{id}"),
            "CATBOY_OSU_DOWNLOAD_FAILED",
            "catboy",
            format!("{id}.osu"),
        )
        .await
    }

    /// 从 osu! 官方 `/osu/{id}` 端点获取原始 `.osu` 文件，该端点无需访问令牌。
    pub async fn official_osu(&self, id: u64) -> CommandResult<ProviderBytes> {
        self.bytes_get(
            &format!("{OSU_METADATA_URL}/{id}"),
            "OSU_DOWNLOAD_FAILED",
            "osu!",
        )
        .await
    }

    /// Nerinyan 没有独立的 `.osu` 端点：先查元数据取得所属谱面集与文件名，
    /// 再下载整个 `.osz` 并从压缩包中抽取目标 `.osu`。
    pub async fn nerinyan_osu(&self, id: u64) -> CommandResult<ProviderBytes> {
        let metadata = self.nerinyan_beatmap(id).await?;
        let set_id = metadata
            .get("beatmapset_id")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                CommandError::new("INVALID_DATA", "Nerinyan 返回数据缺少 beatmapset_id")
            })?;
        let file_name = metadata
            .get("osu_file")
            .and_then(Value::as_str)
            .map(str::to_string);
        let archive = self.nerinyan_osz(set_id).await?;
        let mut zip = zip::ZipArchive::new(Cursor::new(archive.bytes))
            .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
        if zip.len() > MAX_METADATA_ARCHIVE_ENTRIES {
            return Err(CommandError::new(
                "INVALID_ARCHIVE",
                "压缩包条目数量超出限制",
            ));
        }
        // 元数据缺少文件名时，退回压缩包内第一个 `.osu` 文件。
        let index = file_name
            .as_deref()
            .and_then(|name| zip.index_for_name(name))
            .or_else(|| {
                (0..zip.len()).find(|index| {
                    zip.by_index(*index)
                        .map(|file| file.name().to_ascii_lowercase().ends_with(".osu"))
                        .unwrap_or(false)
                })
            })
            .ok_or_else(|| {
                CommandError::new(
                    "BEATMAP_FILE_NOT_FOUND",
                    "Nerinyan 压缩包中没有找到 .osu 文件",
                )
            })?;
        let mut file = zip
            .by_index(index)
            .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
        // 声明的 size 可能小于实际数据流：按 16 MiB 限额实际读取并复核。
        let bytes = read_limited(&mut file, MAX_OSU_FILE_BYTES)
            .map_err(|error| CommandError::new("BEATMAP_READ_FAILED", error.to_string()))?;
        if bytes.len() as u64 > MAX_OSU_FILE_BYTES {
            return Err(CommandError::new(
                "BEATMAP_READ_FAILED",
                ".osu 文件超过 16 MB 读取限制",
            ));
        }
        Ok(ProviderBytes {
            bytes,
            suggested_filename: file_name,
            source: "nerinyan".into(),
        })
    }

    /// 并发探测各镜像健康端点，返回含官方条目的能力矩阵。
    /// osu.direct 与 Hinai 没有专用健康端点，分别借用其搜索接口与文档页判断可达性。
    pub async fn statuses(&self) -> Vec<ProviderStatus> {
        let sayobot_health = "https://api.sayobot.cn/beatmaplist?L=1&O=0&T=1";
        let osudirect_health = format!("{OSU_DIRECT_BASE_URL}/api/search?q=freedom");
        let nekoha_health = format!("{NEKOHA_BASE_URL}/api/stats");
        let catboy_health = format!("{CATBOY_BASE_URL}/health");
        let nerinyan_health = format!("{NERINYAN_BASE_URL}/health");
        let hinai_health = format!("{HINAI_BASE_URL}/docs/beatmap-download");
        let (sayobot, osudirect, nekoha, catboy, nerinyan, hinai) = tokio::join!(
            self.health("sayobot", sayobot_health),
            self.health("osudirect", &osudirect_health),
            self.health("nekoha", &nekoha_health),
            self.health("catboy", &catboy_health),
            self.health("nerinyan", &nerinyan_health),
            self.health("hinai", &hinai_health),
        );
        // 探测失败也保留条目（标记离线并带原因），与成功条目共用 `describe` 的能力矩阵。
        let resolve = |id: &str, probe: CommandResult<ProviderStatus>| {
            probe.unwrap_or_else(|error| {
                offline_status(id, error.retry_after_seconds, error.message)
            })
        };
        // 官方条目不做网络探测，作为搜索与信息基准始终展示为在线。
        vec![
            ProviderStatus {
                id: "official".into(),
                label: "osu! 官方".into(),
                online: true,
                supports_search: true,
                supports_metadata: true,
                supports_osu_download: false,
                supports_osz_download: false,
                retry_after_seconds: None,
                message: Some("官方筛选与信息基准".into()),
            },
            resolve("sayobot", sayobot),
            resolve("osudirect", osudirect),
            resolve("nekoha", nekoha),
            resolve("catboy", catboy),
            resolve("nerinyan", nerinyan),
            resolve("hinai", hinai),
        ]
    }

    /// 探测单个镜像的健康端点，并按镜像 ID 填充其能力标志。
    async fn health(&self, id: &str, url: &str) -> CommandResult<ProviderStatus> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|error| CommandError::network(error.to_string()))?;
        let retry_after = retry_after(&response);
        if response.status().is_success() {
            let (label, search, metadata, osu, osz) = describe(id);
            Ok(ProviderStatus {
                id: id.into(),
                label: label.into(),
                online: true,
                supports_search: search,
                supports_metadata: metadata,
                supports_osu_download: osu,
                supports_osz_download: osz,
                retry_after_seconds: retry_after,
                message: None,
            })
        } else {
            Err(status_error(
                &response,
                "PROVIDER_UNAVAILABLE",
                id,
                retry_after,
            ))
        }
    }

    async fn json_get(&self, url: &str, code: &str) -> CommandResult<Value> {
        let span =
            global().map(|logger| logger.operation("beatmap.provider", format!("json_get:{code}")));
        let response = self
            .client
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|error| CommandError::from_error("NETWORK_ERROR", error));
        let result = match response {
            Ok(response) => parse_json(response, code).await,
            Err(error) => Err(error),
        };
        finish_span(span, result)
    }

    async fn bytes_get(&self, url: &str, code: &str, source: &str) -> CommandResult<ProviderBytes> {
        let span = global()
            .map(|logger| logger.operation("beatmap.provider", format!("bytes_get:{code}")));
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|error| CommandError::from_error("NETWORK_ERROR", error));
        let result = match response {
            Ok(response) => {
                let suggested_filename = filename(&response);
                parse_bytes(response, code)
                    .await
                    .map(|bytes| ProviderBytes {
                        bytes,
                        suggested_filename,
                        source: source.into(),
                    })
            }
            Err(error) => Err(error),
        };
        finish_span(span, result)
    }

    /// 下载字节内容，兼容镜像以 JSON 数组（`data` 字段）承载文件字节的形态。
    async fn bytes_or_json_get(
        &self,
        url: &str,
        code: &str,
        source: &str,
        fallback_name: String,
    ) -> CommandResult<ProviderBytes> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|error| CommandError::network(error.to_string()))?;
        let suggested_filename = filename(&response).or(Some(fallback_name));
        let status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if !status.is_success() {
            return Err(status_error(
                &response,
                code,
                source,
                retry_after(&response),
            ));
        }
        // 该入口只承载单难度 .osu（可能包成 JSON 数组），按 16 MiB 上限受限读取。
        let bytes = bounded_body(response, code, source, MAX_OSU_FILE_BYTES).await?;
        if content_type.contains("json")
            && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
            && let Some(data) = value.get("data").and_then(Value::as_array)
        {
            let bytes = data
                .iter()
                .filter_map(Value::as_u64)
                .map(|v| v as u8)
                .collect::<Vec<_>>();
            return Ok(ProviderBytes {
                bytes,
                suggested_filename,
                source: source.into(),
            });
        }
        Ok(ProviderBytes {
            bytes,
            suggested_filename,
            source: source.into(),
        })
    }
}

async fn parse_json<T: serde::de::DeserializeOwned>(
    response: Response,
    code: &str,
) -> CommandResult<T> {
    if !response.status().is_success() {
        return Err(status_error(
            &response,
            code,
            "provider",
            retry_after(&response),
        ));
    }
    response
        .json()
        .await
        .map_err(|error| CommandError::new("INVALID_DATA", error.to_string()))
}

async fn parse_bytes(response: Response, code: &str) -> CommandResult<Vec<u8>> {
    bounded_body(response, code, "provider", MAX_DOWNLOAD_BYTES).await
}

/// 流式读取响应体并施加体积上限：`Content-Length` 预检 + 实际累计字节
/// 双重校验，防止异常镜像把内存撑爆。所有非流式镜像读取（官方 .osu、
/// Nerinyan 整包、单难度 JSON）共用该入口。
async fn bounded_body(
    response: Response,
    code: &str,
    source: &str,
    limit: u64,
) -> CommandResult<Vec<u8>> {
    if !response.status().is_success() {
        return Err(status_error(
            &response,
            code,
            source,
            retry_after(&response),
        ));
    }
    if response.content_length().is_some_and(|size| size > limit) {
        return Err(CommandError::new(
            "DOWNLOAD_TOO_LARGE",
            format!("响应体积超过 {limit} 字节限制"),
        ));
    }
    let mut response = response;
    let mut bytes = Vec::new();
    loop {
        let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| CommandError::network(error.to_string()))?
        else {
            break;
        };
        if bytes.len() as u64 + chunk.len() as u64 > limit {
            return Err(CommandError::new(
                "DOWNLOAD_TOO_LARGE",
                format!("响应体积超过 {limit} 字节限制"),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// 流式读取响应体：边下边回调进度，单包以 [`MAX_DOWNLOAD_BYTES`] 为限
/// （`Content-Length` 与累计字节数双重校验），并响应取消与传输看门狗。
async fn parse_bytes_with_progress<F>(
    mut response: Response,
    code: &str,
    source: &str,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> CommandResult<Vec<u8>>
where
    F: FnMut(u64, Option<u64>),
{
    if !response.status().is_success() {
        return Err(status_error(
            &response,
            code,
            source,
            retry_after(&response),
        ));
    }
    let total = response.content_length();
    if total.is_some_and(|size| size > MAX_DOWNLOAD_BYTES) {
        return Err(CommandError::new(
            "DOWNLOAD_TOO_LARGE",
            "曲包超过 256 MiB 下载限制",
        ));
    }
    let mut bytes = Vec::with_capacity(total.unwrap_or(0).min(8 * 1024 * 1024) as usize);
    let started = tokio::time::Instant::now();
    let mut watchdog = TransferWatchdog::default();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(CommandError::new("DOWNLOAD_CANCELLED", "下载已取消"));
        }
        watchdog.check(started.elapsed(), bytes.len() as u64)?;
        let chunk = tokio::select! {
            result = response.chunk() => {
                result.map_err(|error| CommandError::network(error.to_string()))?
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                continue;
            }
        };
        let Some(chunk) = chunk else { break };
        if bytes.len() as u64 + chunk.len() as u64 > MAX_DOWNLOAD_BYTES {
            return Err(CommandError::new(
                "DOWNLOAD_TOO_LARGE",
                "曲包超过 256 MiB 下载限制",
            ));
        }
        bytes.extend_from_slice(&chunk);
        on_progress(bytes.len() as u64, total);
    }
    Ok(bytes)
}

/// 传输看门狗：连续 15 秒无新数据判为停滞；任意 20 秒窗口内不足 32 KiB 判为过慢。
/// 两种情况都中止当前镜像，由上层切换备用源。
#[derive(Default)]
struct TransferWatchdog {
    last_bytes: u64,
    last_data_at: Duration,
    window_at: Duration,
    window_bytes: u64,
}

impl TransferWatchdog {
    fn check(&mut self, elapsed: Duration, bytes: u64) -> CommandResult<()> {
        if bytes > self.last_bytes {
            self.last_data_at = elapsed;
            self.last_bytes = bytes;
        }
        if elapsed.saturating_sub(self.last_data_at) >= Duration::from_secs(15) {
            return Err(CommandError::new(
                "DOWNLOAD_STALLED",
                "下载源连续 15 秒未传输数据，切换备用源",
            ));
        }
        if elapsed.saturating_sub(self.window_at) >= Duration::from_secs(20) {
            if bytes.saturating_sub(self.window_bytes) < 32 * 1024 {
                return Err(CommandError::new(
                    "DOWNLOAD_TOO_SLOW",
                    "下载源连续 20 秒传输不足 32 KiB，切换备用源",
                ));
            }
            self.window_at = elapsed;
            self.window_bytes = bytes;
        }
        Ok(())
    }
}

/// 解析限速响应的 `Retry-After` 头（单位秒），可能不存在或无法解析。
fn retry_after(response: &Response) -> Option<u64> {
    response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
}

/// 镜像的静态描述：`(展示名, 支持搜索, 支持元数据, 支持单难度 .osu, 支持 .osz 下载)`。
/// 在线/离线条目共用这一份能力矩阵，避免两份手写清单随镜像增减而漂移。
/// 能力标志描述的是 OPP 实际接入了哪些接口，而非镜像站理论上提供的能力。
fn describe(id: &str) -> (&'static str, bool, bool, bool, bool) {
    match id {
        "sayobot" => ("小夜（Sayobot）", true, true, false, true),
        "osudirect" => ("osu.direct", false, false, false, true),
        "nekoha" => ("Nekoha Mirror", false, false, false, true),
        "catboy" => ("Catboy", false, true, true, true),
        "nerinyan" => ("Nerinyan", true, true, false, true),
        "hinai" => ("Hinai Mirror", false, false, false, true),
        _ => ("未知镜像", false, false, false, false),
    }
}

/// 健康探测失败时的离线条目：沿用 `describe` 的能力矩阵，带上失败原因与重试提示。
fn offline_status(id: &str, retry_after_seconds: Option<u64>, message: String) -> ProviderStatus {
    let (label, search, metadata, osu, osz) = describe(id);
    ProviderStatus {
        id: id.into(),
        label: label.into(),
        online: false,
        supports_search: search,
        supports_metadata: metadata,
        supports_osu_download: osu,
        supports_osz_download: osz,
        retry_after_seconds,
        message: Some(message),
    }
}

/// 统一 HTTP 状态到错误码的映射：429 归为 `RATE_LIMITED`，5xx 归为 `SERVER_ERROR`，
/// 其余沿用调用方给定的错误码；`Retry-After` 一并透传给前端。
fn status_error(
    response: &Response,
    code: &str,
    source: &str,
    retry_after: Option<u64>,
) -> CommandError {
    let status = response.status();
    let message = format!("{source} 请求失败（{status}）");
    if status == StatusCode::TOO_MANY_REQUESTS {
        CommandError::new("RATE_LIMITED", message).retry_after(retry_after)
    } else if status.is_server_error() {
        CommandError::new("SERVER_ERROR", message).retry_after(retry_after)
    } else {
        CommandError::new(code, message).retry_after(retry_after)
    }
}

/// 从 `Content-Disposition` 头提取镜像建议的文件名（可能缺失）。
fn filename(response: &Response) -> Option<String> {
    response
        .headers()
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(content_disposition_filename)
}

/// 优先采用 RFC 5987 扩展的 `filename*`（UTF-8 百分号编码），否则回退普通 `filename`；
/// 百分号序列非法时保留原文，避免把可用的文件名误判为空。
fn content_disposition_filename(value: &str) -> Option<String> {
    let mut regular = None;
    let mut encoded = None;

    for part in value.split(';') {
        let Some((key, raw_value)) = part.trim().split_once('=') else {
            continue;
        };
        let raw_value = raw_value.trim().trim_matches('"');
        if key.eq_ignore_ascii_case("filename*") {
            let payload = raw_value
                .split_once("''")
                .map(|(_, payload)| payload)
                .unwrap_or(raw_value);
            encoded = percent_decode_utf8(payload);
        } else if key.eq_ignore_ascii_case("filename") {
            regular = percent_decode_utf8(raw_value).or_else(|| Some(raw_value.to_string()));
        }
    }

    encoded.or(regular).filter(|name| !name.trim().is_empty())
}

/// 手工解码 `%XX` 序列；解码结果不是合法 UTF-8 时返回 `None`。
fn percent_decode_utf8(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16)?;
            let low = (bytes[index + 2] as char).to_digit(16)?;
            decoded.push(((high << 4) | low) as u8);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

// `Content-Disposition` 文件名解析的回归测试。
#[cfg(test)]
mod content_disposition_tests {
    use super::content_disposition_filename;

    #[test]
    fn decodes_percent_encoded_regular_filename() {
        assert_eq!(
            content_disposition_filename(
                r#"attachment; filename="2069950%20Vivid%20Lila%20feat%20KANA.osz""#
            ),
            Some("2069950 Vivid Lila feat KANA.osz".to_string())
        );
    }

    #[test]
    fn prefers_utf8_extended_filename() {
        assert_eq!(
            content_disposition_filename(
                r#"attachment; filename="fallback.osz"; filename*=UTF-8''%E6%B5%8B%E8%AF%95%20%E8%B0%B1%E9%9D%A2.osz"#
            ),
            Some("测试 谱面.osz".to_string())
        );
    }

    #[test]
    fn keeps_a_malformed_regular_filename_usable() {
        assert_eq!(
            content_disposition_filename(r#"attachment; filename="100%broken.osz""#),
            Some("100%broken.osz".to_string())
        );
    }
}

// 传输看门狗停滞/低速阈值的行为测试。
#[cfg(test)]
mod transfer_tests {
    use super::*;

    #[test]
    fn a_stalled_source_times_out_after_15_seconds_without_data() {
        let mut watch = TransferWatchdog::default();
        watch.check(Duration::from_secs(1), 100_000).unwrap();
        watch.check(Duration::from_secs(15), 100_000).unwrap();
        assert_eq!(
            watch
                .check(Duration::from_secs(16), 100_000)
                .unwrap_err()
                .code,
            "DOWNLOAD_STALLED"
        );
    }

    #[test]
    fn trickling_bytes_cannot_keep_a_source_alive_indefinitely() {
        let mut watch = TransferWatchdog::default();
        for seconds in 1..20 {
            watch
                .check(Duration::from_secs(seconds), seconds * 100)
                .unwrap();
        }
        assert_eq!(
            watch.check(Duration::from_secs(20), 2000).unwrap_err().code,
            "DOWNLOAD_TOO_SLOW"
        );
    }

    #[test]
    fn healthy_transfers_reset_the_rate_window() {
        let mut watch = TransferWatchdog::default();
        for seconds in 1..100 {
            watch
                .check(Duration::from_secs(seconds), seconds * 100_000)
                .unwrap();
        }
    }
}
