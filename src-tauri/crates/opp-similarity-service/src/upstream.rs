use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::http::StatusCode;
use reqwest::{Client, Response, Url};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

use crate::{ApiError, Ruleset};

const BASE: &str = "https://osu.ppy.sh";
const MAX_BEATMAP_BYTES: usize = 1024 * 1024;
const DOWNLOAD_WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Deserialize)]
pub struct Player {
    pub id: u64,
    pub username: String,
}

#[derive(Clone, Deserialize)]
pub struct Score {
    pub beatmap_id: Option<u64>,
    pub beatmap: Option<ScoreBeatmap>,
    #[serde(default)]
    pub mods: Vec<Value>,
}

#[derive(Clone, Deserialize)]
pub struct ScoreBeatmap {
    pub id: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
}

struct Token {
    value: String,
    valid_until: Instant,
}

struct CachedMap {
    id: u64,
    stored_at: Instant,
    bytes: Arc<[u8]>,
}

struct CachedScores {
    username: String,
    ruleset: Ruleset,
    stored_at: Instant,
    player: Player,
    scores: Arc<[Score]>,
}

pub struct Upstream {
    client: Client,
    client_id: u64,
    secret: String,
    token: AsyncMutex<Option<Token>>,
    downloads: Semaphore,
    starts: Mutex<VecDeque<Instant>>,
    maps: Mutex<VecDeque<CachedMap>>,
    scores: Mutex<VecDeque<CachedScores>>,
}

