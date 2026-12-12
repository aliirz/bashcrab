//! Oracle: mini `tests/config/test_init.py` (+ template smoke).
//! G25 — config parse, layered merge, key=value overlays.

use bashcrab::config::AppConfig;
use bashcrab::env::uname_vars;
use bashcrab::template::strict_env;
use serde_json::Value;
use std::path::PathBuf;
use tempfile::tempdir;

#[test]
fn builtin_default_and_mini_configs_parse() {
    let def = AppConfig::builtin_default();
    assert!(def.agent.system_template.contains("bash") || !def.agent.system_template.is_empty());
    assert!(def.agent.instance_template.contains("{{task}}"));
    assert_eq!(def.agent.cost_limit, 0.0);

    for name in ["mini.yaml", "mini_textbased.yaml", "default.yaml"] {
        let cfg = AppConfig::load_layered(&[PathBuf::from(name)]).expect(name);
        assert!(
            cfg.agent.instance_template.contains("{{task}}"),
            "{name} missing {{{{task}}}}"
        );
    }
}

#[test]
fn layered_merge_yaml_files_preserve_siblings() {
    let dir = tempdir().unwrap();
    let base = dir.path().join("base.yaml");
    let over = dir.path().join("over.yaml");
    std::fs::write(
        &base,
        "agent:\n  step_limit: 5\n  cost_limit: 1.0\nmodel:\n  model_name: a/b\n",
    )
    .unwrap();
    std::fs::write(
        &over,
        "agent:\n  step_limit: 0\nmodel:\n  model_kwargs:\n    temperature: 0.2\n",
    )
    .unwrap();
    let cfg = AppConfig::load_layered(&[base, over]).unwrap();
    assert_eq!(cfg.agent.step_limit, 0);
    assert_eq!(cfg.agent.cost_limit, 1.0);
    assert_eq!(cfg.model.model_name.as_deref(), Some("a/b"));
    assert_eq!(
        cfg.model
            .model_kwargs
            .get("temperature")
            .and_then(|v| v.as_f64()),
        Some(0.2)
    );
}

#[test]
fn key_value_spec_sets_leaf() {
    let cfg = AppConfig::from_key_value_spec("agent.step_limit=9").unwrap();
    assert_eq!(cfg.agent.step_limit, 9);
}

#[test]
fn instance_template_renders_with_uname_vars() {
    let cfg = AppConfig::builtin_default();
    let mut env = strict_env();
    env.add_template("instance", &cfg.agent.instance_template)
        .unwrap();
    let tmpl = env.get_template("instance").unwrap();

    let mut ctx = serde_json::Map::new();
    ctx.insert("task".into(), Value::String("fix the adder".into()));
    for (k, v) in uname_vars() {
        ctx.insert(k, v);
    }
    // Config also exposes step_limit etc. via agent templates in real runs;
    // builtin instance only needs task + uname fields.
    let rendered = tmpl.render(Value::Object(ctx)).unwrap();
    assert!(rendered.contains("fix the adder"));
    assert!(
        rendered.contains("Linux") || rendered.contains("Darwin"),
        "system_information should include OS: {rendered}"
    );
}

#[test]
fn g36_uname_release_and_version_match_platform_uname() {
    // Mini uses platform.uname() on every OS — release/version must be real
    // on Linux *and* Darwin (macOS CI), not the Linux-only /proc fallback.
    let vars = uname_vars();
    let system = vars.get("system").and_then(|v| v.as_str()).unwrap_or("");
    let release = vars.get("release").and_then(|v| v.as_str()).unwrap_or("");
    let version = vars.get("version").and_then(|v| v.as_str()).unwrap_or("");
    let machine = vars.get("machine").and_then(|v| v.as_str()).unwrap_or("");
    assert!(
        system == "Linux" || system == "Darwin" || !system.is_empty(),
        "system={system}"
    );
    assert_ne!(release, "unknown", "release={release}");
    assert!(!release.is_empty(), "release empty");
    assert_ne!(version, "unknown", "version={version}");
    assert!(!version.is_empty(), "version empty");
    assert!(!machine.is_empty(), "machine empty");
    // Cross-check against the same `uname` CLI mini's platform.uname() wraps.
    let expected_release = std::process::Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if !expected_release.is_empty() {
        assert_eq!(release, expected_release, "release must match `uname -r`");
    }
}
