//! Native OpenCode ACP is a first-class `ApiBackend` next to Chat Completions,
//! Responses, and Messages. Existing wire names must keep today's meaning.
//! GitHub #373.

use xai_grok_sampling_types::{ApiBackend, SamplingConfig};

#[test]
fn opencode_acp_config_is_backward_compatible_with_existing_backends() {
    assert_eq!(ApiBackend::default(), ApiBackend::ChatCompletions);
    assert_eq!(
        SamplingConfig::default().api_backend,
        ApiBackend::ChatCompletions
    );

    let chat: ApiBackend = serde_json::from_str("\"chat_completions\"").unwrap();
    let responses: ApiBackend = serde_json::from_str("\"responses\"").unwrap();
    assert_eq!(chat, ApiBackend::ChatCompletions);
    assert_eq!(responses, ApiBackend::Responses);
    assert_eq!(
        serde_json::to_string(&ApiBackend::ChatCompletions).unwrap(),
        "\"chat_completions\""
    );
    assert_eq!(
        serde_json::to_string(&ApiBackend::Responses).unwrap(),
        "\"responses\""
    );

    #[cfg(feature = "anthropic")]
    {
        let messages: ApiBackend = serde_json::from_str("\"messages\"").unwrap();
        assert_eq!(messages, ApiBackend::Messages);
        assert_eq!(
            serde_json::to_string(&ApiBackend::Messages).unwrap(),
            "\"messages\""
        );
    }

    #[cfg(feature = "google")]
    {
        let opencode: ApiBackend = serde_json::from_str("\"opencode_acp\"")
            .expect("opencode_acp is a distinct named backend, not an alias of chat_completions");
        assert_ne!(opencode, ApiBackend::ChatCompletions);
        assert_ne!(opencode, ApiBackend::Responses);
        #[cfg(feature = "anthropic")]
        assert_ne!(opencode, ApiBackend::Messages);
        assert_eq!(
            serde_json::to_string(&opencode).unwrap(),
            "\"opencode_acp\""
        );
        assert_eq!(
            serde_json::from_str::<ApiBackend>("\"opencode\"")
                .expect("opencode aliases opencode_acp"),
            opencode
        );
    }

    assert!(
        serde_json::from_str::<ApiBackend>("\"gemini\"").is_err(),
        "Gemini is not an ApiBackend alias; OpenCode ACP must not silently become Chat Completions"
    );
    assert!(
        serde_json::from_str::<ApiBackend>("\"spacexai\"").is_err(),
        "SpaceXAI / xAI is not an ApiBackend alias; never switch providers by renaming"
    );
}
