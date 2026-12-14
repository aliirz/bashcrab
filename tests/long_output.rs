use bashcrab::agent::long_output::{notice, persist, view};
use bashcrab::env::{Environment, LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::CommandOutput;

#[tokio::test]
async fn fifty_kb_output_is_preserved_and_pageable() {
    let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
    let text = (1..=1000)
        .map(|n| format!("{n:04} '{}\n", "x".repeat(44)))
        .collect::<String>();
    assert_eq!(text.len(), 51_000);
    let mut output = CommandOutput {
        output: text.clone(),
        returncode: 0,
        exception_info: String::new(),
        extra: Default::default(),
    };
    persist(&env, &mut output).await;
    let path = output.extra["full_output_path"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    assert!(view(&output).output.len() < 10_000);
    assert!(notice(&output).unwrap().contains("1000 lines; showing 1-"));
    let page = env
        .execute_command(&format!("sed -n '500,501p' '{path}'"))
        .await
        .unwrap();
    assert!(page.output.starts_with("0500 "));
    assert!(page.output.contains("0501 "));
    std::fs::remove_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
}
