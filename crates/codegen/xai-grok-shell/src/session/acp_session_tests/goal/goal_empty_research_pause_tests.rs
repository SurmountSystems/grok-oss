//! Empty research file must not pause a /goal (issue 234).

use super::super::GoalSetupOutcome;
use super::make_planner_actor;
use super::plan_path_from_prompt;
use std::sync::{Arc, Mutex};
use xai_grok_tools::implementations::grok_build::task::types::{SubagentEvent, SubagentResult};

async fn run_without_research(create_empty_file: bool) {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<SubagentEvent>();
            let descriptions = Arc::new(Mutex::new(Vec::<String>::new()));
            let descriptions_task = Arc::clone(&descriptions);
            let research_files = Arc::new(Mutex::new(Vec::<String>::new()));
            let research_files_task = Arc::clone(&research_files);
            tokio::task::spawn_local(async move {
                while let Some(ev) = rx.recv().await {
                    let SubagentEvent::Spawn(req) = ev else {
                        continue;
                    };
                    descriptions_task
                        .lock()
                        .expect("descriptions")
                        .push(req.description.clone());
                    if req.prompt.contains("ROLE: research.")
                        && let Some(path) = plan_path_from_prompt(&req.prompt)
                    {
                        if create_empty_file {
                            let file = std::path::PathBuf::from(&path);
                            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                            std::fs::write(&file, b"").unwrap();
                        }
                        research_files_task
                            .lock()
                            .expect("research files")
                            .push(path);
                    }
                    let result = SubagentResult {
                        success: true,
                        output: Arc::from("Done"),
                        subagent_id: req.id.clone(),
                        child_session_id: req.id.clone(),
                        ..Default::default()
                    };
                    let _ = req.result_tx.send(result);
                }
            });

            let (actor, _tmp) = make_planner_actor(Some(tx), true).await;
            let objective = "keep going through the list and fix the requested issues";
            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                actor.setup_goal(objective, None),
            )
            .await
            .expect("/goal setup must finish");

            let files = research_files.lock().expect("research files").clone();
            assert!(!files.is_empty(), "the research role must run");
            let research = std::path::Path::new(&files[0]);
            assert!(
                research
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("research"),
                "the file is the research notes: {}",
                files[0]
            );

            let snap = actor.goal_tracker.lock().snapshot().cloned().unwrap();
            assert_eq!(
                snap.status,
                crate::session::goal_tracker::GoalStatus::Active,
                "empty or missing research must not pause the goal; pause={:?}",
                snap.pause_message
            );
            assert!(
                snap.pause_message.is_none(),
                "must not store a pause, got {:?}",
                snap.pause_message
            );
            let GoalSetupOutcome::Inference { reminder } = outcome else {
                match outcome {
                    GoalSetupOutcome::Message(message) => {
                        panic!("the goal must continue the requested work, got: {message}")
                    }
                    GoalSetupOutcome::Inference { .. } => unreachable!(),
                }
            };
            assert!(!reminder.contains("No plan was produced"), "{reminder}");
            assert!(!reminder.contains("/goal resume"), "{reminder}");
            assert!(
                snap.plan_file.is_none(),
                "failing closed does not invent a plan"
            );
            assert!(
                snap.history.iter().any(|entry| {
                    matches!(
                        entry.event,
                        crate::session::goal_tracker::GoalEvent::PlanningFailed
                    ) && entry.detail.as_deref()
                        == Some(
                            crate::session::events::GoalPlannerFailClosedReason::MissingPlan
                                .as_const_str(),
                        )
                }),
                "the planner still records a fail-closed missing plan: {:?}",
                snap.history
            );
            assert_eq!(
                *descriptions.lock().expect("descriptions"),
                vec!["goal research specialist".to_string()],
                "the planner is not retried"
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn empty_research_file_does_not_pause_the_goal_and_the_goal_keeps_going() {
    run_without_research(true).await;
}

#[tokio::test(flavor = "current_thread")]
async fn missing_research_file_does_not_pause_the_goal_and_the_goal_keeps_going() {
    run_without_research(false).await;
}
