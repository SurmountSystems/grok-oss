//! RFC3339 UTC with numeric offset `+00:00`.
//!
//! jiff Timestamp Display is Zulu `Z`. Named tests expect `+00:00`.

use jiff::Timestamp;

/// Format `ts` as RFC3339 with UTC offset `+00:00`.
pub(crate) fn timestamp_rfc3339(ts: Timestamp) -> String {
    ts.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}
