//! Oracle: mini `tests/utils/test_serialize.py` + `tests/run/test_save.py`.
//! G25/G37 — trajectory shape, deep-merge extras, *_type naming, no api_key leak.

use bashcrab::env::{Environment, LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{CostTracking, OpenRouterConfig, OpenRouterModel};
use bashcrab::trajectory::Trajectory;
use bashcrab::Model;
use serde_json::json;
use tempfile::tempdir;

#[test]
fn trajectory_info_config_type_keys() {
    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        api_key: Some("secret-should-not-appear".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        ..Default::default()
    })
    .unwrap();
    let t = Trajectory::new(
        vec![
            bashcrab::Message::system("sys"),
            bashcrab::Message::exit("done", "sub", "Submitted"),
        ],
        0.01,
        1,
        json!({"step_limit": 3, "mode": "yolo"}),
        model.serialize_info(),
        LocalEnvironment::new(LocalEnvironmentConfig::default()).serialize_info(),
    );
    let v = serde_json::to_value(&t).unwrap();
    use std::collections::BTreeSet;
    let keys = |v: &serde_json::Value| -> BTreeSet<String> {
        v.as_object().unwrap().keys().cloned().collect()
    };
    assert_eq!(
        keys(&v["info"]),
        [
            "config",
            "exit_status",
            "mini_version",
            "model_stats",
            "submission"
        ]
        .map(String::from)
        .into()
    );
    assert_eq!(
        keys(&v["info"]["config"]["environment"]),
        ["cwd", "env", "timeout"].map(String::from).into()
    );
    assert_eq!(v["trajectory_format"], "mini-swe-agent-1.1");
    assert_eq!(
        v["info"]["config"]["agent_type"],
        "minisweagent.agents.default.DefaultAgent"
    );
    assert!(
        v["info"]["config"]["model_type"]
            .as_str()
            .unwrap_or("")
            .contains("OpenRouter"),
        "model_type missing: {}",
        v["info"]["config"]
    );
    assert_eq!(
        v["info"]["config"]["environment_type"],
        "minisweagent.environments.local.LocalEnvironment"
    );
    let s = v.to_string();
    assert!(!s.contains("secret-should-not-appear"));
}

#[test]
fn save_with_extra_deep_merges_into_info() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("x.traj.json");
    let t = Trajectory::new(
        vec![bashcrab::Message::exit("e", "", "Submitted")],
        0.0,
        0,
        json!({"step_limit": 1}),
        json!({"model": {}, "model_type": "m"}),
        json!({"environment": {}, "environment_type": "e"}),
    );
    t.save_with_extra(
        &path,
        &[json!({
            "benchmark": {"name": "oracle", "score": 1},
            "model_stats": {"api_calls": 99}
        })],
    )
    .unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(v["info"]["benchmark"]["name"], "oracle");
    assert_eq!(v["info"]["benchmark"]["score"], 1);
    // deep-merge into existing model_stats should override api_calls but keep instance_cost
    assert_eq!(v["info"]["model_stats"]["api_calls"], 99);
    assert!(v["info"]["model_stats"].get("instance_cost").is_some());
}

#[test]
fn recursive_yaml_merge_lists_override() {
    use bashcrab::config::recursive_merge_yaml;
    let mut base: serde_yaml::Value = serde_yaml::from_str("a:\n  list: [1, 2]\n  x: 1\n").unwrap();
    let over: serde_yaml::Value = serde_yaml::from_str("a:\n  list: [9]\n  y: 2\n").unwrap();
    recursive_merge_yaml(&mut base, over);
    let a = base.get("a").unwrap();
    assert_eq!(a.get("x").and_then(|v| v.as_i64()), Some(1));
    assert_eq!(a.get("y").and_then(|v| v.as_i64()), Some(2));
    let list = a.get("list").unwrap().as_sequence().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].as_i64(), Some(9));
}
