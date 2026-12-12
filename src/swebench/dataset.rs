//! Dataset aliases, JSON/JSONL loading, filter / slice / shuffle.

use crate::error::{BashcrabError, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tracing::info;

/// Mini-compatible dataset aliases → HuggingFace dataset ids (documentation /
/// cache key). Local JSON/JSONL paths are always preferred when `subset` is a
/// filesystem path.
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

/// One SWE-bench-style instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwebenchInstance {
    pub instance_id: String,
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

/// Load instances from a JSON array, JSONL file, or alias cache.
///
/// Resolution order:
/// 1. If `subset` is an existing file → load it (JSON array or JSONL).
/// 2. If `BASHCRAB_SWEBENCH_DATA` / `MSWEA_SWEBENCH_DATA` points at a file or
///    directory containing `{alias}_{split}.json` / `{hf_id}_{split}.json` → load.
/// 3. Otherwise error with guidance (HF `datasets` is Python-only; export JSON).
pub fn load_instances(subset: &str, split: &str) -> Result<Vec<SwebenchInstance>> {
    let as_path = PathBuf::from(subset);
    if as_path.is_file() {
        return load_instances_file(&as_path);
    }

    let resolved = resolve_dataset_path(subset);
    if let Some(cached) = find_cached_dataset(subset, &resolved, split) {
        info!(path = %cached.display(), "loading SWE-bench instances from cache");
        return load_instances_file(&cached);
    }

    Err(BashcrabError::Config(format!(
        "Cannot load SWE-bench subset `{subset}` (resolved `{resolved}`, split `{split}`). \
         Pass a JSON/JSONL file path, or place a cached export at \
         $BASHCRAB_SWEBENCH_DATA/{{alias}}_{split}.json. \
         HuggingFace `datasets` loading is not bundled in Rust; export instances to JSON first."
    )))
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

    // Python-like slicing for positive step (SWE-bench uses 0:5 style).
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

/// Deterministic Fisher–Yates shuffle with a simple LCG (seed 42 like mini).
fn shuffle_seeded<T>(items: &mut [T], seed: u64) {
    let mut state = seed;
    for i in (1..items.len()).rev() {
        // Numerical Recipes LCG
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        let j = (state as usize) % (i + 1);
        items.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
