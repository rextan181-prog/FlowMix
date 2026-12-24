//! Offline headphone profiles. Only the explicit Apply command changes the store.
mod matching;
mod parser;
pub(crate) mod online;

use crate::models::{EqBandConfig, HeadphoneCorrection};
use flate2::read::GzDecoder;
use matching::{normalize, search_score, suggestion_score};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Entry {
    name: String,
    presets: Vec<Preset>,
}

#[derive(Deserialize)]
struct Preset {
    author: String,
    details: String,
    preamp: f32,
    bands: Vec<(String, f32, f32, f32)>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Model {
    pub name: String,
    pub presets: Vec<HeadphoneCorrection>,
    #[serde(skip)]
    normalized: String,
}

fn load_catalog() -> Result<Vec<Model>, String> {
    let gz = include_bytes!("../../resources/autoeq_index.json.gz");
    let rows: Vec<Entry> = serde_json::from_reader(GzDecoder::new(&gz[..]))
        .map_err(|e| format!("Cannot decode OPRA index: {e}"))?;
    let mut catalog = Vec::with_capacity(rows.len());
    for row in rows {
        let mut presets = Vec::with_capacity(row.presets.len());
        for p in row.presets {
            if !matches!(p.author.as_str(), "oratory1990" | "Rtings/AutoEQ") {
                return Err("Unexpected OPRA author".into());
            }
            let preset = HeadphoneCorrection {
                model: row.name.clone(),
                source: format!("{} · {}", p.author, p.details),
                preamp_db: p.preamp,
                bands: p
                    .bands
                    .into_iter()
                    .map(|(kind, freq_hz, gain_db, q)| EqBandConfig {
                        kind,
                        freq_hz,
                        gain_db,
                        q,
                        enabled: true,
                    })
                    .collect(),
                enabled: true,
            };
            if !preset.is_valid() {
                return Err(format!("Invalid OPRA preset for {}", row.name));
            }
            presets.push(preset);
        }
        catalog.push(Model {
            normalized: normalize(&row.name),
            name: row.name,
            presets,
        });
    }
    Ok(catalog)
}

fn catalog() -> Result<&'static [Model], String> {
    static INDEX: OnceLock<Result<Vec<Model>, String>> = OnceLock::new();
    INDEX
        .get_or_init(load_catalog)
        .as_deref()
        .map_err(Clone::clone)
}

fn search(query: &str) -> Result<Vec<Model>, String> {
    let query = normalize(&query.chars().take(100).collect::<String>());
    let mut hits: Vec<_> = catalog()?
        .iter()
        .filter_map(|model| {
            // Browsing shows usable profiles. A targeted search also finds models
            // available by personal import only, without suggesting an unrelated EQ.
            if model.presets.is_empty() && query.chars().count() < 2 {
                return None;
            }
            let score = search_score(&query, &model.normalized)?;
            Some((score, model))
        })
        .collect();
    hits.sort_by_key(|(score, m)| (std::cmp::Reverse(*score), m.presets.is_empty()));
    Ok(hits.into_iter().take(20).map(|(_, m)| m.clone()).collect())
}

fn suggest<'a>(device: &str, models: &'a [Model]) -> Option<&'a Model> {
    let device = normalize(device);
    let mut best = None;
    let mut max = 0;
    for candidate in models {
        let Some(score) = suggestion_score(&device, &candidate.normalized) else {
            continue;
        };
        if score > max {
            max = score;
            best = Some(candidate);
        } else if score == max {
            best = None;
        }
    }
    best.filter(|m| !m.presets.is_empty())
}

#[tauri::command]
pub(crate) async fn autoeq_search(query: String) -> Result<Vec<Model>, String> {
    tokio::task::spawn_blocking(move || search(&query))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn autoeq_suggest(device_name: String) -> Result<Option<Model>, String> {
    tokio::task::spawn_blocking(move || Ok(suggest(&device_name, catalog()?).cloned()))
        .await
        .map_err(|e| e.to_string())?
}

/// The webview passes the contents of a file explicitly picked by the user.
/// No arbitrary path or Include directive reaches the filesystem here.
#[tauri::command]
pub(crate) fn import_parametric_eq_file(
    text: String,
    name: String,
) -> Result<HeadphoneCorrection, String> {
    let (preamp_db, bands) = parser::parse(&text)?;
    let model = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let model = model.strip_suffix(".txt").unwrap_or(model).trim();
    let model = model.strip_suffix(" ParametricEQ").unwrap_or(model).trim();
    let model = model
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>();
    Ok(HeadphoneCorrection {
        model: if model.is_empty() {
            "ParametricEQ".into()
        } else {
            model
        },
        source: "ParametricEQ.txt".into(),
        preamp_db,
        bands,
        enabled: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_is_browsable_and_respects_distribution_rights() {
        let all = catalog().unwrap();
        assert!(all.len() >= 6000);
        assert!(all.iter().filter(|m| !m.presets.is_empty()).count() >= 850);
        assert!(search("").unwrap().iter().all(|m| !m.presets.is_empty()));
        let g435 = search("G435").unwrap();
        assert_eq!(g435[0].name, "Logitech G435 LIGHTSPEED");
        assert!(g435[0].presets.is_empty());
        assert!(suggest("G435 LIGHTSPEED", all).is_none());
        assert!(suggest("Speakers (Realtek High Definition Audio)", all).is_none());
        assert!(search("does not exist 42619487").unwrap().is_empty());
    }

    #[test]
    fn only_unique_model_matches_are_suggested() {
        let list = search("HD 650").unwrap();
        let candidate = list
            .iter()
            .find(|m| m.normalized.replace(' ', "") == "sennheiserhd650")
            .unwrap();
        assert!(!candidate.presets.is_empty());
        let device = "Наушники (Sennheiser HD-650)";
        assert!(suggest(device, std::slice::from_ref(candidate)).is_some());
        assert!(suggest(device, &[candidate.clone(), candidate.clone()]).is_none());
    }

    #[test]
    fn personal_import_preserves_filters_and_does_not_keep_a_path() {
        let c = import_parametric_eq_file(
            "Preamp: -6 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.707".into(),
            r"C:\Music\My Headset ParametricEQ.txt".into(),
        )
        .unwrap();
        assert!(c.is_valid());
        assert_eq!(c.model, "My Headset");
        assert_eq!(c.bands[0].q, 0.707);
    }
}
