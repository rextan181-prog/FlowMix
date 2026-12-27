//! Explicit one-at-a-time personal imports from immutable AutoEq metadata.
//! Never load the index at startup, prefetch presets, or persist downloaded text.
use super::{matching, parser};
use crate::models::HeadphoneCorrection;
use reqwest::{Client, StatusCode, Url};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
    time::Duration,
};
use tokio::sync::Mutex;

const REVISION: &str = "7ae0f56d53074872b028649617a22bbb4232feb7";
const HOST: &str = "raw.githubusercontent.com";
const MAX_INDEX_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECOMMENDED_BYTES: usize = 3 * 1024 * 1024;
const MAX_PRESET_BYTES: usize = 64 * 1024;
const MAX_ROWS: usize = 20_000;
const MAX_RESULTS: usize = 40;

#[derive(Clone, Debug)]
struct Row {
    model: String,
    source: String,
    path: Vec<String>,
    normalized: String,
    recommended: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct OnlineSource {
    source_id: String,
    model: String,
    source: String,
    recommended: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct OnlineSources {
    sources: Vec<OnlineSource>,
    truncated: bool,
}

// A source ID is meaningful only in the most recent explicit search. No URL
// or path from the webview is ever accepted by the download command.
#[derive(Default)]
struct OnlineState {
    rows: Option<Vec<Row>>,
    generation: u64,
    choices: HashMap<String, usize>,
}

impl OnlineState {
    fn clear_choices(&mut self) {
        self.choices.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    fn select(&mut self, query: &str, exact: bool) -> OnlineSources {
        let rows = self.rows.as_deref().unwrap_or(&[]);
        let (indices, truncated) = find_rows(rows, query, exact);
        let mut sources = Vec::with_capacity(indices.len());
        for (slot, index) in indices.into_iter().enumerate() {
            let row = &rows[index];
            let source_id = format!("aeq:{}:{slot}", self.generation);
            self.choices.insert(source_id.clone(), index);
            sources.push(OnlineSource {
                source_id,
                model: row.model.clone(),
                source: row.source.clone(),
                recommended: row.recommended,
            });
        }
        OnlineSources { sources, truncated }
    }

    fn chosen(&self, source_id: &str) -> Option<&Row> {
        if source_id.len() > 64 {
            return None;
        }
        self.rows.as_ref()?.get(*self.choices.get(source_id)?)
    }
}

fn state() -> &'static Mutex<OnlineState> {
    static ONLINE: OnceLock<Mutex<OnlineState>> = OnceLock::new();
    ONLINE.get_or_init(|| Mutex::new(OnlineState::default()))
}

fn valid_label(text: &str, max_bytes: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max_bytes
        && !text.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn valid_segment(segment: &str) -> bool {
    valid_label(segment, 512)
        && !matches!(segment, "." | "..")
        && !segment
            .chars()
            .any(|c| matches!(c, '/' | '\\' | '%' | '?' | '#'))
}

// Decode exactly once. Reject encoded separators, dot segments, nested encodings,
// malformed escapes and controls before the URL library builds the HTTPS path.
fn decode_segment(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > 1536 {
        return None;
    }
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = (*bytes.get(i + 1)? as char).to_digit(16)?;
            let lo = (*bytes.get(i + 2)? as char).to_digit(16)?;
            decoded.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(decoded).ok()?;
    valid_segment(&decoded).then_some(decoded)
}

fn parse_path(raw: &str, model: &str) -> Option<Vec<String>> {
    if raw.len() > 3072 {
        return None;
    }
    let path: Vec<String> = raw
        .strip_prefix("./")?
        .split('/')
        .map(decode_segment)
        .collect::<Option<_>>()?;
    // The pinned generator names the result directory and the TXT stem after
    // the same measurement name. Refuse ambiguous label/path combinations.
    if !(3..=6).contains(&path.len()) || path.last()?.as_str() != model {
        return None;
    }
    Some(path)
}

fn parse_index_row(line: &str) -> Option<Row> {
    let (model, rest) = line.strip_prefix("- [")?.split_once("](")?;
    let (path, source) = rest.rsplit_once(") by ")?;
    if !valid_label(model, 512) || !valid_label(source, 350) {
        return None;
    }
    let path = parse_path(path, model)?;
    Some(Row {
        model: model.to_owned(),
        source: source.to_owned(),
        path,
        normalized: matching::normalize(model),
        recommended: false,
    })
}

fn parse_recommended_row(line: &str) -> Option<Vec<String>> {
    let (model, path) = line.strip_prefix("- [")?.split_once("](")?;
    if !valid_label(model, 512) {
        return None;
    }
    parse_path(path.strip_suffix(')')?, model)
}

fn parse_recommended(text: &str) -> Result<HashSet<Vec<String>>, String> {
    if text.len() > MAX_RECOMMENDED_BYTES || text.lines().next() != Some("# Recommended Results") {
        return Err("online_index_invalid".into());
    }
    let mut paths = HashSet::new();
    let mut candidates = 0;
    for line in text.lines().filter(|line| line.starts_with("- [")) {
        candidates += 1;
        if candidates > MAX_ROWS {
            return Err("online_index_invalid".into());
        }
        if let Some(path) = parse_recommended_row(line) {
            paths.insert(path);
        }
    }
    if paths.is_empty() {
        return Err("online_index_invalid".into());
    }
    Ok(paths)
}

fn parse_index(text: &str, recommended: &HashSet<Vec<String>>) -> Result<Vec<Row>, String> {
    if text.len() > MAX_INDEX_BYTES || text.lines().next() != Some("# Index") {
        return Err("online_index_invalid".into());
    }
    let mut rows: HashMap<Vec<String>, Row> = HashMap::new();
    let mut conflicts = HashSet::new();
    let mut candidates = 0;
    for line in text.lines().filter(|line| line.starts_with("- [")) {
        candidates += 1;
        if candidates > MAX_ROWS {
            return Err("online_index_invalid".into());
        }
        let Some(mut row) = parse_index_row(line) else {
            continue;
        };
        if conflicts.contains(&row.path) {
            continue;
        }
        row.recommended = recommended.contains(&row.path);
        if let Some(previous) = rows.get(&row.path) {
            if previous.model != row.model || previous.source != row.source {
                // A path with inconsistent metadata cannot be selected.
                conflicts.insert(row.path.clone());
                rows.remove(&row.path);
            }
            continue;
        }
        rows.insert(row.path.clone(), row);
    }
    let mut rows: Vec<_> = rows.into_values().collect();
    if rows.is_empty() {
        return Err("online_index_invalid".into());
    }
    // Distinguish an identical model/source label in different measurement
    // directories without presenting any raw URL or user-controlled target.
    let mut counts = HashMap::new();
    for row in &rows {
        *counts
            .entry((row.model.clone(), row.source.clone()))
            .or_insert(0usize) += 1;
    }
    rows.retain_mut(|row| {
        if counts[&(row.model.clone(), row.source.clone())] > 1 {
            let context = row.path[..row.path.len() - 1].join(" / ");
            let label = format!("{} · {context}", row.source);
            if !valid_label(&label, 440) {
                return false;
            }
            row.source = label;
        }
        true
    });
    rows.sort_by(|a, b| {
        a.model
            .cmp(&b.model)
            .then(a.source.cmp(&b.source))
            .then(a.path.cmp(&b.path))
    });
    if rows.is_empty() {
        return Err("online_index_invalid".into());
    }
    Ok(rows)
}

fn valid_query(query: &str, exact: bool) -> bool {
    valid_label(query, 512)
        && (exact
            || query
                .chars()
                .filter(|c| c.is_alphanumeric())
                .take(2)
                .count()
                >= 2)
}

fn find_rows(rows: &[Row], query: &str, exact: bool) -> (Vec<usize>, bool) {
    let full = query.trim().to_lowercase();
    let query = matching::normalize(query);
    let mut hits: Vec<(u32, usize)> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| {
            let score = if exact {
                (row.model.to_lowercase() == full).then_some(1000)
            } else {
                matching::search_score(&query, &row.normalized)
            }?;
            Some((score, i))
        })
        .collect();
    hits.sort_by(|(a, ia), (b, ib)| {
        b.cmp(a)
            .then(rows[*ib].recommended.cmp(&rows[*ia].recommended))
            .then(rows[*ia].model.cmp(&rows[*ib].model))
            .then(rows[*ia].source.cmp(&rows[*ib].source))
            .then(rows[*ia].path.cmp(&rows[*ib].path))
    });
    let truncated = hits.len() > MAX_RESULTS;
    (
        hits.into_iter().take(MAX_RESULTS).map(|(_, i)| i).collect(),
        truncated,
    )
}

fn base_url() -> Result<Url, String> {
    Url::parse(&format!(
        "https://{HOST}/jaakkopasanen/AutoEq/{REVISION}/results/"
    ))
    .map_err(|_| "online_index_invalid".into())
}

fn official_url(url: &Url) -> bool {
    if url.scheme() != "https"
        || url.host_str() != Some(HOST)
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let prefix = format!("/jaakkopasanen/AutoEq/{REVISION}/results/");
    let Some(relative) = url.path().strip_prefix(&prefix) else {
        return false;
    };
    let Some(segments) = relative
        .split('/')
        .map(decode_segment)
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    if segments.len() == 1 {
        return matches!(segments[0].as_str(), "INDEX.md" | "README.md");
    }
    // Even an accidentally supplied internal URL may only name one matching
    // ParametricEQ file, never measurements, other files or path traversals.
    (4..=7).contains(&segments.len())
        && segments.last().is_some_and(|file| {
            *file == format!("{} ParametricEQ.txt", segments[segments.len() - 2])
        })
}

fn metadata_url(name: &str) -> Result<Url, String> {
    if !matches!(name, "INDEX.md" | "README.md") {
        return Err("online_index_invalid".into());
    }
    let mut url = base_url()?;
    url.path_segments_mut()
        .map_err(|_| "online_index_invalid")?
        .pop_if_empty()
        .push(name);
    Ok(url)
}

fn preset_url(row: &Row) -> Result<Url, String> {
    if !(3..=6).contains(&row.path.len())
        || row.path.last() != Some(&row.model)
        || !row.path.iter().all(|s| valid_segment(s))
    {
        return Err("online_preset_invalid".into());
    }
    let mut url = base_url()?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| "online_preset_invalid")?;
        segments.pop_if_empty();
        for segment in &row.path {
            segments.push(segment);
        }
        segments.push(&format!("{} ParametricEQ.txt", row.model));
    }
    if !official_url(&url) {
        return Err("online_preset_invalid".into());
    }
    Ok(url)
}