impl Upstream {
    pub fn new(client_id: String, secret: String) -> Result<Self, Box<dyn std::error::Error>> {
        if secret.is_empty() {
            return Err("osu! credentials are empty".into());
        }
        Ok(Self {
            client: Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .user_agent("OPP PackHub Similarity/1.0")
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(6))
                .build()?,
            client_id: client_id.parse()?,
            secret,
            token: AsyncMutex::new(None),
            downloads: Semaphore::new(1),
            starts: Mutex::new(VecDeque::new()),
            maps: Mutex::new(VecDeque::new()),
            scores: Mutex::new(VecDeque::new()),
        })
    }

    async fn access_token(&self) -> Result<String, ApiError> {
        let mut current = self.token.lock().await;
        if let Some(token) = current
            .as_ref()
            .filter(|token| token.valid_until > Instant::now())
        {
            return Ok(token.value.clone());
        }
        let response = self
            .client
            .post(format!("{BASE}/oauth/token"))
            .json(&serde_json::json!({
                "client_id": self.client_id, "client_secret": self.secret,
                "grant_type": "client_credentials", "scope": "public"
            }))
            .send()
            .await
            .map_err(|_| upstream_error())?;
        let token: TokenResponse = read_json(response).await?;
        let value = token.access_token;
        *current = Some(Token {
            value: value.clone(),
            valid_until: Instant::now() + Duration::from_secs(token.expires_in.saturating_sub(30)),
        });
        Ok(value)
    }

    async fn get(&self, url: Url) -> Result<Response, ApiError> {
        let token = self.access_token().await?;
        let response = self
            .client
            .get(url.clone())
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|_| upstream_error())?;
        if response.status() != StatusCode::UNAUTHORIZED {
            return Ok(response);
        }
        {
            let mut current = self.token.lock().await;
            if current
                .as_ref()
                .is_some_and(|current| current.value == token)
            {
                *current = None;
            }
        }
        let token = self.access_token().await?;
        self.client
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| upstream_error())
    }

    pub async fn best_scores(
        &self,
        name: &str,
        ruleset: Ruleset,
    ) -> Result<(Player, Arc<[Score]>), ApiError> {
        let username = name.to_lowercase();
        if let Some(entry) = self
            .scores
            .lock()
            .map_err(|_| ApiError::runtime())?
            .iter()
            .find(|entry| {
                entry.username == username
                    && entry.ruleset == ruleset
                    && entry.stored_at.elapsed() < Duration::from_secs(300)
            })
        {
            return Ok((entry.player.clone(), entry.scores.clone()));
        }
        let mut user_url = Url::parse(BASE).expect("official base URL");
        user_url.path_segments_mut().expect("HTTPS URL").extend([
            "api",
            "v2",
            "users",
            &format!("@{name}"),
            ruleset.name(),
        ]);
        let response = self.get(user_url).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "USER_NOT_FOUND",
                "osu! player not found",
            ));
        }
        let player: Player = read_json(response).await?;
        let mut bp_url = Url::parse(&format!("{BASE}/api/v2/users/{}/scores/best", player.id))
            .expect("official BP URL");
        bp_url
            .query_pairs_mut()
            .append_pair("mode", ruleset.name())
            .append_pair("limit", "100")
            .append_pair("legacy_only", "0");
        let result: Vec<Score> = read_json(self.get(bp_url).await?).await?;
        let scores: Arc<[Score]> = result.into_iter().take(100).collect();
        let mut cache = self.scores.lock().map_err(|_| ApiError::runtime())?;
        cache.retain(|entry| entry.username != username || entry.ruleset != ruleset);
        if cache.len() == 32 {
            cache.pop_front();
        }
        cache.push_back(CachedScores {
            username,
            ruleset,
            stored_at: Instant::now(),
            player: player.clone(),
            scores: scores.clone(),
        });
        Ok((player, scores))
    }

    pub async fn beatmap(&self, id: u64) -> Result<Arc<[u8]>, ApiError> {
        if let Some(bytes) = self
            .maps
            .lock()
            .map_err(|_| ApiError::runtime())?
            .iter()
            .find(|entry| entry.id == id && entry.stored_at.elapsed() < Duration::from_secs(3600))
            .map(|entry| entry.bytes.clone())
        {
            return Ok(bytes);
        }
        let _download = self.downloads.try_acquire().map_err(|_| download_busy(2))?;
        {
            let mut starts = self.starts.lock().map_err(|_| ApiError::runtime())?;
            starts.retain(|time| time.elapsed() < DOWNLOAD_WINDOW);
            if starts.len() >= 4 {
                return Err(download_busy(
                    DOWNLOAD_WINDOW
                        .saturating_sub(starts[0].elapsed())
                        .as_secs()
                        + 1,
                ));
            }
            starts.push_back(Instant::now());
        }
        let mut response = self
            .client
            .get(format!("{BASE}/osu/{id}"))
            .send()
            .await
            .map_err(|_| upstream_error())?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "BEATMAP_NOT_FOUND",
                "osu! beatmap not found",
            ));
        }
        if !response.status().is_success() {
            return Err(response_error(&response));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_BEATMAP_BYTES as u64)
        {
            return Err(ApiError::unsupported());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| upstream_error())? {
            if bytes.len() + chunk.len() > MAX_BEATMAP_BYTES {
                return Err(ApiError::unsupported());
            }
            bytes.extend_from_slice(&chunk);
        }
        if !bytes.starts_with(b"osu file format v") {
            return Err(ApiError::unsupported());
        }
        let bytes: Arc<[u8]> = bytes.into();
        let mut maps = self.maps.lock().map_err(|_| ApiError::runtime())?;
        maps.retain(|entry| entry.id != id);
        if maps.len() == 16 {
            maps.pop_front();
        }
        maps.push_back(CachedMap {
            id,
            stored_at: Instant::now(),
            bytes: bytes.clone(),
        });
        Ok(bytes)
    }
}

async fn read_json<T: DeserializeOwned>(mut response: Response) -> Result<T, ApiError> {
    if !response.status().is_success() {
        return Err(response_error(&response));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| upstream_error())? {
        if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
            return Err(upstream_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| upstream_error())
}

fn response_error(response: &Response) -> ApiError {
    let retry = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok());
    ApiError::unavailable(
        "OSU_UPSTREAM_UNAVAILABLE",
        "osu! upstream is temporarily unavailable",
        retry.unwrap_or(5).clamp(1, 120),
    )
}

fn upstream_error() -> ApiError {
    ApiError::unavailable(
        "OSU_UPSTREAM_UNAVAILABLE",
        "osu! upstream is temporarily unavailable",
        5,
    )
}

fn download_busy(retry_after: u64) -> ApiError {
    ApiError::unavailable(
        "BEATMAP_DOWNLOAD_BUSY",
        "Online beatmap download budget is temporarily exhausted",
        retry_after,
    )
}
