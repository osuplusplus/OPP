use std::time::Duration;

use reqwest::{Client, Response, StatusCode, redirect::Policy};

use crate::error::{CommandError, CommandResult};
use crate::infrastructure::logging::LogSpan;

const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn client(redirect: Policy) -> CommandResult<Client> {
    Client::builder()
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(5))
        .redirect(redirect)
        .referer(false)
        .user_agent(concat!(
            "OPP/",
            env!("CARGO_PKG_VERSION"),
            " (playlist import)"
        ))
        .build()
        .map_err(|_| CommandError::network("无法初始化歌单网络请求"))
}

pub(super) fn timeout(label: &str) -> CommandError {
    CommandError::new(
        "PLAYLIST_TIMEOUT",
        format!("{label}歌单请求超时，请稍后重试"),
    )
}

pub(super) fn unavailable(label: &str) -> CommandError {
    CommandError::new(
        "PLAYLIST_UNAVAILABLE",
        format!(
            "{label}歌单不可访问，可能是私密歌单、需要登录、地区不可用或已删除。请使用公开歌单链接。"
        ),
    )
}

pub(super) fn invalid_response(label: &str) -> CommandError {
    CommandError::new(
        "PLAYLIST_INVALID_RESPONSE",
        format!("无法读取{label}返回的歌单数据，请稍后重试"),
    )
}

fn network_error(label: &str, error: reqwest::Error) -> CommandError {
    if error.is_timeout() {
        timeout(label)
    } else {
        CommandError::network(format!("无法连接{label}，请检查网络后重试"))
    }
}

pub(super) async fn send(
    request: reqwest::RequestBuilder,
    label: &str,
    endpoint: &str,
    span: Option<&LogSpan>,
) -> CommandResult<Response> {
    let result = request.send().await;
    if let Some(span) = span {
        span.http_request(
            "GET",
            endpoint,
            result.as_ref().ok().map(|r| r.status().as_u16()),
        );
    }
    result.map_err(|error| network_error(label, error))
}

pub(super) fn check_status(label: &str, status: StatusCode) -> CommandResult<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED
        | StatusCode::FORBIDDEN
        | StatusCode::NOT_FOUND
        | StatusCode::GONE => Err(unavailable(label)),
        StatusCode::TOO_MANY_REQUESTS => Err(CommandError::new(
            "PLAYLIST_RATE_LIMITED",
            format!("{label}请求过于频繁，请稍后重试"),
        )),
        _ => Err(CommandError::new(
            "PLAYLIST_SERVER_ERROR",
            format!("{label}返回 HTTP {status}，请稍后重试"),
        )),
    }
}

pub(super) async fn body(mut response: Response, label: &str) -> CommandResult<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| network_error(label, error))?
    {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(CommandError::new(
                "PLAYLIST_TOO_LARGE",
                format!("{label}歌单响应过大，请分成较小的公开歌单后导入"),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