// Only static categories and numeric HTTP statuses may be logged. Never log
// reqwest's error Display/Debug, which can include a URL or remote content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchStage {
    Send,
    Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransportKind {
    Timeout,
    Connect,
    Body,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchError {
    Client,
    Request {
        stage: FetchStage,
        kind: TransportKind,
    },
    HttpStatus(u16),
    UnexpectedUrl,
    Deadline,
    TooLarge,
    Invalid,
}

impl FetchError {
    fn request(stage: FetchStage, error: &reqwest::Error) -> Self {
        let kind = if error.is_timeout() {
            TransportKind::Timeout
        } else if error.is_connect() {
            TransportKind::Connect
        } else if stage == FetchStage::Body && error.is_body() {
            TransportKind::Body
        } else {
            TransportKind::Other
        };
        Self::Request { stage, kind }
    }

    fn retryable(self) -> bool {
        matches!(
            self,
            Self::Request {
                kind: TransportKind::Timeout | TransportKind::Connect | TransportKind::Body,
                ..
            } | Self::HttpStatus(500 | 502 | 503 | 504)
        )
    }
}

fn client() -> Result<Client, FetchError> {
    // Metadata and the selected download use the same fixed-policy client and
    // connection pool. A failed initialization is not permanently cached.
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    // The updater uses the same already-locked ring provider but initializes it
    // only during its own update check. This must work before any update check.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Updater already uses ring. The locked rustls deprecates this provider
        // for lack of post-quantum support; retain the existing provider rather
        // than adding another crypto backend or weakening TLS verification.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let built = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .user_agent("FlowMix AutoEq personal import")
        .build()
        .map_err(|_| FetchError::Client)?;
    Ok(CLIENT.get_or_init(|| built).clone())
}

fn accepted_response(requested: &Url, final_url: &Url, status: StatusCode) -> bool {
    official_url(requested) && requested == final_url && status == StatusCode::OK
}

fn append_bounded(bytes: &mut Vec<u8>, chunk: &[u8], max: usize) -> Result<(), FetchError> {
    if chunk.len() > max.saturating_sub(bytes.len()) {
        return Err(FetchError::TooLarge);
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

async fn get_bounded(client: &Client, url: Url, limit: usize) -> Result<Vec<u8>, FetchError> {
    if !official_url(&url) {
        return Err(FetchError::Invalid);
    }
    let mut response = client
        .get(url.clone())
        .header(reqwest::header::ACCEPT, "text/plain")
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(|error| FetchError::request(FetchStage::Send, &error))?;
    if !accepted_response(&url, response.url(), response.status()) {
        return Err(if response.url() != &url {
            FetchError::UnexpectedUrl
        } else {
            FetchError::HttpStatus(response.status().as_u16())
        });
    }
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(FetchError::TooLarge);
    }
    if let Some(content_type) = response.headers().get(reqwest::header::CONTENT_TYPE) {
        let content_type = content_type.to_str().map_err(|_| FetchError::Invalid)?;
        if !matches!(
            content_type.split(';').next().unwrap_or("").trim(),
            "text/plain" | "text/markdown" | "application/octet-stream"
        ) {
            return Err(FetchError::Invalid);
        }
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| FetchError::request(FetchStage::Body, &error))?
    {
        append_bounded(&mut bytes, &chunk, limit)?;
    }
    Ok(bytes)
}

// A single explicit selection may retry only the same immutable URL and only
// after a transient failure. The original 15s bound covers all attempts and
// backoff. No retries for redirects, 4xx/rate limits, invalid content or parser.
async fn retry_selected<T, F, Fut>(
    budget: Duration,
    delay: Duration,
    mut attempt: F,
) -> Result<T, FetchError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, FetchError>>,
{
    use tokio::time::{sleep, timeout_at, Instant};
    let deadline = Instant::now() + budget;
    if Instant::now() >= deadline {
        return Err(FetchError::Deadline);
    }
    let first = timeout_at(deadline, attempt())
        .await
        .map_err(|_| FetchError::Deadline)?;
    let Err(error) = first else {
        return first;
    };
    if !error.retryable() || deadline.saturating_duration_since(Instant::now()) <= delay {
        return Err(error);
    }
    tracing::warn!(
        ?error,
        "AutoEq selected preset transient failure; retrying same file once"
    );
    sleep(delay).await;
    if Instant::now() >= deadline {
        return Err(FetchError::Deadline);
    }
    timeout_at(deadline, attempt())
        .await
        .map_err(|_| FetchError::Deadline)?
}

async fn get_selected_preset(client: &Client, url: Url) -> Result<Vec<u8>, FetchError> {
    retry_selected(Duration::from_secs(15), Duration::from_millis(250), || {
        get_bounded(client, url.clone(), MAX_PRESET_BYTES)
    })
    .await
}

fn metadata_error(error: FetchError) -> String {
    tracing::warn!(?error, "AutoEq metadata fetch failed");
    match error {
        FetchError::TooLarge | FetchError::Invalid => "online_index_invalid".into(),
        _ => "online_index_unavailable".into(),
    }
}

fn preset_error(error: FetchError) -> String {
    tracing::warn!(?error, "AutoEq selected preset fetch failed");
    match error {
        FetchError::TooLarge => "online_preset_too_large".into(),
        FetchError::Invalid => "online_preset_invalid".into(),
        _ => "online_preset_unavailable".into(),
    }
}

async fn load_rows(client: &Client) -> Result<Vec<Row>, String> {
    let index = get_bounded(client, metadata_url("INDEX.md")?, MAX_INDEX_BYTES)
        .await
        .map_err(metadata_error)?;
    let readme = get_bounded(client, metadata_url("README.md")?, MAX_RECOMMENDED_BYTES)
        .await
        .map_err(metadata_error)?;
    let index = std::str::from_utf8(&index).map_err(|_| "online_index_invalid")?;
    let readme = std::str::from_utf8(&readme).map_err(|_| "online_index_invalid")?;
    parse_index(index, &parse_recommended(readme)?)
}

fn correction_from_bytes(row: &Row, bytes: &[u8]) -> Result<HeadphoneCorrection, String> {
    if bytes.len() > MAX_PRESET_BYTES {
        return Err("online_preset_too_large".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "online_preset_invalid")?;
    let (preamp_db, bands) =
        parser::parse(text).map_err(|e| format!("online_preset_invalid:{e}"))?;
    let result = HeadphoneCorrection {
        model: row.model.clone(),
        source: format!("AutoEq · {} · pinned {}", row.source, &REVISION[..7]),
        preamp_db,
        bands,
        enabled: true,
    };
    if !result.is_valid() {
        return Err("online_preset_invalid".into());
    }
    Ok(result)
}

/// Explicit search only. The lock prevents concurrent index loads and preset
/// downloads. The process cache contains metadata, never a downloaded preset.
#[tauri::command]
pub(crate) async fn autoeq_online_sources(
    query: String,
    exact: bool,
) -> Result<OnlineSources, String> {
    let mut state = state().try_lock().map_err(|_| "online_busy")?;
    state.clear_choices();
    if !valid_query(&query, exact) {
        return Err("online_query".into());
    }
    if state.rows.is_none() {
        state.rows = Some(load_rows(&client().map_err(metadata_error)?).await?);
    }
    Ok(state.select(&query, exact))
}

/// Only a current choice from the trusted metadata can request one TXT. No
/// settings, file writes, audio or Apply calls occur here.
#[tauri::command]
pub(crate) async fn autoeq_fetch_preset(source_id: String) -> Result<HeadphoneCorrection, String> {
    let mut state = state().try_lock().map_err(|_| "online_busy")?;
    let row = state
        .chosen(&source_id)
        .cloned()
        .ok_or("online_source_expired")?;
    tracing::info!("AutoEq selected preset fetch started");
    let url = preset_url(&row).inspect_err(|_| {
        tracing::warn!("AutoEq selected preset URL validation failed");
    })?;
    let bytes = get_selected_preset(&client().map_err(preset_error)?, url)
        .await
        .map_err(preset_error)?;
    let correction = correction_from_bytes(&row, &bytes).inspect_err(|_| {
        tracing::warn!("AutoEq selected preset content validation failed");
    })?;
    tracing::info!(
        bytes = bytes.len(),
        bands = correction.bands.len(),
        "AutoEq selected preset prepared for preview"
    );
    // A successful explicit download consumes this choice; a failed network
    // request leaves it available for explicit retry. Other choices still work.
    state.choices.remove(&source_id);
    Ok(correction)
}

#[cfg(test)]
mod tests {
    use super::*;

    const G435: &str = "- [Logitech G435 LIGHTSPEED](./Rtings/HMS%20II.3%20over-ear/Logitech%20G435%20LIGHTSPEED) by Rtings on HMS II.3";
    const G435_REC: &str =
        "- [Logitech G435 LIGHTSPEED](./Rtings/HMS%20II.3%20over-ear/Logitech%20G435%20LIGHTSPEED)";
    const G435_URL: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/7ae0f56d53074872b028649617a22bbb4232feb7/results/Rtings/HMS%20II.3%20over-ear/Logitech%20G435%20LIGHTSPEED/Logitech%20G435%20LIGHTSPEED%20ParametricEQ.txt";

    fn fixture() -> Vec<Row> {
        let index = format!(
            "# Index\n{G435}\n- [Example HD 7](./Source%20A/over-ear/Example%20HD%207) by Source A\n- [Example HD 7](./Source%20B/over-ear/Example%20HD%207) by Source B\n- [Example HD 7 (wired)](./Source%20A/over-ear/Example%20HD%207%20(wired)) by Source A\n- [Example HD 70](./Source%20A/over-ear/Example%20HD%2070) by Source A"
        );
        let rec = format!("# Recommended Results\n{G435_REC}\n- [Example HD 7](./Source%20B/over-ear/Example%20HD%207)");
        parse_index(&index, &parse_recommended(&rec).unwrap()).unwrap()
    }

    #[test]
    fn exact_and_ambiguous_results_never_cross_variants() {
        let rows = fixture();
        let (hits, truncated) = find_rows(&rows, "Example HD 7", true);
        assert!(!truncated);
        assert_eq!(hits.len(), 2);
        assert!(rows[hits[0]].recommended);
        assert!(hits.iter().all(|&i| rows[i].model == "Example HD 7"));
        assert!(find_rows(&rows, "HD 7", true).0.is_empty());
        assert_eq!(find_rows(&rows, "Example HD 7 (wired)", true).0.len(), 1);
        assert_eq!(find_rows(&rows, "HD 7", false).0.len(), 4);
        assert!(!valid_query("?", false));
        assert!(!valid_query("a", false));
        assert!(!valid_query("x\nz", false));
    }

    #[test]
    fn safe_g435_and_utf8_paths() {
        let row = parse_index_row(G435).unwrap();
        assert_eq!(preset_url(&row).unwrap().as_str(), G435_URL);
        let unicode = parse_index_row(
            "- [écoute (ANC on)](./Source%20A/over-ear/%C3%A9coute%20(ANC%20on)) by Source A",
        )
        .unwrap();
        let url = preset_url(&unicode).unwrap();
        assert!(url
            .as_str()
            .contains("%C3%A9coute%20(ANC%20on)%20ParametricEQ.txt"));
        assert!(official_url(&url));
        assert!(url.query().is_none() && url.fragment().is_none());
    }

    #[test]
    fn unsafe_and_inconsistent_paths_are_rejected() {
        for path in [
            "https://evil.test/A/B/Model",
            "//evil.test/A/B/Model",
            "./../B/Model",
            "./A/%2e%2e/Model",
            "./A/%252e%252e/Model",
            "./A/%2FB/Model",
            "./A/%5CB/Model",
            "./A/B%00/Model",
            "./A/B%FF/Model",
            "./A/B%2/Model",
            "./A/B?x/Model",
            "./A/B#x/Model",
            "./A/B%3Fx/Model",
            "./A//Model",
            "./A/B/Other",
            "./A/B/Model/../Model",
            "./A\\B/over-ear/Model",
        ] {
            assert!(parse_path(path, "Model").is_none(), "{path}");
        }
        assert!(parse_index_row("- [Model](./A/B/Model) by \u{202e}Spoof").is_none());
        let index = "# Index\n- [Model](./A/B/Model) by A\n- [Model](./A/B/Model) by Other\n- [Safe](./A/B/Safe) by A";
        let rows = parse_index(index, &HashSet::new()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].model, "Safe");
    }

    #[test]
    fn source_ids_are_current_and_never_urls() {
        let mut state = OnlineState {
            rows: Some(fixture()),
            ..Default::default()
        };
        state.clear_choices();
        let result = state.select("Logitech G435 LIGHTSPEED", true);
        assert_eq!(result.sources.len(), 1);
        let id = result.sources[0].source_id.clone();
        assert!(state.chosen(&id).is_some());
        assert!(state.chosen(G435_URL).is_none());
        assert!(state.chosen("aeq:0:999").is_none());
        state.clear_choices();
        state.select("Example HD 7", true);
        assert!(state.chosen(&id).is_none());
    }

    #[test]
    fn status_and_redirect_are_fail_closed() {
        let url = preset_url(&parse_index_row(G435).unwrap()).unwrap();
        assert!(accepted_response(&url, &url, StatusCode::OK));
        assert!(!accepted_response(&url, &url, StatusCode::FOUND));
        assert!(!accepted_response(&url, &url, StatusCode::NOT_FOUND));
        let other = metadata_url("INDEX.md").unwrap();
        assert!(!accepted_response(&url, &other, StatusCode::OK));
        for unsafe_url in [
            "http://raw.githubusercontent.com/jaakkopasanen/AutoEq/x/results/INDEX.md",
            "https://raw.githubusercontent.com.evil.test/jaakkopasanen/AutoEq/x/results/INDEX.md",
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/INDEX.md",
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/7ae0f56d53074872b028649617a22bbb4232feb7/results/A/B/Model/Model.csv",
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/7ae0f56d53074872b028649617a22bbb4232feb7/results/A/%252e%252e/Model/Model%20ParametricEQ.txt",
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/7ae0f56d53074872b028649617a22bbb4232feb7/results/A/B/Model/Other%20ParametricEQ.txt",
        ] {
            assert!(!official_url(&Url::parse(unsafe_url).unwrap()));
        }
        // Client construction itself must not depend on checking for app updates.
        assert!(client().is_ok());
    }

    #[test]
    fn limits_and_parser_are_not_relaxed() {
        let mut bytes = vec![0; MAX_PRESET_BYTES - 1];
        assert_eq!(append_bounded(&mut bytes, &[0], MAX_PRESET_BYTES), Ok(()));
        assert_eq!(
            append_bounded(&mut bytes, &[0], MAX_PRESET_BYTES),
            Err(FetchError::TooLarge)
        );
        assert_eq!(bytes.len(), MAX_PRESET_BYTES);
        assert!(parse_index(&"x".repeat(MAX_INDEX_BYTES + 1), &HashSet::new()).is_err());
        assert!(parse_recommended(&"x".repeat(MAX_RECOMMENDED_BYTES + 1)).is_err());
        let row = parse_index_row(G435).unwrap();
        assert_eq!(
            correction_from_bytes(&row, &vec![0; MAX_PRESET_BYTES + 1]).unwrap_err(),
            "online_preset_too_large"
        );
        assert!(correction_from_bytes(&row, &[0xff]).is_err());
        assert!(correction_from_bytes(&row, b"Include: secret.txt").is_err());
        let correction = correction_from_bytes(
            &row,
            b"Preamp: -3 dB\nFilter 1: ON PK Fc 100 Hz Gain 2 dB Q 1",
        )
        .unwrap();
        assert!(correction.is_valid());
        assert_eq!(correction.model, row.model);
        assert!(correction.source.starts_with("AutoEq · Rtings"));
        assert!(!correction.source.contains("OPRA"));
    }

    #[test]
    fn bounded_query_results_are_explicit() {
        let rows: Vec<_> = (0..100)
            .map(|n| parse_index_row(&format!("- [Model {n}](./A/B/Model%20{n}) by A")).unwrap())
            .collect();
        let (hits, truncated) = find_rows(&rows, "Model", false);
        assert_eq!(hits.len(), MAX_RESULTS);
        assert!(truncated);
    }

    #[test]
    fn only_transient_transport_and_selected_server_errors_are_retryable() {
        use FetchError::*;
        for (stage, kind) in [
            (FetchStage::Send, TransportKind::Timeout),
            (FetchStage::Send, TransportKind::Connect),
            (FetchStage::Body, TransportKind::Body),
        ] {
            assert!(Request { stage, kind }.retryable());
        }
        for status in [500, 502, 503, 504] {
            assert!(HttpStatus(status).retryable());
        }
        for error in [
            Client,
            UnexpectedUrl,
            Deadline,
            TooLarge,
            Invalid,
            Request {
                stage: FetchStage::Send,
                kind: TransportKind::Other,
            },
            HttpStatus(301),
            HttpStatus(403),
            HttpStatus(404),
            HttpStatus(429),
            HttpStatus(501),
        ] {
            assert!(!error.retryable(), "{error:?}");
        }
    }

    #[tokio::test]
    async fn selected_retry_success_and_failure_are_bounded_to_two_attempts() {
        use std::future::ready;
        let mut count = 0;
        let result = retry_selected(Duration::from_secs(1), Duration::ZERO, || {
            count += 1;
            ready(if count == 1 {
                Err(FetchError::HttpStatus(503))
            } else {
                Ok(42)
            })
        })
        .await;
        assert_eq!(result, Ok(42));
        assert_eq!(count, 2);
        let mut count = 0;
        let result: Result<(), _> = retry_selected(Duration::from_secs(1), Duration::ZERO, || {
            count += 1;
            ready(Err(FetchError::HttpStatus(502)))
        })
        .await;
        assert_eq!(result, Err(FetchError::HttpStatus(502)));
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn selected_retry_stops_on_permanent_error_or_exhausted_budget() {
        use std::future::{pending, ready};
        for (budget, delay, error, expected, calls) in [
            (
                Duration::from_secs(1),
                Duration::ZERO,
                FetchError::HttpStatus(404),
                FetchError::HttpStatus(404),
                1,
            ),
            (
                Duration::from_secs(1),
                Duration::from_secs(2),
                FetchError::HttpStatus(503),
                FetchError::HttpStatus(503),
                1,
            ),
            (
                Duration::ZERO,
                Duration::ZERO,
                FetchError::HttpStatus(503),
                FetchError::Deadline,
                0,
            ),
        ] {
            let mut count = 0;
            let result: Result<(), _> = retry_selected(budget, delay, || {
                count += 1;
                ready(Err(error))
            })
            .await;
            assert_eq!(result, Err(expected));
            assert_eq!(count, calls);
        }
        let mut count = 0;
        let stalled: Result<(), _> =
            retry_selected(Duration::from_millis(10), Duration::ZERO, || {
                count += 1;
                pending()
            })
            .await;
        assert_eq!(stalled, Err(FetchError::Deadline));
        assert_eq!(count, 1);
    }

    #[tokio::test]
    #[ignore = "one explicit public AutoEq G435 validation only; no automatic network tests"]
    async fn manual_official_g435_download() {
        let client = client().unwrap();
        let rows = load_rows(&client).await.unwrap();
        assert!(rows.len() > 8_000);
        let mut state = OnlineState {
            rows: Some(rows),
            ..Default::default()
        };
        state.clear_choices();
        let result = state.select("Logitech G435 LIGHTSPEED", true);
        assert!(!result.truncated);
        assert_eq!(result.sources.len(), 1);
        assert!(result.sources[0].recommended);
        let row = state.chosen(&result.sources[0].source_id).unwrap();
        let url = preset_url(row).unwrap();
        assert_eq!(url.as_str(), G435_URL);
        // A separate command obtains the shared client again, as the UI does.
        let selected_client = super::client().unwrap();
        let bytes = get_selected_preset(&selected_client, url).await.unwrap();
        use sha2::{Digest, Sha256};
        let sha: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            sha,
            "5f89b6e543bacb3faba0815c45f3f2c1bf3e3b3b36c0e74dc60a22f8464cf98f"
        );
        let correction = correction_from_bytes(row, &bytes).unwrap();
        assert!(correction.is_valid());
        assert_eq!(correction.model, "Logitech G435 LIGHTSPEED");
        // Only aggregate validation evidence: never print or store downloaded data.
        eprintln!(
            "Verified {} official metadata paths; one G435 TXT: {} bytes, {} valid bands",
            state.rows.as_ref().unwrap().len(),
            bytes.len(),
            correction.bands.len()
        );
    }
}
