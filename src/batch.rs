//! Batch / SWE-bench extension point.
//!
//! Shellfish's core loop is intentionally single-task. Batch evaluation
//! (SWE-bench, ProgramBench, custom suites) should sit *outside* the agent:
//!
//! 1. Load instances (HF dataset, JSONL, …).
//! 2. For each instance, build an [`crate::env::Environment`] (usually Docker
//!    with the instance image) and an [`crate::agent::DefaultAgent`] with
//!    [`crate::agent::PlainUi::yolo`].
//! 3. Call `agent.run(&instance.problem_statement)`.
//! 4. Collect `submission` from the exit extras into a `preds.json`-style map.
//!
//! Mini-swe-agent implements this in `mini-extra swebench`. A future
//! `shellfish bench` subcommand can follow the same pattern without changing
//! the agent core.
//!
//! ```ignore
//! // Sketch — not wired to a CLI yet:
//! for instance in instances {
//!     let env = DockerEnvironment::new(DockerEnvironmentConfig {
//!         image: instance.image.clone(),
//!         ..Default::default()
//!     }).await?;
//!     let mut agent = DefaultAgent::new(model.clone(), Arc::new(env), cfg.clone(), Box::new(PlainUi::yolo()));
//!     let result = agent.run(&instance.problem_statement).await?;
//!     preds.insert(instance.instance_id, result.get("submission").cloned().unwrap_or_default());
//! }
//! ```

/// Marker trait for future batch runners.
pub trait BatchRunner: Send {
    /// Human-readable name (e.g. "swebench").
    fn name(&self) -> &str;
}
