use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use axum::http::StatusCode;
use osu_difficulty_runtime::{
    BeatmapMetadata, ManiaBeatmapMetadata, ManiaGameMod, ManiaQueryOptions, ManiaQueryTarget,
    QueryOptions, QueryTarget, is_public_beatmap,
    recommendation::{SeedExclusions, mania_score_mod, rank_recommendations},
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{ApiError, BeatmapRequest, BpRequest, Ruleset, Worker};

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Seed {
    id: u64,
    game_mod: ManiaGameMod,
}

enum Target {
    Osu(Box<QueryTarget>),
    Mania(Box<ManiaQueryTarget>),
}

impl Target {
    fn map(&self) -> PublicMap {
        match self {
            Self::Osu(target) => target.metadata.clone().into(),
            Self::Mania(target) => PublicMap::mania(target.metadata.clone(), target.game_mod),
        }
    }

    fn identity(&self) -> (u64, u64) {
        match self {
            Self::Osu(target) => (target.record.beatmap_id, target.record.beatmapset_id),
            Self::Mania(target) => (target.record.beatmap_id, target.record.beatmapset_id),
        }
    }

    fn group(&self) -> u8 {
        match self {
            Self::Osu(_) => 0,
            Self::Mania(target) => target.record.key_count,
        }
    }
}

#[derive(Clone, Serialize)]
struct PublicMap {
    beatmap_id: u64,
    beatmapset_id: u64,
    artist: String,
    title: String,
    creator: String,
    version: String,
    online_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    star_rating: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_count: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    game_mod: Option<ManiaGameMod>,
}

impl From<BeatmapMetadata> for PublicMap {
    fn from(map: BeatmapMetadata) -> Self {
        Self {
            beatmap_id: map.beatmap_id,
            beatmapset_id: map.beatmapset_id,
            artist: map.artist,
            title: map.title,
            creator: map.creator,
            version: map.version,
            online_url: format!("https://osu.ppy.sh/beatmaps/{}", map.beatmap_id),
            star_rating: map.star_rating,
            key_count: None,
            game_mod: None,
        }
    }
}

impl PublicMap {
    fn mania(map: ManiaBeatmapMetadata, game_mod: ManiaGameMod) -> Self {
        Self {
            beatmap_id: map.beatmap_id,
            beatmapset_id: map.beatmapset_id,
            artist: map.artist,
            title: map.title,
            creator: map.creator,
            version: map.version,
            online_url: format!("https://osu.ppy.sh/beatmaps/{}", map.beatmap_id),
            star_rating: None,
            key_count: Some(map.key_count),
            game_mod: Some(game_mod),
        }
    }
}

#[derive(Serialize)]
struct Candidate {
    beatmap: PublicMap,
    final_distance: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    recommended_by: Option<Arc<PublicMap>>,
    #[serde(skip)]
    skill: f32,
    #[serde(skip)]
    tier: u8,
}

impl Candidate {
    fn compare(&self, other: &Self) -> std::cmp::Ordering {
        self.final_distance
            .total_cmp(&other.final_distance)
            .then_with(|| self.skill.total_cmp(&other.skill))
            .then(self.tier.cmp(&other.tier))
            .then(self.beatmap.beatmap_id.cmp(&other.beatmap.beatmap_id))
    }

    fn identity(&self) -> (u8, u64, u64) {
        (
            self.beatmap.key_count.unwrap_or_default(),
            self.beatmap.beatmap_id,
            self.beatmap.beatmapset_id,
        )
    }
}

impl Worker {
    fn indexed_target(&self, ruleset: Ruleset, seed: Seed) -> Result<Option<Target>, ApiError> {
        Ok(match ruleset {
            Ruleset::Osu if self.standard.contains(seed.id) => {
                let target = self
                    .standard
                    .target_for_id(seed.id)
                    .map_err(|_| ApiError::runtime())?;
                is_public_beatmap(seed.id, &target.metadata.online_url)
                    .then_some(Target::Osu(Box::new(target)))
            }
            Ruleset::Mania if self.mania.contains_mod(seed.id, seed.game_mod) => {
                let target = self
                    .mania
                    .target_for_id_with_mod(seed.id, seed.game_mod)
                    .map_err(|_| ApiError::runtime())?;
                is_public_beatmap(seed.id, &target.metadata.online_url)
                    .then_some(Target::Mania(Box::new(target)))
            }
            _ => None,
        })
    }

    async fn online_target(
        self: &Arc<Self>,
        ruleset: Ruleset,
        seed: Seed,
    ) -> Result<Target, ApiError> {
        let bytes = self.upstream.beatmap(seed.id).await?;
        let worker = self.clone();
        blocking(move || match ruleset {
            Ruleset::Osu => {
                let mut target = worker
                    .standard
                    .analyze_target(&bytes)
                    .map_err(|_| ApiError::unsupported())?;
                target.metadata.beatmap_id = seed.id;
                target.record.beatmap_id = seed.id;
                Ok(Target::Osu(Box::new(target)))
            }
            Ruleset::Mania => {
                let target = worker
                    .mania
                    .analyze_target_with_mod(&bytes, Some(seed.id), seed.game_mod)
                    .map_err(|_| ApiError::unsupported())?;
                Ok(Target::Mania(Box::new(target)))
            }
        })
        .await
    }

    fn candidates(
        &self,
        target: &Target,
        limit: usize,
        candidate_mods: Vec<ManiaGameMod>,
    ) -> Result<Vec<Candidate>, ApiError> {
        match target {
            Target::Osu(target) => {
                let options = QueryOptions {
                    result_limit: limit,
                    ..Default::default()
                };
                let rows = self
                    .standard
                    .query_public(target, &options)
                    .map_err(|_| ApiError::runtime())?;
                Ok(rows
                    .into_iter()
                    .map(|result| Candidate {
                        beatmap: result.metadata.into(),
                        final_distance: result.final_distance,
                        recommended_by: None,
                        skill: 0.0,
                        tier: 0,
                    })
                    .collect())
            }
            Target::Mania(target) => {
                let options = ManiaQueryOptions {
                    result_limit: limit,
                    candidate_mods,
                    include_same_set: false,
                };
                let rows = self
                    .mania
                    .query_public(target, &options)
                    .map_err(|_| ApiError::runtime())?;
                Ok(rows
                    .into_iter()
                    .map(|result| {
                        let tier =
                            2 * u8::from(result.record.mode_family != target.record.mode_family)
                                + u8::from(
                                    result.record.dominant_pattern
                                        != target.record.dominant_pattern,
                                );
                        Candidate {
                            beatmap: PublicMap::mania(result.metadata, result.game_mod),
                            final_distance: result.final_distance,
                            recommended_by: None,
                            skill: result.components.skill,
                            tier,
                        }
                    })
                    .collect())
            }
        }
    }

    pub async fn beatmap(self: Arc<Self>, request: BeatmapRequest) -> Result<Value, ApiError> {
        let seed = Seed {
            id: request.beatmap_id,
            game_mod: request.target_mod,
        };
        let target = match self.indexed_target(request.ruleset, seed)? {
            Some(target) => target,
            None => self.online_target(request.ruleset, seed).await?,
        };
        blocking(move || {
            let results = self.candidates(&target, request.limit, request.candidate_mods)?;
            Ok(json!({ "ruleset": request.ruleset, "dataset_version": self.version, "target": target.map(), "results": results }))
        }).await
    }

    pub async fn bp(self: Arc<Self>, request: BpRequest) -> Result<Value, ApiError> {
        let (player, scores) = self
            .upstream
            .best_scores(&request.username, request.ruleset)
            .await?;
        let mut targets = Vec::new();
        let mut seen = HashSet::new();
        let mut skipped = 0;
        let mut downloads = 0;
        let mut temporary_failure = None;
        for score in scores.iter() {
            let Some(id) = score
                .beatmap_id
                .or_else(|| score.beatmap.as_ref().map(|map| map.id))
                .filter(|id| *id > 0)
            else {
                skipped += 1;
                continue;
            };
            let game_mod = match request.ruleset {
                Ruleset::Osu => Some(ManiaGameMod::Nm),
                Ruleset::Mania => mania_score_mod(&score.mods)
                    .filter(|game_mod| request.candidate_mods.contains(game_mod)),
            };
            let Some(game_mod) = game_mod else {
                skipped += 1;
                continue;
            };
            let seed = Seed { id, game_mod };
            if !seen.insert(seed) {
                continue;
            }
            let target = match self.indexed_target(request.ruleset, seed)? {
                Some(target) => Some(target),
                None if downloads < 3 && temporary_failure.is_none() => {
                    downloads += 1;
                    match self.online_target(request.ruleset, seed).await {
                        Ok(target) => Some(target),
                        Err(error) => {
                            if error.status == StatusCode::SERVICE_UNAVAILABLE {
                                temporary_failure = Some(error);
                            }
                            None
                        }
                    }
                }
                None => None,
            };
            if let Some(target) = target {
                targets.push(target);
            } else {
                skipped += 1;
            }
            if targets.len() == request.seed_limit {
                break;
            }
        }
        if targets.is_empty() {
            return Err(temporary_failure.unwrap_or(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "NO_USABLE_BP",
                "The player has no usable BP seeds",
            )));
        }

        blocking(move || {
            let exclusions = SeedExclusions::new(targets.iter().map(Target::identity));
            let mut group_counts = BTreeMap::<u8, usize>::new();
            let mut results = Vec::new();
            for target in &targets {
                *group_counts.entry(target.group()).or_default() += 1;
                let recommended_by = Arc::new(target.map());
                let options_limit = (request.limit + targets.len() * 2).clamp(50, 150);
                for mut item in self.candidates(target, options_limit, request.candidate_mods.clone())? {
                    if exclusions.contains(item.beatmap.beatmap_id, item.beatmap.beatmapset_id) { continue; }
                    item.recommended_by = Some(recommended_by.clone());
                    results.push(item);
                }
            }
            let mut ranked = rank_recommendations(results, request.limit, Candidate::identity, Candidate::compare);
            let mut response = json!({
                "ruleset": request.ruleset, "dataset_version": self.version,
                "player": { "id": player.id, "username": player.username },
                "seed_count": targets.len(), "skipped_seed_count": skipped,
            });
            match request.ruleset {
                Ruleset::Osu => response["results"] = json!(ranked.remove(&0).unwrap_or_default()),
                Ruleset::Mania => {
                    response["groups"] = json!(group_counts.into_iter().map(|(key, count)| json!({
                        "key_count": key, "seed_count": count, "results": ranked.remove(&key).unwrap_or_default()
                    })).collect::<Vec<_>>());
                }
            }
            Ok(response)
        }).await
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ApiError::runtime())?
}
