mod query;
mod upstream;

use std::{env, error::Error, future::Future, path::PathBuf, sync::Arc};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use osu_difficulty_runtime::{Dataset, ManiaDataset, ManiaGameMod};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Semaphore};

use crate::upstream::Upstream;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Ruleset {
    Osu,
    Mania,
}

impl Ruleset {
    fn name(self) -> &'static str {
        match self {
            Self::Osu => "osu",
            Self::Mania => "mania",
        }
    }
}

#[derive(Deserialize)]
struct BeatmapRequest {
    ruleset: Ruleset,
    beatmap_id: u64,
    limit: usize,
    target_mod: ManiaGameMod,
    candidate_mods: Vec<ManiaGameMod>,
}

#[derive(Deserialize)]
struct BpRequest {
    ruleset: Ruleset,
    username: String,
    limit: usize,
    seed_limit: usize,
    candidate_mods: Vec<ManiaGameMod>,
}

struct Worker {
    standard: Dataset,
    mania: ManiaDataset,
    version: String,
    upstream: Upstream,
    slots: Arc<Semaphore>,
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    retry_after: Option<u64>,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
            retry_after: None,
        }
    }

    fn unavailable(code: &'static str, message: &'static str, retry_after: u64) -> Self {
        Self {
            retry_after: Some(retry_after),
            ..Self::new(StatusCode::SERVICE_UNAVAILABLE, code, message)
        }
    }

    fn busy() -> Self {
        Self::unavailable("SIMILARITY_BUSY", "Similarity service is busy", 2)
    }
    fn runtime() -> Self {
        Self::unavailable("SIMILARITY_UNAVAILABLE", "Similarity query failed", 5)
    }
    fn invalid() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST",
            "Invalid similarity parameters",
        )
    }

    fn unsupported() -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "UNSUPPORTED_BEATMAP",
            "The beatmap cannot be analyzed in the requested mode",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (
            self.status,
            Json(json!({ "error": { "code": self.code, "message": self.message } })),
        )
            .into_response();
        if let Some(seconds) = self.retry_after {
            response.headers_mut().insert("retry-after", seconds.into());
        }
        response
    }
}

async fn run(
    worker: Arc<Worker>,
    work: impl Future<Output = Result<Value, ApiError>> + Send + 'static,
) -> Result<Json<Value>, ApiError> {
    let slot = worker
        .slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::busy())?;
    tokio::spawn(async move {
        let _slot = slot;
        work.await
    })
    .await
    .map_err(|_| ApiError::runtime())?
    .map(Json)
}

async fn beatmap(
    State(worker): State<Arc<Worker>>,
    Json(request): Json<BeatmapRequest>,
) -> Result<Json<Value>, ApiError> {
    if request.beatmap_id == 0
        || !(5..=50).contains(&request.limit)
        || request.candidate_mods.is_empty()
    {
        return Err(ApiError::invalid());
    }
    run(worker.clone(), worker.beatmap(request)).await
}

async fn bp(
    State(worker): State<Arc<Worker>>,
    Json(request): Json<BpRequest>,
) -> Result<Json<Value>, ApiError> {
    if request.username.trim().is_empty()
        || request.username.chars().count() > 32
        || request.username.chars().any(char::is_control)
        || !(5..=50).contains(&request.limit)
        || !(1..=20).contains(&request.seed_limit)
        || request.candidate_mods.is_empty()
    {
        return Err(ApiError::invalid());
    }
    run(worker.clone(), worker.bp(request)).await
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn Error>> {
    let standard = Dataset::open(PathBuf::from(
        env::var_os("OPP_STANDARD_INDEX").ok_or("OPP_STANDARD_INDEX is required")?,
    ))?;
    if !standard.info().supports_dynamic_weighting {
        return Err("standard dataset lacks dynamic weighting".into());
    }
    let mania = ManiaDataset::open(PathBuf::from(
        env::var_os("OPP_MANIA_INDEX").ok_or("OPP_MANIA_INDEX is required")?,
    ))?;
    if !mania.has_pattern_records() {
        return Err("Mania v4 MMA features are required".into());
    }
    let worker = Arc::new(Worker {
        standard,
        mania,
        version: env::var("OPP_DATASET_VERSION")?,
        upstream: Upstream::new(env::var("OSU_CLIENT_ID")?, env::var("OSU_CLIENT_SECRET")?)?,
        slots: Arc::new(Semaphore::new(2)),
    });
    let port = env::var("OPP_SIMILARITY_PORT")
        .unwrap_or_else(|_| "3010".into())
        .parse::<u16>()?;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    eprintln!("Similarity worker ready on {}", listener.local_addr()?);
    let app = Router::new()
        .route(
            "/health",
            get(async |State(worker): State<Arc<Worker>>| {
                Json(json!({ "dataset_version": worker.version }))
            }),
        )
        .route("/beatmaps", post(beatmap))
        .route("/bp", post(bp))
        .with_state(worker);
    axum::serve(listener, app).await?;
    Ok(())
}
