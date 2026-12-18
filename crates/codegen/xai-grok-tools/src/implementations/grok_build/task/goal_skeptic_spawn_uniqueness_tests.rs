//! Operator 2026-12-05: a later `goal achievement skeptic` must not stack on
//! an earlier live one. Accumulation of more than one live skeptic row is
//! the bug.

use super::{RunnerBehavior, harness, harness_with_options, request};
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

/// Issue 277: spawn wait returning success is the harness "exited" signal.
/// Uniqueness must not keep `goal achievement skeptic` occupied for a later
/// default-description spawn. Production ChannelSpawner does not set
/// `once_run`. A skeptic terminal without an own-report path leaves the child
/// in ListActive after that wait returns. Today uniqueness still matches that
/// occupancy and rejects the second spawn.
#[tokio::test]
async fn finished_goal_achievement_skeptic_releases_description_for_second_default_spawn() {
    let harness = harness_with_options(
        RunnerBehavior {
            omit_own_report: true,
            ..Default::default()
        },
        Default::default(),
    );
    let mut first = request("skeptic-finished-0", true);
    first.description = SKEPTIC.to_owned();
    let mut second = request("skeptic-finished-1", true);
    second.description = SKEPTIC.to_owned();
    let first_spawn = tokio::spawn({
        let backend = harness.backend.clone();
        async move { backend.spawn(first, None).await }
    });
    wait_until_running(&harness.backend, "skeptic-finished-0").await;
    let _ = harness.finish_one.send("skeptic-finished-0".into());
    let first_result = tokio::time::timeout(std::time::Duration::from_secs(2), first_spawn)
        .await
        .expect("first skeptic spawn wait must return after finish")
        .expect("first skeptic join")
        .expect("first skeptic transport");
    assert!(
        first_result.success,
        "first skeptic spawn wait returned without success: {first_result:?}"
    );

    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let second_spawn = tokio::spawn({
        let backend = harness.backend.clone();
        async move {
            let result = backend.spawn(second, None).await;
            let _ = done_tx.send(());
            result
        }
    });
    match tokio::time::timeout(std::time::Duration::from_millis(300), done_rx).await {
        Ok(_) => {
            let second_result = second_spawn.await.expect("second join").expect("transport");
            panic!(
                "finished goal achievement skeptic must release uniqueness for a second default spawn, got success={} cancelled={} error={:?}",
                second_result.success, second_result.cancelled, second_result.error
            );
        }
        Err(_) => {
            wait_until_running(&harness.backend, "skeptic-finished-1").await;
            let _ = harness.finish_one.send("skeptic-finished-1".into());
            let second_result =
                tokio::time::timeout(std::time::Duration::from_secs(2), second_spawn)
                    .await
                    .expect("second skeptic spawn wait must return after finish")
                    .expect("second join")
                    .expect("transport");
            assert!(
                second_result.success
                    || second_result
                        .error
                        .as_deref()
                        .is_none_or(|err| !err.contains(
                            "A live subagent already has description 'goal achievement skeptic'"
                        )),
                "second default spawn must not uniqueness-reject after the first spawn wait returned: {second_result:?}"
            );
        }
    }
    harness.actor.abort();
}

/// Issue 277: resume_from a live `goal achievement skeptic` must wait-and-join
/// that child. Today uniqueness matches the live description before resume
/// and rejects with `cancelled=false`. KEEP GREEN
/// `second_goal_achievement_skeptic_is_not_spawned_while_one_is_live` stays
/// the stray spawn with no resume_from.
#[tokio::test]
async fn resume_from_live_goal_achievement_skeptic_joins_instead_of_uniqueness_reject() {
    let harness = harness(false, std::time::Duration::from_secs(60));
    let mut first = request("skeptic-resume-0", true);
    first.description = SKEPTIC.to_owned();
    let mut second = request("skeptic-resume-1", true);
    second.description = SKEPTIC.to_owned();
    second.resume_from = Some("skeptic-resume-0".into());
    let first_spawn = tokio::spawn({
        let backend = harness.backend.clone();
        async move { backend.spawn(first, None).await }
    });
    wait_until_running(&harness.backend, "skeptic-resume-0").await;

    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let second_spawn = tokio::spawn({
        let backend = harness.backend.clone();
        async move {
            let result = backend.spawn(second, None).await;
            let _ = done_tx.send(());
            result
        }
    });
    match tokio::time::timeout(std::time::Duration::from_millis(300), done_rx).await {
        Ok(_) => {
            let second_result = second_spawn.await.expect("resume join").expect("transport");
            panic!(
                "resume from a live goal achievement skeptic must join, not uniqueness-reject immediately: success={} cancelled={} error={:?}",
                second_result.success, second_result.cancelled, second_result.error
            );
        }
        Err(_) => {
            let _ = harness.finish_one.send("skeptic-resume-0".into());
            let first_result = tokio::time::timeout(std::time::Duration::from_secs(2), first_spawn)
                .await
                .expect("first skeptic spawn wait must return after finish")
                .expect("first join")
                .expect("transport");
            assert!(
                first_result.success,
                "live skeptic must finish so resume can join: {first_result:?}"
            );
            let second_result =
                tokio::time::timeout(std::time::Duration::from_secs(2), second_spawn)
                    .await
                    .expect("resume must return after the live skeptic finishes")
                    .expect("resume join")
                    .expect("transport");
            assert!(
                second_result.success,
                "resume from a live goal achievement skeptic must join that child, got {second_result:?}"
            );
            assert!(
                second_result
                    .error
                    .as_deref()
                    .is_none_or(|err| !err.contains(
                        "A live subagent already has description 'goal achievement skeptic'"
                    )),
                "resume join must not uniqueness-reject: {second_result:?}"
            );
        }
    }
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
