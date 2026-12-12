//! Dataset aliases, JSON/JSONL/parquet loading, HF hub fetch, filter/slice/shuffle.
//!
//! Rust equivalent of mini's Python `datasets` dependency (pyproject): aliases map to
//! HuggingFace dataset ids and load via datasets-server HTTP + hub parquet/arrow
//! (same data plane as `datasets.load_dataset`), with local JSON/JSONL/parquet and
//! offline cache-dir fallbacks.

use crate::error::{BashcrabError, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tracing::info;

/// Mini-compatible dataset aliases → HuggingFace dataset ids.
pub const DATASET_MAPPING: &[(&str, &str)] = &[
    ("full", "princeton-nlp/SWE-Bench"),
    ("verified", "princeton-nlp/SWE-Bench_Verified"),
    ("lite", "princeton-nlp/SWE-Bench_Lite"),
    ("multimodal", "princeton-nlp/SWE-Bench_Multimodal"),
    ("multilingual", "swe-bench/SWE-Bench_Multilingual"),
    ("smith", "SWE-bench/SWE-smith"),
    ("_test", "klieret/swe-bench-dummy-test-dataset"),
    ("rebench", "nebius/SWE-rebench"),
];

const HF_ROWS_URL: &str = "https://datasets-server.huggingface.co/rows";

/// One SWE-bench-style instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwebenchInstance {
    pub instance_id: String,
    /// Mini / ProgramBench may use `statement` as an alternate key.
    #[serde(default, alias = "statement")]
    pub problem_statement: String,
    #[serde(default)]
    pub image_name: Option<String>,
    #[serde(default)]
    pub docker_image: Option<String>,
    /// Passthrough for Jinja startup templates / future fields.
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

impl SwebenchInstance {
    pub fn as_template_map(&self) -> HashMap<String, Value> {
        let mut map = HashMap::new();
        map.insert(
            "instance_id".into(),
            Value::String(self.instance_id.clone()),
        );
        map.insert(
            "problem_statement".into(),
            Value::String(self.problem_statement.clone()),
        );
        if let Some(img) = &self.image_name {
            map.insert("image_name".into(), Value::String(img.clone()));
        }
        if let Some(img) = &self.docker_image {
            map.insert("docker_image".into(), Value::String(img.clone()));
        }
        for (k, v) in &self.extra {
            map.insert(k.clone(), v.clone());
        }
        map
    }

    fn from_hf_row(row: &Value) -> Option<Self> {
        let obj = row.as_object()?;
        let instance_id = obj.get("instance_id")?.as_str()?.to_string();
        let problem_statement = obj
            .get("problem_statement")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let image_name = obj
            .get("image_name")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let docker_image = obj
            .get("docker_image")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let mut extra = HashMap::new();
        for (k, v) in obj {
            if matches!(
                k.as_str(),
                "instance_id" | "problem_statement" | "image_name" | "docker_image"
            ) {
                continue;
            }
            extra.insert(k.clone(), v.clone());
        }
        Some(Self {
            instance_id,
            problem_statement,
            image_name,
            docker_image,
            extra,
        })
    }
}

/// Resolve a subset alias or path to a loadable identifier.
pub fn resolve_dataset_path(subset: &str) -> String {
    for (alias, path) in DATASET_MAPPING {
        if *alias == subset {
            return (*path).to_string();
        }
    }
    subset.to_string()
}

/// Load instances (async).
///
/// Order (G21):
/// 1. Local file (`.json` / `.jsonl` / `.parquet`)
/// 2. Local directory of those files
/// 3. Offline cache under `$BASHCRAB_SWEBENCH_DATA` / `$MSWEA_SWEBENCH_DATA` / `~/.cache/bashcrab/datasets`
/// 4. HuggingFace datasets-server rows API
/// 5. HuggingFace hub parquet API fallback
pub async fn load_instances(subset: &str, split: &str) -> Result<Vec<SwebenchInstance>> {
    let as_path = PathBuf::from(subset);
    if as_path.is_file() {
        return load_instances_path(&as_path).await;
    }
    if as_path.is_dir() {
        return load_instances_dir(&as_path).await;
    }

    let resolved = resolve_dataset_path(subset);
    if let Some(cached) = find_cached_dataset(subset, &resolved, split) {
        info!(path = %cached.display(), "loading SWE-bench instances from cache");
        return load_instances_path(&cached).await;
    }

    if std::env::var_os("BASHCRAB_SWEBENCH_NO_HF").is_some() {
        return Err(BashcrabError::Config(format!(
            "Cannot load SWE-bench subset `{subset}` (resolved `{resolved}`, split `{split}`): \
             no local JSON/JSONL/parquet (file or directory) and BASHCRAB_SWEBENCH_NO_HF is set. \
             Export instances or unset BASHCRAB_SWEBENCH_NO_HF to use HuggingFace."
        )));
    }

    info!(
        dataset = %resolved,
        %split,
        "loading SWE-bench instances via HuggingFace datasets-server"
    );
    match load_instances_hf(&resolved, split, None).await {
        Ok(v) => Ok(v),
        Err(e_rows) => {
            info!(
                error = %e_rows,
                "datasets-server failed; trying HF hub parquet fallback"
            );
            match load_instances_hf_parquet(&resolved, split).await {
                Ok(v) => Ok(v),
                Err(e_pq) => Err(BashcrabError::Config(format!(
                    "Failed to load SWE-bench `{subset}` → `{resolved}` split `{split}`.\n\
                     datasets-server: {e_rows}\n\
                     hub parquet: {e_pq}\n\
                     Fix: pass a JSON/JSONL/parquet path or directory, or set \
                     $BASHCRAB_SWEBENCH_DATA to a cached export."
                ))),
            }
        }
    }
}

/// Load from a single file path (json / jsonl / parquet).
pub async fn load_instances_path(path: &Path) -> Result<Vec<SwebenchInstance>> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "json" | "jsonl" => load_instances_file(path),
        "parquet" => load_instances_parquet_file(path),
        _ => {
            // Try JSON first, then parquet.
            match load_instances_file(path) {
                Ok(v) => Ok(v),
                Err(e_json) => load_instances_parquet_file(path).map_err(|e_pq| {
                    BashcrabError::Config(format!(
                        "Cannot parse {}: json/jsonl error: {e_json}; parquet error: {e_pq}",
                        path.display()
                    ))
                }),
            }
        }
    }
}

