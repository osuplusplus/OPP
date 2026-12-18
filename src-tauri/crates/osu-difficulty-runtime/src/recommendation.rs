//! Ranking and score Mod rules shared by the desktop and public queries.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, HashSet},
};

use serde_json::Value;

use crate::ManiaGameMod;

pub fn mania_score_mod(mods: &[Value]) -> Option<ManiaGameMod> {
    let mut game_mod = ManiaGameMod::Nm;
    for value in mods {
        let acronym = value.as_str().or_else(|| value.get("acronym")?.as_str())?;
        let next = match acronym.to_ascii_uppercase().as_str() {
            "NM" | "NO_MOD" | "NF" | "SD" | "PF" | "HD" | "FI" | "FL" | "CL" => continue,
            "DT" | "NC" => ManiaGameMod::Dt,
            "HT" | "DC" => ManiaGameMod::Ht,
            _ => return None,
        };
        if let Some(rate) = value
            .get("settings")
            .and_then(|settings| settings.get("speed_change"))
            && rate
                .as_f64()
                .is_none_or(|rate| (rate - next.clock_rate()).abs() > 0.000_001)
        {
            return None;
        }
        if game_mod != ManiaGameMod::Nm && game_mod != next {
            return None;
        }
        game_mod = next;
    }
    Some(game_mod)
}

pub fn rank_recommendations<T>(
    candidates: impl IntoIterator<Item = T>,
    limit: usize,
    identity: impl Fn(&T) -> (u8, u64, u64),
    compare: impl Fn(&T, &T) -> Ordering,
) -> BTreeMap<u8, Vec<T>> {
    let mut best = HashMap::new();
    for candidate in candidates {
        let (group, beatmap, set) = identity(&candidate);
        let key = (group, set != 0, if set == 0 { beatmap } else { set });
        if best
            .get(&key)
            .is_none_or(|current| compare(&candidate, current).is_lt())
        {
            best.insert(key, candidate);
        }
    }
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for ((group, _, _), candidate) in best {
        groups.entry(group).or_default().push(candidate);
    }
    for results in groups.values_mut() {
        results.sort_by(&compare);
        results.truncate(limit);
    }
    groups
}

#[derive(Default)]
pub struct SeedExclusions {
    ids: HashSet<u64>,
    sets: HashSet<u64>,
}

impl SeedExclusions {
    pub fn new(seeds: impl IntoIterator<Item = (u64, u64)>) -> Self {
        let (ids, sets) = seeds.into_iter().unzip();
        Self { ids, sets }
    }

    pub fn contains(&self, beatmap: u64, set: u64) -> bool {
        self.ids.contains(&beatmap) || (set != 0 && self.sets.contains(&set))
    }
}
