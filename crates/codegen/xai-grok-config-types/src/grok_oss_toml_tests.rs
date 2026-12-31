use super::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct IsolatedGrokHome {
    dir: PathBuf,
    _guard: xai_dirs::ThreadGrokHomeGuard,
}

impl IsolatedGrokHome {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "grok-oss-toml-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create isolated grok home");
        let guard = xai_dirs::set_thread_grok_home_for_tests(&dir);
        Self { dir, _guard: guard }
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for IsolatedGrokHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn assert_no_byok_keys(text: &str) {
    let lower = text.to_ascii_lowercase();
    assert!(
        !lower.contains("openai") && !lower.contains("ollama") && !lower.contains("bedrock"),
        "BYOK providers must not be grok-oss.toml feature keys: {text}"
    );
}

#[test]
fn grok_oss_toml_runtime_toggles_default_on_when_compiled_in() {
    let home = IsolatedGrokHome::new();
    let loaded = load_grok_oss_toml().expect("missing grok-oss.toml defaults on");
    assert!(loaded.anthropic);
    assert!(loaded.google);
    assert!(loaded.openrouter);
    let defaults = GrokOssToml::default();
    assert!(defaults.anthropic && defaults.google && defaults.openrouter);

    for feature in NonSpaceXsiFeature::ALL {
        if non_spacexsi_feature_compiled_in(feature) {
            assert!(
                non_spacexsi_feature_runtime_enabled(feature),
                "{} must be on when compiled in and not toggled off",
                feature.as_str()
            );
            require_non_spacexsi_feature(feature)
                .unwrap_or_else(|_| panic!("{} compiled in and default on", feature.as_str()));
        }
    }

    std::fs::write(home.path().join(GROK_OSS_TOML_FILENAME), "").expect("empty file");
    let empty = load_grok_oss_toml().expect("empty grok-oss.toml defaults on");
    assert!(empty.anthropic && empty.google && empty.openrouter);

    std::fs::write(home.path().join(GROK_OSS_TOML_FILENAME), "google = false\n")
        .expect("partial grok-oss.toml");
    let partial = load_grok_oss_toml().expect("missing keys default on");
    assert!(partial.anthropic);
    assert!(!partial.google);
    assert!(partial.openrouter);
}

#[test]
fn grok_oss_toml_runtime_off_is_fail_closed_no_silent_fallback() {
    let home = IsolatedGrokHome::new();
    let off = GrokOssToml {
        anthropic: false,
        google: false,
        openrouter: false,
    };
    save_grok_oss_toml(&off).expect("persist runtime off");
    assert!(home.path().join(GROK_OSS_TOML_FILENAME).is_file());
    assert!(!home.path().join("config.toml").exists());

    for feature in NonSpaceXsiFeature::ALL {
        assert!(
            !non_spacexsi_feature_runtime_enabled(feature),
            "{} must be unavailable when grok-oss.toml sets it false",
            feature.as_str()
        );
        let err = require_non_spacexsi_feature(feature).expect_err("fail closed when off");
        assert_eq!(err.feature(), feature);
        assert!(
            err.silent_fallback_provider().is_none(),
            "{} must not fall back to another provider",
            feature.as_str()
        );
        match err {
            NonSpaceXsiFeatureDisabled::RuntimeOff(_) => {
                assert!(non_spacexsi_feature_compiled_in(feature));
            }
            NonSpaceXsiFeatureDisabled::CompiledOut(_) => {
                assert!(!non_spacexsi_feature_compiled_in(feature));
            }
        }
    }
}