/// Load all `.json` / `.jsonl` / `.parquet` files in a directory (non-recursive).
pub async fn load_instances_dir(dir: &Path) -> Result<Vec<SwebenchInstance>> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "json" | "jsonl" | "parquet"
                )
            })
        })
        .collect();
    entries.sort();
    if entries.is_empty() {
        return Err(BashcrabError::Config(format!(
            "No .json/.jsonl/.parquet files in directory {}",
            dir.display()
        )));
    }
    let mut out = Vec::new();
    for path in entries {
        out.extend(load_instances_path(&path).await?);
    }
    Ok(out)
}

/// Fetch all rows for a HuggingFace dataset split via datasets-server (no Python).
///
/// `base_url` overrides the API host (for wiremock tests).
pub async fn load_instances_hf(
    dataset: &str,
    split: &str,
    base_url: Option<&str>,
) -> Result<Vec<SwebenchInstance>> {
    let api = base_url.unwrap_or(HF_ROWS_URL).trim_end_matches('/');
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| BashcrabError::Environment(e.to_string()))?;

    let mut offset: u64 = 0;
    let page_len: u64 = 100;
    let mut out = Vec::new();
    loop {
        let url = format!(
            "{api}?dataset={}&config=default&split={}&offset={offset}&length={page_len}",
            urlencoding_encode(dataset),
            urlencoding_encode(split),
        );
        let resp = client.get(&url).send().await.map_err(|e| {
            BashcrabError::Config(format!(
                "HF datasets-server request failed for `{dataset}` split `{split}`: {e}"
            ))
        })?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(BashcrabError::Config(format!(
                "HF datasets-server HTTP {status} for `{dataset}` split `{split}`: {body}. \
                 Pass a JSON/JSONL path or set $BASHCRAB_SWEBENCH_DATA instead."
            )));
        }
        let payload: Value = resp
            .json()
            .await
            .map_err(|e| BashcrabError::Config(format!("HF datasets-server JSON error: {e}")))?;
        let rows = payload
            .get("rows")
            .and_then(|r| r.as_array())
            .cloned()
            .unwrap_or_default();
        if rows.is_empty() {
            break;
        }
        let n = rows.len() as u64;
        for entry in &rows {
            let row = entry.get("row").unwrap_or(entry);
            if let Some(inst) = SwebenchInstance::from_hf_row(row) {
                out.push(inst);
            }
        }
        let total = payload
            .get("num_rows_total")
            .and_then(|v| v.as_u64())
            .unwrap_or(u64::MAX);
        offset += n;
        if offset >= total || n < page_len {
            break;
        }
    }
    if out.is_empty() {
        return Err(BashcrabError::Config(format!(
            "HF datasets-server returned 0 instances for `{dataset}` split `{split}`"
        )));
    }
    info!(count = out.len(), dataset, split, "loaded HF instances");
    Ok(out)
}

