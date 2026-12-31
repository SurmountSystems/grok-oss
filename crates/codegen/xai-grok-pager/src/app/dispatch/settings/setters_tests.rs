//! Dispatch `set_non_spacexsi_feature` must report grok-oss.toml save write failure.

use super::set_non_spacexsi_feature;
use crate::app::actions::Action;
use crate::app::agent::AgentId;
use crate::app::dispatch::router::dispatch;
use crate::app::dispatch::settings::ui::save_success_toast;
use crate::app::dispatch::tests::test_app_with_agent;
use crate::views::modal::ActiveModal;
use xai_grok_config_types::{
    GROK_OSS_TOML_FILENAME, NonSpaceXsiFeature, non_spacexsi_feature_compiled_in,
};

/// Dispatch `set_non_spacexsi_feature` must report a grok-oss.toml write failure.
/// `CompiledOut` cannot stand in: this test requires `--features anthropic,google,openrouter`.
#[test]
fn dispatch_set_non_spacexsi_feature_save_failure_is_reported() {
    for feature in NonSpaceXsiFeature::ALL {
        assert!(
            non_spacexsi_feature_compiled_in(feature),
            "{} must be compiled in so CompiledOut cannot stand in for a reported save write failure; run with --features anthropic,google,openrouter",
            feature.as_str()
        );
    }
    let dir = tempfile::tempdir().expect("isolated grok home");
    let _home = xai_dirs::set_thread_grok_home_for_tests(dir.path());
    let oss = dir.path().join(GROK_OSS_TOML_FILENAME);
    std::fs::create_dir_all(&oss).expect("block grok-oss.toml with a directory");

    let mut app = test_app_with_agent();
    let _ = dispatch(Action::OpenSettings, &mut app);
    if let Some(agent) = app.agents.get_mut(&AgentId(0)) {
        agent.toast = None;
    }
    let effects = set_non_spacexsi_feature(&mut app, "anthropic", false);

    let toast = app
        .agents
        .get(&AgentId(0))
        .and_then(|agent| agent.toast.as_ref())
        .map(|(msg, _)| msg.as_str());
    let persist_error =
        app.agents
            .get(&AgentId(0))
            .and_then(|agent| match agent.active_modal.as_ref() {
                Some(ActiveModal::Settings { state }) => state.persist_error().map(str::to_owned),
                _ => None,
            });
    let success = save_success_toast("anthropic", false);
    if toast == Some(success.as_str()) {
        panic!(
            "save write failure was swallowed; dispatch ignored Err and toasted {toast:?} (effects={effects:?})"
        );
    }
    let toast_reports =
        toast.is_some_and(|msg| msg.contains("Could not save") && msg.contains("anthropic"));
    let persist_reports = persist_error
        .as_deref()
        .is_some_and(|err| err.contains("Could not save") && err.contains("anthropic"));
    if !toast_reports && !persist_reports {
        panic!(
            "save write failure was swallowed; dispatch ignored Err (toast={toast:?}, persist_error={persist_error:?}, effects={effects:?})"
        );
    }
    assert!(
        oss.is_dir(),
        "a failed save must not replace the blocking directory with a grok-oss.toml file"
    );
}