#[test]
fn compiled_out_feature_cannot_be_enabled_at_runtime() {
    let _home = IsolatedGrokHome::new();
    let on = GrokOssToml {
        anthropic: true,
        google: true,
        openrouter: true,
    };
    save_grok_oss_toml(&on).expect("persist runtime true");
    let _ = set_non_spacexsi_feature_runtime(NonSpaceXsiFeature::Anthropic, true);
    let _ = set_non_spacexsi_feature_runtime(NonSpaceXsiFeature::Google, true);
    let _ = set_non_spacexsi_feature_runtime(NonSpaceXsiFeature::OpenRouter, true);

    for feature in NonSpaceXsiFeature::ALL {
        assert!(
            !feature_runtime_enabled_at(feature, false),
            "{} must stay unavailable when compiled out even if grok-oss.toml is true",
            feature.as_str()
        );
        let err = require_non_spacexsi_feature_at(feature, false, true)
            .expect_err("compiled out cannot be required");
        assert!(matches!(err, NonSpaceXsiFeatureDisabled::CompiledOut(_)));
        assert!(err.silent_fallback_provider().is_none());
        assert!(!non_spacexsi_feature_runtime_enabled_if_compiled_out(
            feature
        ));
    }

    for feature in NonSpaceXsiFeature::ALL {
        if !non_spacexsi_feature_compiled_in(feature) {
            assert!(!non_spacexsi_feature_runtime_enabled(feature));
            let err = require_non_spacexsi_feature(feature).expect_err("compiled out");
            assert!(matches!(err, NonSpaceXsiFeatureDisabled::CompiledOut(_)));
        }
    }
}

#[test]
fn config_toml_has_no_fork_only_provider_toggles() {
    assert_eq!(GROK_OSS_TOML_FILENAME, "grok-oss.toml");
    assert_ne!(GROK_OSS_TOML_FILENAME, "config.toml");

    for spec in crate::FEATURES {
        assert_ne!(spec.key, "anthropic");
        assert_ne!(spec.key, "google");
        assert_ne!(spec.key, "openrouter");
        let path = spec.path.to_ascii_lowercase();
        assert!(
            !path.contains("anthropic") && !path.contains("google") && !path.contains("openrouter"),
            "config.toml [features] must not own fork-only provider toggles: {}",
            spec.path
        );
    }

    let home = IsolatedGrokHome::new();
    std::fs::write(
        home.path().join("config.toml"),
        r#"
anthropic = false
google = false
openrouter = false
[features]
anthropic = false
google = false
openrouter = false
"#,
    )
    .expect("write config.toml bait");

    let loaded = load_grok_oss_toml().expect("config.toml must not feed grok-oss.toml");
    assert!(loaded.anthropic && loaded.google && loaded.openrouter);

    let saved = GrokOssToml {
        anthropic: false,
        google: true,
        openrouter: true,
    };
    save_grok_oss_toml(&saved).expect("save grok-oss.toml");
    let oss_path = home.path().join(GROK_OSS_TOML_FILENAME);
    assert!(oss_path.is_file());
    let oss = std::fs::read_to_string(&oss_path).expect("read grok-oss.toml");
    assert!(oss.contains("anthropic"));
    assert_no_byok_keys(&oss);
    let config = std::fs::read_to_string(home.path().join("config.toml")).expect("config.toml");
    assert!(config.contains("anthropic = false"));
    assert_eq!(grok_oss_toml_path().as_deref(), Some(oss_path.as_path()));

    let serialized = toml::to_string(&GrokOssToml::default()).expect("serialize defaults");
    assert_no_byok_keys(&serialized);

    std::fs::write(
        home.path().join(GROK_OSS_TOML_FILENAME),
        "openai = true\nollama = true\nbedrock = true\nanthropic = true\n",
    )
    .expect("unknown BYOK keys must not become toggles");
    let ignored = load_grok_oss_toml().expect("unknown keys are ignored");
    assert!(ignored.anthropic && ignored.google && ignored.openrouter);
    assert!(NonSpaceXsiFeature::from_name("openai").is_none());
}