/// Read SWE-bench instances from a local Parquet file (G21).
pub fn load_instances_parquet_file(path: &Path) -> Result<Vec<SwebenchInstance>> {
    use parquet::file::reader::{FileReader, SerializedFileReader};
    use std::fs::File;

    let file = File::open(path)
        .map_err(|e| BashcrabError::Config(format!("open parquet {}: {e}", path.display())))?;
    let reader = SerializedFileReader::new(file)
        .map_err(|e| BashcrabError::Config(format!("parquet reader {}: {e}", path.display())))?;
    let schema = reader.metadata().file_metadata().schema_descr();
    let names: Vec<String> = (0..schema.num_columns())
        .map(|i| schema.column(i).name().to_string())
        .collect();

    let mut out = Vec::new();
    let row_iter = reader
        .get_row_iter(None)
        .map_err(|e| BashcrabError::Config(format!("parquet row iter: {e}")))?;
    for row in row_iter {
        let row = row.map_err(|e| BashcrabError::Config(format!("parquet row: {e}")))?;
        let mut map = serde_json::Map::new();
        for (i, name) in names.iter().enumerate() {
            if let Some(field) = row.get_column_iter().nth(i) {
                let v = parquet_field_to_json(field.1);
                map.insert(name.clone(), v);
            }
        }
        if let Some(inst) = SwebenchInstance::from_hf_row(&Value::Object(map)) {
            out.push(inst);
        }
    }
    if out.is_empty() {
        return Err(BashcrabError::Config(format!(
            "parquet file {} produced 0 instances (need instance_id + problem_statement columns)",
            path.display()
        )));
    }
    Ok(out)
}

fn parquet_field_to_json(field: &parquet::record::Field) -> Value {
    use parquet::record::Field;
    match field {
        Field::Null => Value::Null,
        Field::Bool(b) => Value::Bool(*b),
        Field::Byte(n) => json!(*n),
        Field::Short(n) => json!(*n),
        Field::Int(n) => json!(*n),
        Field::Long(n) => json!(*n),
        Field::UByte(n) => json!(*n),
        Field::UShort(n) => json!(*n),
        Field::UInt(n) => json!(*n),
        Field::ULong(n) => json!(*n),
        Field::Float(n) => json!(*n),
        Field::Double(n) => json!(*n),
        Field::Str(s) => Value::String(s.clone()),
        Field::Bytes(b) => Value::String(String::from_utf8_lossy(b.data()).into_owned()),
        other => Value::String(format!("{other:?}")),
    }
}

