//! Operator 2026-12-05: a later `goal achievement skeptic` must not stack on
//! an earlier live one. Accumulation of more than one live skeptic row is
//! the bug.

use super::{harness, request};
use crate::implementations::grok_build::task::backend::SubagentBackend;

const SKEPTIC: &str = "goal achievement skeptic";

async fn wait_until_running(
    backend: &crate::implementations::grok_build::task::backend::ChannelBackend,
    id: &str,
) {
    for _ in 0..64 {
        if backend
            .query(id, false, None)
            .await
            .is_some_and(|s| s.is_running())
        {
            return;
        }
        tokio::task::yield_now().await;
    }
}

/// A second `goal achievement skeptic` must not be spawned while one is
/// already live. Coordinator duplicate-job uniqueness includes that
/// reserved description. The screenshot contract is one live skeptic row.
/// More than one live skeptic row is the accumulation bug.
#[tokio::test]
async fn second_goal_achievement_skeptic_is_not_spawned_while_one_is_live() {
    let harness = harness(false, std::time::Duration::from_secs(60));
    let mut first = request("skeptic-first", true);
    first.description = SKEPTIC.to_owned();
    let _first_spawn = tokio::spawn({
        let backend = harness.backend.clone();
        async move { backend.spawn(first, None).await }
    });
    wait_until_running(&harness.backend, "skeptic-first").await;
    assert!(
        harness
            .backend
            .query("skeptic-first", false, None)
            .await
            .is_some_and(|s| s.is_running() && s.description == SKEPTIC),
        "first goal achievement skeptic must be live before the second spawn"
    );

    let mut second = request("skeptic-second", true);
    second.description = SKEPTIC.to_owned();
    let second_spawn = tokio::spawn({
        let backend = harness.backend.clone();
        async move { backend.spawn(second, None).await }
    });
    wait_until_running(&harness.backend, "skeptic-second").await;

    let first_snap = harness.backend.query("skeptic-first", false, None).await;
    let second_snap = harness.backend.query("skeptic-second", false, None).await;
    let live_count = [&first_snap, &second_snap]
        .into_iter()
        .filter(|snap| {
            snap.as_ref()
                .is_some_and(|s| s.is_running() && s.description == SKEPTIC)
        })
        .count();
    assert_eq!(
        live_count, 1,
        "accumulation of more than one live skeptic row is the bug (first={first_snap:?} second={second_snap:?})"
    );
    assert!(
        first_snap
            .as_ref()
            .is_some_and(|s| s.is_running() && s.description == SKEPTIC),
        "the first live goal achievement skeptic stays; the second is not spawned on top of it"
    );
    assert!(
        second_snap.as_ref().is_none_or(|s| !s.is_running()),
        "second goal achievement skeptic must not be spawned while one is live"
    );
    if second_snap.as_ref().is_none_or(|s| !s.is_running()) {
        let second_result =
            tokio::time::timeout(std::time::Duration::from_millis(200), second_spawn)
                .await
                .expect(
                    "rejected second skeptic spawn must reply without waiting for the first child",
                )
                .expect("join")
                .expect("lifecycle result");
        assert!(!second_result.success);
        assert!(second_result.error.is_some());
    }
    let _ = harness.finish.send(());
    harness.actor.abort();
}

const SUMMARIZER: &str = "goal summarizer";

/// A second `goal summarizer` must not be spawned while one is already live.
#[tokio::test]
async fn second_goal_summarizer_is_not_spawned_while_one_is_live() {
    let harness = harness(false, std::time::Duration::from_secs(60));
    let mut first = request("summarizer-first", true);
    first.description = SUMMARIZER.to_owned();
    let _first_spawn = tokio::spawn({
        let backend = harness.backend.clone();
        async move { backend.spawn(first, None).await }
    });
    wait_until_running(&harness.backend, "summarizer-first").await;
    assert!(
        harness
            .backend
            .query("summarizer-first", false, None)
            .await
            .is_some_and(|s| s.is_running() && s.description == SUMMARIZER),
        "first goal summarizer must be live before the second spawn"
    );

    let mut second = request("summarizer-second", true);
    second.description = SUMMARIZER.to_owned();
    let second_spawn = tokio::spawn({
        let backend = harness.backend.clone();
        async move { backend.spawn(second, None).await }
    });
    wait_until_running(&harness.backend, "summarizer-second").await;

    let first_snap = harness.backend.query("summarizer-first", false, None).await;
    let second_snap = harness
        .backend
        .query("summarizer-second", false, None)
        .await;
    let live_count = [&first_snap, &second_snap]
        .into_iter()
        .filter(|snap| {
            snap.as_ref()
                .is_some_and(|s| s.is_running() && s.description == SUMMARIZER)
        })
        .count();
    assert_eq!(
        live_count, 1,
        "accumulation of more than one live goal summarizer row is the bug (first={first_snap:?} second={second_snap:?})"
    );
    assert!(
        second_snap.as_ref().is_none_or(|s| !s.is_running()),
        "second goal summarizer must not be spawned while one is live"
    );
    if second_snap.as_ref().is_none_or(|s| !s.is_running()) {
        let second_result = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            second_spawn,
        )
        .await
        .expect("rejected second summarizer spawn must reply without waiting for the first child")
        .expect("join")
        .expect("lifecycle result");
        assert!(!second_result.success);
        assert!(second_result.error.is_some());
    }
    let _ = harness.finish.send(());
    harness.actor.abort();
}
