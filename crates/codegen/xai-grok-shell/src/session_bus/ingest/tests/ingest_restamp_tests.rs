//! Retry must restamp outbox `ts` to send-time UTC.

use super::super::*;
use super::Harness;
use super::ScriptedTransport;
use super::set_now_ms;
use serde_json::{Map, Value};

fn object_without_ts(value: &Value) -> Map<String, Value> {
    let mut obj = value.as_object().expect("json object").clone();
    obj.remove("ts");
    obj
}

#[test]
fn outbox_retry_restamps_ts_to_send_time() {
    let h = Harness::sending_on();
    let queued = serde_json::json!({
        "v": 1,
        "session_id": "sess-a",
        "session_title": "example-title",
        "event": "idle",
        "state": "idle",
        "prev_state": "thinking",
        "turn_id": "turn-1",
        "plan_path": "/tmp/example-plan.md",
        "pending_approval": "tool-a",
        "ts": "2020-01-01T00:00:00Z",
        "dedupe_key": "sess-a:turn-1:idle",
    });
    let queued_line = queued.to_string();
    enqueue_lines(h.home.path(), std::slice::from_ref(&queued_line)).expect("queue line");

    let _now = set_now_ms(1);
    let fail = ScriptedTransport::fail();
    flush_with(h.home.path(), &fail);
    assert_eq!(fail.call_count(), 1, "first send must run");
    assert_eq!(
        h.outbox_lines(),
        vec![queued_line.clone()],
        "failed send must keep the queued line"
    );

    let before = rfc3339_now();
    TEST_NOW_MS.with(|c| c.set(1 + 1_000));
    let ok = ScriptedTransport::ok();
    flush_with(h.home.path(), &ok);
    let after = rfc3339_now();

    assert_eq!(ok.call_count(), 1, "retry must send once");
    let retried_lines = ok.lines();
    assert_eq!(
        retried_lines.len(),
        1,
        "retry must send the one queued line"
    );
    let retried: Value = serde_json::from_str(&retried_lines[0]).expect("retried json");
    let retried_ts = retried
        .get("ts")
        .and_then(Value::as_str)
        .expect("retried ts");
    assert!(
        retried_ts >= before.as_str() && retried_ts <= after.as_str(),
        "retried ts {retried_ts} must be between {before} and {after} (send time), not the queued 2020-01-01T00:00:00Z"
    );
    assert!(
        retried_ts.ends_with('Z'),
        "retried ts must end in Z, got {retried_ts}"
    );
    assert_eq!(
        retried.get("dedupe_key").and_then(Value::as_str),
        Some("sess-a:turn-1:idle"),
        "dedupe_key must be unchanged"
    );
    assert_eq!(
        object_without_ts(&retried),
        object_without_ts(&queued),
        "every field except ts must be unchanged"
    );
    assert!(
        h.outbox_lines().is_empty(),
        "acknowledged line must be removed from the outbox"
    );
}
