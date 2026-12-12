//! Oracle: mini environments extra + singularity config surface.
//! Live binary paths skip when `bwrap` / `singularity` absent (same as unit tests).

use bashcrab::env::{
    bubblewrap_available, BubblewrapEnvironmentConfig, ContreeEnvironmentConfig,
    RemoteEnvironmentConfig, SingularityEnvironmentConfig, DEFAULT_BASE_URL,
};

#[test]
fn bubblewrap_config_defaults_match_mini() {
    let c = BubblewrapEnvironmentConfig::default();
    assert_eq!(c.timeout, 30);
    assert_eq!(c.executable, "bwrap");
    assert!(c.wrapper_args.iter().any(|a| a == "--unshare-user-try"));
    assert!(c.wrapper_args.iter().any(|a| a == "--new-session"));
}

#[test]
fn singularity_config_defaults_match_mini() {
    let c = SingularityEnvironmentConfig::default();
    assert_eq!(c.timeout, 30);
    assert_eq!(c.sandbox_build_retries, 3);
    assert!(c.global_args.contains(&"--quiet".into()));
    assert!(c.exec_args.iter().any(|a| a == "--fakeroot"));
}

#[test]
fn remote_swerex_config_defaults() {
    let c = RemoteEnvironmentConfig::default();
    assert!(!c.host.is_empty());
    assert_eq!(c.timeout, 30);
    assert_eq!(c.startup_timeout, 60);
}

#[test]
fn contree_config_defaults_and_base_url() {
    let c = ContreeEnvironmentConfig::default();
    assert_eq!(c.timeout, 100);
    assert!(DEFAULT_BASE_URL.starts_with("http"));
}

#[test]
fn bubblewrap_available_false_for_missing_binary() {
    assert!(!bubblewrap_available("bwrap-definitely-missing-xyz-oracle"));
}