/// HF hub parquet listing fallback when datasets-server rows API fails.
pub async fn load_instances_hf_parquet(
    dataset: &str,
    split: &str,
) -> Result<Vec<SwebenchInstance>> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|e| BashcrabError::Environment(e.to_string()))?;

    // Hub API expects unescaped `owner/name` in the path.
    let api = format!("https://huggingface.co/api/datasets/{dataset}/parquet/default/{split}");
    let resp = client.get(&api).send().await.map_err(|e| {
        BashcrabError::Config(format!("HF hub parquet list failed for `{dataset}`: {e}"))
    })?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(BashcrabError::Config(format!(
            "HF hub parquet HTTP {status}: {body}"
        )));
    }
    let urls: Vec<String> = resp
        .json()
        .await
        .map_err(|e| BashcrabError::Config(format!("HF hub parquet JSON: {e}")))?;
    if urls.is_empty() {
        return Err(BashcrabError::Config(format!(
            "HF hub parquet returned no files for `{dataset}` split `{split}`"
        )));
    }

    let cache_root = dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("bashcrab")
        .join("datasets")
        .join(dataset.replace('/', "__"))
        .join(split);
    std::fs::create_dir_all(&cache_root)?;

    let mut out = Vec::new();
    for (i, url) in urls.iter().enumerate() {
        let dest = cache_root.join(format!("part-{i}.parquet"));
        if !dest.exists() {
            info!(%url, path = %dest.display(), "downloading HF parquet shard");
            let bytes = client
                .get(url)
                .send()
                .await
                .map_err(|e| BashcrabError::Config(format!("download parquet: {e}")))?
                .bytes()
                .await
                .map_err(|e| BashcrabError::Config(format!("download parquet body: {e}")))?;
            std::fs::write(&dest, &bytes)?;
        }
        out.extend(load_instances_parquet_file(&dest)?);
    }
    if out.is_empty() {
        return Err(BashcrabError::Config(format!(
            "HF hub parquet shards for `{dataset}`/`{split}` produced 0 instances"
        )));
    }
    // Also write a JSON cache for offline reuse.
    let json_cache = cache_root.join(format!("{split}.json"));
    if let Ok(text) = serde_json::to_string_pretty(&out) {
        let _ = std::fs::write(json_cache, text);
    }
    Ok(out)
}