#[test]
fn grok_oss_toml_under_grok_home_is_sandbox_protected() {
    use xai_grok_config::TRUST_BOUNDARY_FILENAMES;
    use xai_grok_sandbox::command::GitConfigEnv;
    use xai_grok_sandbox::command::canonical::ServedRoot;
    use xai_grok_sandbox::command::protected::{
        GROK_HOME_PROTECTED_NAMES, ProtectedInputs, floor, is_protected,
    };

    assert_eq!(GROK_OSS_TOML_FILENAME, "grok-oss.toml");
    assert_ne!(GROK_OSS_TOML_FILENAME, USER_CONFIG_FILENAME);
    assert!(!TRUST_BOUNDARY_FILENAMES.contains(&GROK_OSS_TOML_FILENAME));
    assert!(
        GROK_HOME_PROTECTED_NAMES
            .iter()
            .all(|name| *name != USER_CONFIG_FILENAME)
    );

    let ws = Path::new("/opt/ws-fixture/ws");
    let grok_home = Path::new("/opt/ws-fixture/u/.grok");
    let user_home = Path::new("/opt/ws-fixture/u");
    let git_env = GitConfigEnv {
        config_global: None,
        xdg_config_home: None,
    };
    let served = ServedRoot::pin(ws);
    let inputs = ProtectedInputs {
        workspace_root: &served,
        grok_home,
        user_home: Some(user_home),
        control_socket_dir: Path::new("/run/grok/ctl"),
        git_env: &git_env,
    };
    let floor = floor(&inputs);
    let oss = grok_home.join(GROK_OSS_TOML_FILENAME);
    assert!(
        is_protected(&oss, &floor),
        "sandbox floor must deny writes to $GROK_HOME/grok-oss.toml"
    );
    assert!(is_protected(&grok_home.join(USER_CONFIG_FILENAME), &floor));
}

#[test]
fn grok_oss_toml_parse_error_is_fail_closed() {
    let home = IsolatedGrokHome::new();
    std::fs::write(
        home.path().join(GROK_OSS_TOML_FILENAME),
        "anthropic = \"nope\"\n",
    )
    .expect("write invalid grok-oss.toml");
    assert!(load_grok_oss_toml().is_err());
    for feature in NonSpaceXsiFeature::ALL {
        assert!(
            !non_spacexsi_feature_runtime_enabled(feature),
            "{} must stay unavailable when grok-oss.toml cannot be parsed",
            feature.as_str()
        );
        let err = require_non_spacexsi_feature(feature).expect_err("fail closed on parse error");
        assert!(err.silent_fallback_provider().is_none());
    }
}

#[test]
fn grok_oss_toml_save_failure_is_reported() {
    let home = IsolatedGrokHome::new();
    for feature in NonSpaceXsiFeature::ALL {
        assert!(
            non_spacexsi_feature_compiled_in(feature),
            "{} must be compiled in so CompiledOut cannot stand in for a reported save write failure; run with --features anthropic,google,openrouter",
            feature.as_str()
        );
    }

    let oss = home.path().join(GROK_OSS_TOML_FILENAME);
    std::fs::create_dir_all(&oss).expect("block grok-oss.toml with a directory");

    let attempted = GrokOssToml {
        anthropic: false,
        google: false,
        openrouter: false,
    };
    let save_err = save_grok_oss_toml(&attempted)
        .expect_err("the fixture must make save_grok_oss_toml fail the write");
    assert_ne!(
        save_err.kind(),
        std::io::ErrorKind::NotFound,
        "save failure must be a write error, not a missing GROK_HOME"
    );

    match set_non_spacexsi_feature_runtime(NonSpaceXsiFeature::Anthropic, false) {
        Ok(file) => panic!("save write failure was swallowed; persist returned Ok({file:?})"),
        Err(SetNonSpaceXsiFeatureError::Save(_)) => {}
        Err(other) => {
            panic!("save write failure must be SetNonSpaceXsiFeatureError::Save, not {other:?}")
        }
    }
    assert!(
        oss.is_dir(),
        "a failed save must not replace the blocking directory with a grok-oss.toml file"
    );
}
