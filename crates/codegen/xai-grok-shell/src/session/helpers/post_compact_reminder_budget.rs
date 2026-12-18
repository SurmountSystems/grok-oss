//! C5: post-compact reminder must cap completed nested agents and skills.
#![cfg(test)]

use super::compaction_context::{
    CompactionStateContext, RunningSubagentSummary, to_system_reminder_sync,
};
use xai_grok_tools::implementations::skills::types::SkillInfo;

fn empty_ctx() -> CompactionStateContext {
    CompactionStateContext {
        cwd_generation: 0,
        destination_project_instructions: None,
        running_subagents: vec![],
        completed_subagents: vec![],
        recent_messages: vec![],
        last_user_query: None,
        agent_edited_paths: vec![],
        running_tasks: vec![],
        connected_mcp_servers: vec![],
        todos: vec![],
        agent_message_anchor: None,
        images: Default::default(),
        scheduled_loops: vec![],
        workflows: vec![],
        workflow_tool_name: None,
    }
}

fn completed(i: usize) -> RunningSubagentSummary {
    RunningSubagentSummary {
        subagent_id: format!("c5-done-{i:02}"),
        subagent_type: "explore".into(),
        description: format!("finished task {i:02}"),
        elapsed_ms: 1_000,
    }
}

fn skill(i: usize) -> SkillInfo {
    SkillInfo {
        name: format!("c5-skill-{i:02}"),
        description: format!("does thing {i:02}"),
        path: format!("/skills/c5-skill-{i:02}/SKILL.md"),
        ..SkillInfo::default()
    }
}

/// After compact, do not dump the full completed-subagent list or skill catalog.
/// Keep the latest completed nested agents and a capped skill listing.
#[test]
fn post_compact_reminder_caps_completed_subagents_and_skills() {
    let completed_count = 10;
    let skill_count = 20;
    let keep_completed = 3;
    let keep_skills = 8;

    let mut ctx = empty_ctx();
    ctx.completed_subagents = (0..completed_count).map(completed).collect();
    let skills: Vec<SkillInfo> = (0..skill_count).map(skill).collect();

    let text = to_system_reminder_sync(&ctx, &[], &skills, None, None, None)
        .expect("post-compact reminder must render when completed nested agents and skills exist");

    let omitted_completed = completed_count - keep_completed;
    let omitted_skills = skill_count - keep_skills;

    for i in 0..completed_count {
        let id = format!("c5-done-{i:02}");
        if i >= completed_count - keep_completed {
            assert!(
                text.contains(&format!("- \"{id}\":")),
                "latest completed nested agent {id} must stay for resume_from: {text}"
            );
        } else {
            assert!(
                !text.contains(&format!("- \"{id}\":")),
                "earlier completed nested agent {id} must be omitted after compact: {text}"
            );
        }
    }
    assert!(
        text.contains(&format!(
            "... and {omitted_completed} earlier completed nested agents omitted after compact"
        )),
        "completed-subagent cap must name how many were omitted: {text}"
    );

    for i in 0..skill_count {
        let name = format!("c5-skill-{i:02}");
        if i < keep_skills {
            assert!(
                text.contains(&name),
                "capped skill listing must keep {name}: {text}"
            );
        } else {
            assert!(
                !text.contains(&name),
                "skill {name} must not dump after compact: {text}"
            );
        }
    }
    assert!(
        text.contains(&format!(
            "... and {omitted_skills} more skills omitted after compact"
        )),
        "skill cap must name how many were omitted: {text}"
    );
}