/// Minimal query escaping (dataset ids are simple).
fn urlencoding_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b'/' => out.push_str("%2F"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn find_cached_dataset(subset: &str, resolved: &str, split: &str) -> Option<PathBuf> {
    let roots: Vec<PathBuf> = [
        std::env::var_os("BASHCRAB_SWEBENCH_DATA"),
        std::env::var_os("MSWEA_SWEBENCH_DATA"),
    ]
    .into_iter()
    .flatten()
    .map(PathBuf::from)
    .chain(dirs::cache_dir().map(|d| d.join("bashcrab").join("datasets")))
    .collect();

    let safe_resolved = resolved.replace('/', "__");
    let candidates = [
        format!("{subset}_{split}.json"),
        format!("{subset}_{split}.jsonl"),
        format!("{safe_resolved}_{split}.json"),
        format!("{safe_resolved}_{split}.jsonl"),
        format!("{subset}.json"),
        format!("{subset}.jsonl"),
    ];

    for root in roots {
        if root.is_file() {
            return Some(root);
        }
        for name in &candidates {
            let p = root.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Load a JSON array or JSONL file of instances.
pub fn load_instances_file(path: &Path) -> Result<Vec<SwebenchInstance>> {
    let text = std::fs::read_to_string(path)?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('[') {
        let instances: Vec<SwebenchInstance> = serde_json::from_str(trimmed)?;
        return Ok(instances);
    }
    // JSONL or single object
    if trimmed.starts_with('{') && !trimmed.contains('\n') {
        let one: SwebenchInstance = serde_json::from_str(trimmed)?;
        return Ok(vec![one]);
    }
    let mut out = Vec::new();
    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let inst: SwebenchInstance = serde_json::from_str(line).map_err(|e| {
            BashcrabError::Config(format!(
                "JSONL parse error in {} line {}: {e}",
                path.display(),
                lineno + 1
            ))
        })?;
        out.push(inst);
    }
    Ok(out)
}

/// Filter, optionally shuffle (seed 42), then slice — matching mini semantics.
///
/// Empty `filter_spec` keeps all instances. Regex uses Python `re.match`
/// semantics (anchored at start).
pub fn filter_instances(
    instances: &[SwebenchInstance],
    filter_spec: &str,
    slice_spec: &str,
    shuffle: bool,
) -> Result<Vec<SwebenchInstance>> {
    let mut instances = instances.to_vec();
    if shuffle {
        instances.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
        shuffle_seeded(&mut instances, 42);
    }

    let before_filter = instances.len();
    if !filter_spec.is_empty() {
        let re = Regex::new(filter_spec)
            .map_err(|e| BashcrabError::Config(format!("invalid --filter regex: {e}")))?;
        instances.retain(|inst| match_at_start(&re, &inst.instance_id));
        if instances.len() != before_filter {
            info!(
                "Instance filter: {} -> {} instances",
                before_filter,
                instances.len()
            );
        }
    }

    if !slice_spec.is_empty() {
        let before_slice = before_filter;
        instances = apply_slice(instances, slice_spec)?;
        if instances.len() != before_slice {
            info!(
                "Instance slice: {} -> {} instances",
                before_slice,
                instances.len()
            );
        }
    }
    Ok(instances)
}

fn match_at_start(re: &Regex, text: &str) -> bool {
    re.find(text).is_some_and(|m| m.start() == 0)
}

fn apply_slice(
    instances: Vec<SwebenchInstance>,
    slice_spec: &str,
) -> Result<Vec<SwebenchInstance>> {
    let parts: Vec<&str> = slice_spec.split(':').collect();
    if parts.is_empty() || parts.len() > 3 {
        return Err(BashcrabError::Config(format!(
            "invalid --slice `{slice_spec}` (expected start:stop[:step])"
        )));
    }
    let parse = |s: &str| -> Result<Option<isize>> {
        if s.is_empty() {
            Ok(None)
        } else {
            s.parse::<isize>()
                .map(Some)
                .map_err(|e| BashcrabError::Config(format!("invalid slice index `{s}`: {e}")))
        }
    };
    let start = parse(parts[0])?;
    let stop = if parts.len() > 1 {
        parse(parts[1])?
    } else {
        None
    };
    let step = if parts.len() > 2 {
        parse(parts[2])?.unwrap_or(1)
    } else {
        1
    };
    if step == 0 {
        return Err(BashcrabError::Config("slice step cannot be 0".into()));
    }

    let n = instances.len() as isize;
    let resolve = |idx: Option<isize>, default: isize| -> isize {
        match idx {
            None => default,
            Some(i) if i < 0 => (n + i).max(0),
            Some(i) => i.min(n),
        }
    };

    if step > 0 {
        let mut s = resolve(start, 0);
        let e = resolve(stop, n);
        s = s.clamp(0, n);
        let e = e.clamp(0, n);
        let mut out = Vec::new();
        let mut i = s;
        while i < e {
            if i >= 0 && (i as usize) < instances.len() {
                out.push(instances[i as usize].clone());
            }
            i += step;
        }
        Ok(out)
    } else {
        let mut s = resolve(start, n - 1);
        let e = resolve(stop, -n - 1);
        s = s.clamp(-1, n - 1);
        let mut out = Vec::new();
        let mut i = s;
        while i > e {
            if i >= 0 && (i as usize) < instances.len() {
                out.push(instances[i as usize].clone());
            }
            i += step;
        }
        Ok(out)
    }
}

/// Deterministic Fisher–Yates matching CPython `random.seed(seed); random.shuffle`.
fn shuffle_seeded<T>(items: &mut [T], seed: u64) {
    crate::utils::python_shuffle(items, seed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn inst(id: &str) -> SwebenchInstance {
        SwebenchInstance {
            instance_id: id.into(),
            problem_statement: "task".into(),
            image_name: None,
            docker_image: None,
            extra: HashMap::new(),
        }
    }

    #[test]
    fn dataset_aliases() {
        assert_eq!(resolve_dataset_path("lite"), "princeton-nlp/SWE-Bench_Lite");
        assert_eq!(
            resolve_dataset_path("_test"),
            "klieret/swe-bench-dummy-test-dataset"
        );
        assert_eq!(resolve_dataset_path("/tmp/x.json"), "/tmp/x.json");
    }

    #[test]
    fn filter_regex_and_slice() {
        let instances = vec![
            inst("django__test1"),
            inst("flask__test2"),
            inst("django__test3"),
            inst("django__test4"),
            inst("requests__test5"),
        ];
        let result = filter_instances(&instances, r"django__.*", "1:3", false).unwrap();
        assert_eq!(
            result
                .iter()
                .map(|i| i.instance_id.as_str())
                .collect::<Vec<_>>(),
            vec!["django__test3", "django__test4"]
        );
    }

    #[test]
    fn empty_filter_keeps_all() {
        let instances = vec![inst("a"), inst("b")];
        let result = filter_instances(&instances, "", "", false).unwrap();
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn shuffle_is_deterministic() {
        let instances: Vec<_> = (0..10)
            .map(|i| inst(&format!("repo{i:02}__test{i}")))
            .collect();
        let a = filter_instances(&instances, "", "", true).unwrap();
        let b = filter_instances(&instances, "", "", true).unwrap();
        assert_eq!(
            a.iter().map(|i| i.instance_id.clone()).collect::<Vec<_>>(),
            b.iter().map(|i| i.instance_id.clone()).collect::<Vec<_>>()
        );
        let original: Vec<_> = instances.iter().map(|i| i.instance_id.clone()).collect();
        let shuffled: Vec<_> = a.iter().map(|i| i.instance_id.clone()).collect();
        assert_ne!(original, shuffled);
    }

    #[test]
    fn shuffle_matches_cpython_random_seed_42() {
        // Oracle: python3 -c "import random; ids=sorted(...); random.seed(42); random.shuffle(ids)"
        let instances: Vec<_> = (0..10).map(|i| inst(&format!("id{i:03}"))).collect();
        let a = filter_instances(&instances, "", "", true).unwrap();
        let got: Vec<_> = a.iter().map(|i| i.instance_id.as_str()).collect();
        assert_eq!(
            got,
            vec![
                "id007", "id003", "id002", "id008", "id005", "id006", "id009", "id004", "id000",
                "id001"
            ]
        );
    }

    #[test]
    fn load_json_array_and_jsonl() {
        let dir = tempfile::tempdir().unwrap();
        let json_path = dir.path().join("a.json");
        std::fs::write(
            &json_path,
            r#"[{"instance_id":"x__1","problem_statement":"p"}]"#,
        )
        .unwrap();
        let loaded = load_instances_file(&json_path).unwrap();
        assert_eq!(loaded[0].instance_id, "x__1");

        let jsonl_path = dir.path().join("b.jsonl");
        std::fs::write(
            &jsonl_path,
            "{\"instance_id\":\"y__1\",\"problem_statement\":\"q\"}\n{\"instance_id\":\"y__2\",\"problem_statement\":\"r\"}\n",
        )
        .unwrap();
        let loaded = load_instances_file(&jsonl_path).unwrap();
        assert_eq!(loaded.len(), 2);
    }

    #[tokio::test]
    async fn hf_datasets_server_mock() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rows"))
            .and(query_param("dataset", "demo/ds"))
            .and(query_param("split", "test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rows": [{
                    "row": {
                        "instance_id": "org__repo-1",
                        "problem_statement": "fix me",
                        "image_name": "custom:tag",
                        "repo": "org/repo"
                    }
                }],
                "num_rows_total": 1,
                "num_rows_per_page": 100
            })))
            .mount(&server)
            .await;

        let rows_url = format!("{}/rows", server.uri());
        let loaded = load_instances_hf("demo/ds", "test", Some(&rows_url))
            .await
            .unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].instance_id, "org__repo-1");
        assert_eq!(loaded[0].image_name.as_deref(), Some("custom:tag"));
        assert_eq!(
            loaded[0].extra.get("repo").and_then(|v| v.as_str()),
            Some("org/repo")
        );
    }
}
