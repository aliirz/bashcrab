//! Batch evaluation entry points (SWE-bench, future ProgramBench).
//!
//! The agent core stays single-task. Batch orchestration lives in
//! [`crate::swebench`] and the `bashcrab-extra` binary:
//!
//! 1. Load instances (JSON/JSONL or cached alias export).
//! 2. Filter / slice / shuffle.
//! 3. For each instance, build an environment + yolo agent.
//! 4. Write mini-format `preds.json` and per-instance `.traj.json`.
//!
//! See `bashcrab-extra swebench --help`.

pub use crate::swebench::{
    filter_instances, get_swebench_docker_image_name, load_instances, run_swebench_batch,
    run_swebench_single, SwebenchBatchArgs, SwebenchInstance, SwebenchSingleArgs, DATASET_MAPPING,
};

/// Marker trait for future batch runners.
pub trait BatchRunner: Send {
    /// Human-readable name (e.g. "swebench").
    fn name(&self) -> &str;
}
