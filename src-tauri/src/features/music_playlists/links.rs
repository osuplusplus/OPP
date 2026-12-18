use reqwest::{Url, header::LOCATION, redirect::Policy};

use crate::error::{CommandError, CommandResult};
use crate::infrastructure::logging::LogSpan;

use super::http;

#[derive(Debug, PartialEq)]
pub(super) enum PlaylistSource {
    Netease(String),
    Qq(String),
    Apple { storefront: String, id: String },
    Short(ShortPlatform, Url),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShortPlatform {
    Netease,
    Qq,
}

impl ShortPlatform {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Netease => "网易云音乐",
            Self::Qq => "QQ 音乐",
        }
    }
}

const NETEASE_HOSTS: &[&str] = &["music.163.com", "y.music.163.com", "m.music.163.com"];
const QQ_HOSTS: &[&str] = &["y.qq.com", "i.y.qq.com", "i2.y.qq.com"];
const QQ_SHORT_HOSTS: &[&str] = &["c.y.qq.com", "c6.y.qq.com"];
pub(super) const APPLE_HOST: &str = "music.apple.com";

pub(super) fn trusted_web_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
}

fn digits(id: &str) -> bool {
    (4..=20).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_digit())
}

fn id_in_path(path: &str, prefix: &str) -> Option<String> {
    let id = path.trim_end_matches('/').strip_prefix(prefix)?;
    let id = id.strip_suffix(".html").unwrap_or(id);
    digits(id).then(|| id.to_owned())
}

fn query_id(url: &Url, key: &str) -> Option<String> {
    let mut values = url.query_pairs().filter(|(name, _)| name == key);
    let (_, id) = values.next()?;
    (digits(&id) && values.next().is_none()).then(|| id.into_owned())
}

fn netease_id(url: &Url) -> Option<String> {
    let route = match (url.path(), url.fragment()) {
        ("/", Some(fragment)) if fragment.starts_with("/playlist") => url.join(fragment).ok()?,
        _ => url.clone(),
    };
    let path = route.path().trim_end_matches('/');
    if matches!(path, "/playlist" | "/m/playlist") {
        return query_id(&route, "id");
    }
    id_in_path(path, "/playlist/").or_else(|| id_in_path(path, "/m/playlist/"))
}

fn qq_id(url: &Url) -> Option<String> {
    let path = url.path();
    if matches!(
        path,
        "/n2/m/share/details/taoge.html" | "/n/m/detail/taoge/index.html"
    ) {
        return query_id(url, "id");
    }
    if path == "/musicmac/v6/playlist/detail.html" {
        return query_id(url, "id").or_else(|| query_id(url, "disstid"));
    }
    [
        "/n/ryqq/playlist/",
        "/n/ryqq_v2/playlist/",
        "/n/yqq/playlist/",
        "/a/playlist/",
    ]
    .into_iter()
    .find_map(|prefix| id_in_path(path, prefix))
}

pub(super) fn apple_id(url: &Url) -> Option<(&str, &str)> {
    let mut segments = url.path().trim_matches('/').split('/');
    let storefront = segments.next()?;
    if storefront.len() != 2 || !storefront.bytes().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    if segments.next()? != "playlist" {
        return None;
    }
    let first = segments.next()?;
    let id = segments.next().unwrap_or(first);
    let key = id.strip_prefix("pl.")?;
    if segments.next().is_some()
        || !(4..=100).contains(&key.len())
        || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return None;
    }
    Some((storefront, id))
}

fn classify(url: &Url) -> CommandResult<PlaylistSource> {
    if !trusted_web_url(url) {
        return Err(CommandError::new(
            "PLAYLIST_UNTRUSTED_LINK",
            "请使用平台的公开网页歌单链接",
        ));
    }
    let host = url.host_str().unwrap_or_default();
    let source = if NETEASE_HOSTS.contains(&host) {
        netease_id(url).map(PlaylistSource::Netease)
    } else if QQ_HOSTS.contains(&host) {
        qq_id(url).map(PlaylistSource::Qq)
    } else if host == APPLE_HOST {
        apple_id(url).map(|(storefront, id)| PlaylistSource::Apple {
            storefront: storefront.to_owned(),
            id: id.to_owned(),
        })
    } else if host == "163cn.tv" {
        let token = url.path().trim_matches('/');
        (!token.is_empty() && token.len() <= 80 && token.bytes().all(|c| c.is_ascii_alphanumeric()))
            .then(|| PlaylistSource::Short(ShortPlatform::Netease, url.clone()))
    } else if QQ_SHORT_HOSTS.contains(&host) {
        (url.path() == "/base/fcgi-bin/u" && !url.query().unwrap_or_default().is_empty())
            .then(|| PlaylistSource::Short(ShortPlatform::Qq, url.clone()))
    } else {
        return Err(CommandError::new(
            "PLAYLIST_SOURCE_UNSUPPORTED",
            "暂时无法读取该来源的歌单。请使用网易云音乐、QQ 音乐或 Apple Music 的公开歌单，或粘贴曲目列表。",
        ));
    };
    source.ok_or_else(|| {
        CommandError::new(
            "PLAYLIST_INVALID_LINK",
            "链接里没有有效的歌单编号，请复制公开歌单的分享链接",
        )
    })
}

