//! Trajectory serialization compatible with mini-swe-agent-1.1.

use crate::model::Message;
use crate::{TRAJECTORY_FORMAT, VERSION};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

/// Full trajectory document saved as `.traj.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trajectory {
    pub info: TrajectoryInfo,
    pub messages: Vec<Message>,
    pub trajectory_format: String,
    /// Present on SWE-bench per-instance trajectories (mini compatibility).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrajectoryInfo {
    pub model_stats: ModelStats,
    pub config: Value,
    #[serde(default)]
    pub mini_version: String,
    /// Read older Bashcrab trajectories without adding a key to mini's wire format.
    #[serde(default, skip_serializing)]
    pub bashcrab_version: String,
    #[serde(default)]
    pub exit_status: String,
    #[serde(default)]
    pub submission: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModelStats {
    pub instance_cost: f64,
    pub api_calls: u64,
}

impl Trajectory {
    pub fn new(
        messages: Vec<Message>,
        cost: f64,
        api_calls: u64,
        agent_config: Value,
        model_info: Value,
        env_info: Value,
    ) -> Self {
        let last_extra = messages.last().map(|m| &m.extra);
        let exit_status = last_extra
            .and_then(|e| e.exit_status.clone())
            .unwrap_or_default();
        let submission = last_extra
            .and_then(|e| e.submission.clone())
            .unwrap_or_default();

        let mut config = json!({
            "agent": agent_config,
            "agent_type": "minisweagent.agents.default.DefaultAgent",
        });
        if let (Value::Object(cfg), Value::Object(m)) = (&mut config, model_info) {
            for (k, v) in m {
                cfg.insert(k, v);
            }
        }
        if let (Value::Object(cfg), Value::Object(e)) = (&mut config, env_info) {
            for (k, v) in e {
                cfg.insert(k, v);
            }
        }

        Self {
            info: TrajectoryInfo {
                model_stats: ModelStats {
                    instance_cost: cost,
                    api_calls,
                },
                config,
                mini_version: crate::MINI_VERSION.to_string(),
                bashcrab_version: VERSION.to_string(),
                exit_status,
                submission,
            },
            messages,
            trajectory_format: TRAJECTORY_FORMAT.to_string(),
            instance_id: None,
        }
    }

    pub fn save(&self, path: &Path) -> crate::error::Result<()> {
        self.save_with_extra(path, &[])
    }

    /// Save with deep-merged extra objects into `info` (G37).
    pub fn save_with_extra(&self, path: &Path, extra_dicts: &[Value]) -> crate::error::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut doc = serde_json::to_value(self)?;
        if let Value::Object(root) = &mut doc {
            if let Some(Value::Object(info)) = root.get_mut("info") {
                for extra in extra_dicts {
                    if let Value::Object(map) = extra {
                        for (k, v) in map {
                            deep_merge_json(
                                info.entry(k.clone()).or_insert(Value::Null),
                                v.clone(),
                            );
                        }
                    }
                }
            }
        }
        let text = serde_json::to_string_pretty(&doc)?;
        std::fs::write(path, text)?;
        Ok(())
    }
}

fn deep_merge_json(dst: &mut Value, src: Value) {
    match (dst, src) {
        (Value::Object(d), Value::Object(s)) => {
            for (k, v) in s {
                deep_merge_json(d.entry(k).or_insert(Value::Null), v);
            }
        }
        (d, s) => *d = s,
    }
}

/// Append-only checkpoints. Each line contains only newly completed messages
/// plus the current metadata. A torn final line can be discarded after a crash.
pub struct TrajectoryJournal {
    file: std::fs::File,
    saved_messages: usize,
}

impl TrajectoryJournal {
    pub fn create(path: &Path) -> crate::error::Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        Ok(Self {
            file: std::fs::File::create(path)?,
            saved_messages: 0,
        })
    }

    pub fn checkpoint(
        &mut self,
        metadata: &Trajectory,
        messages: &[Message],
    ) -> crate::error::Result<()> {
        use std::io::Write;
        #[derive(Serialize)]
        struct Record<'a> {
            from: usize,
            info: &'a TrajectoryInfo,
            trajectory_format: &'a str,
            messages: &'a [Message],
        }
        let from = self.saved_messages.min(messages.len());
        let record = Record {
            from,
            info: &metadata.info,
            trajectory_format: &metadata.trajectory_format,
            messages: &messages[from..],
        };
        let mut bytes = serde_json::to_vec(&record)?;
        bytes.push(b'\n');
        self.file.write_all(&bytes)?;
        self.saved_messages = messages.len();
        Ok(())
    }
}

impl Trajectory {
    /// Recover all complete checkpoints, ignoring only an incomplete final line.
    pub fn recover_journal(path: &Path) -> crate::error::Result<Self> {
        use std::io::BufRead;
        #[derive(Deserialize)]
        struct Record {
            from: usize,
            info: TrajectoryInfo,
            trajectory_format: String,
            messages: Vec<Message>,
        }
        let mut reader = std::io::BufReader::new(std::fs::File::open(path)?);
        let mut messages = Vec::new();
        let mut latest = None;
        loop {
            let mut bytes = Vec::new();
            if reader.read_until(b'\n', &mut bytes)? == 0 || bytes.last() != Some(&b'\n') {
                break;
            }
            let record: Record = serde_json::from_slice(&bytes)?;
            if record.from > messages.len() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "journal has a message gap",
                )
                .into());
            }
            messages.truncate(record.from);
            messages.extend(record.messages);
            latest = Some((record.info, record.trajectory_format));
        }
        let (info, trajectory_format) = latest.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "journal has no complete checkpoints",
            )
        })?;
        Ok(Self {
            info,
            messages,
            trajectory_format,
            instance_id: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Message;

    #[test]
    fn roundtrip_format_tag() {
        let t = Trajectory::new(
            vec![
                Message::system("hi"),
                Message::exit("done", "done", "Submitted"),
            ],
            0.05,
            2,
            json!({"step_limit": 0}),
            json!({"model": {}, "model_type": "x"}),
            json!({"environment": {}, "environment_type": "y"}),
        );
        assert_eq!(t.trajectory_format, "mini-swe-agent-1.1");
        assert_eq!(t.info.exit_status, "Submitted");
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(v["trajectory_format"], "mini-swe-agent-1.1");
    }
}