pub(super) fn parse(link: &str) -> CommandResult<PlaylistSource> {
    let url = (link.len() <= 8192)
        .then(|| Url::parse(link.trim()).ok())
        .flatten()
        .ok_or_else(|| {
            CommandError::new(
                "PLAYLIST_INVALID_LINK",
                "歌单链接无效，请重新复制公开歌单的分享链接",
            )
        })?;
    classify(&url)
}

fn unresolved(platform: ShortPlatform) -> CommandError {
    CommandError::new(
        "PLAYLIST_SHARE_UNRESOLVED",
        format!(
            "无法展开{}歌单分享链接。链接可能已失效，请复制浏览器地址栏中的完整歌单链接。",
            platform.label()
        ),
    )
}

fn resolve_destination(platform: ShortPlatform, url: &Url) -> CommandResult<PlaylistSource> {
    match (platform, classify(url)) {
        (ShortPlatform::Netease, Ok(source @ PlaylistSource::Netease(_)))
        | (ShortPlatform::Qq, Ok(source @ PlaylistSource::Qq(_))) => Ok(source),
        (_, Ok(source @ PlaylistSource::Short(next, _))) if next == platform => Ok(source),
        _ => Err(unresolved(platform)),
    }
}

pub(super) async fn expand(
    platform: ShortPlatform,
    mut url: Url,
    span: Option<&LogSpan>,
) -> CommandResult<PlaylistSource> {
    let client = http::client(Policy::none())?;
    for _ in 0..4 {
        url.set_scheme("https").map_err(|_| unresolved(platform))?;
        url.set_fragment(None);
        let label = platform.label();
        let endpoint = &url[..url::Position::BeforePath];
        let response = http::send(client.get(url.clone()), label, endpoint, span).await?;
        if !response.status().is_redirection() {
            if response.status() != reqwest::StatusCode::NOT_FOUND {
                http::check_status(label, response.status())?;
            }
            return Err(unresolved(platform));
        }
        let next = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|location| url.join(location).ok())
            .ok_or_else(|| unresolved(platform))?;
        match resolve_destination(platform, &next)? {
            PlaylistSource::Short(_, next) => url = next,
            source => return Ok(source),
        }
    }
    Err(unresolved(platform))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_netease_legacy_paths_and_mobile_routes() {
        for url in [
            "https://music.163.com/playlist?id=8671635818",
            "https://music.163.com/#/playlist?id=8671635818",
            "https://music.163.com/playlist/8671635818",
            "https://y.music.163.com/m/playlist?id=8671635818&userid=1",
        ] {
            assert_eq!(
                parse(url).unwrap(),
                PlaylistSource::Netease("8671635818".into())
            );
        }
    }

    #[test]
    fn recognizes_qq_web_and_app_links() {
        for url in [
            "https://y.qq.com/n/ryqq/playlist/3805603854",
            "https://y.qq.com/n/ryqq_v2/playlist/3805603854",
            "https://y.qq.com/n/yqq/playlist/3805603854.html",
            "https://i2.y.qq.com/a/playlist/3805603854",
            "https://i.y.qq.com/n2/m/share/details/taoge.html?channelId=10036163&id=3805603854",
        ] {
            assert_eq!(parse(url).unwrap(), PlaylistSource::Qq("3805603854".into()));
        }
    }

    #[test]
    fn recognizes_apple_storefront_and_user_playlist_id() {
        assert_eq!(
            parse("https://music.apple.com/us/playlist/babys-first-miku/pl.u-2aoq8ZzHGl3AYpy?l=en")
                .unwrap(),
            PlaylistSource::Apple {
                storefront: "us".into(),
                id: "pl.u-2aoq8ZzHGl3AYpy".into()
            }
        );
    }

    #[test]
    fn rejects_wrong_resources_and_untrusted_hosts_before_network() {
        for url in [
            "https://music.163.com/song?id=8671635818",
            "https://music.163.com/playlist?id=8671635818&id=123456",
            "https://y.qq.com/n/ryqq/songDetail/3805603854",
            "https://y.qq.com.evil.example/n/ryqq/playlist/3805603854",
            "https://someone@music.apple.com/cn/playlist/pl.u-2aoq8ZzHGl3AYpy",
            "https://music.apple.com:8080/cn/playlist/pl.u-2aoq8ZzHGl3AYpy",
            "http://127.0.0.1/playlist/3805603854",
        ] {
            assert!(parse(url).is_err(), "{url}");
        }
    }

    #[test]
    fn only_expands_official_redirect_targets_for_the_same_platform() {
        let url = "https://i.y.qq.com/n2/m/share/details/taoge.html?id=7217790312";
        assert_eq!(
            resolve_destination(ShortPlatform::Qq, &Url::parse(url).unwrap()).unwrap(),
            PlaylistSource::Qq("7217790312".into()),
        );
        for destination in [
            "https://127.0.0.1/playlist/7217790312",
            "https://evil.example/n2/m/share/details/taoge.html?id=7217790312",
            "https://music.163.com/playlist?id=7217790312",
            "https://y.qq.com/n/ryqq/songDetail/7217790312",
        ] {
            assert!(
                resolve_destination(ShortPlatform::Qq, &Url::parse(destination).unwrap()).is_err()
            );
        }
    }
}
