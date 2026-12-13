//! The per-server diagnostics store.
//!
//! Diagnostics reach us two ways — pushed by the server via
//! `textDocument/publishDiagnostics`, or pulled by us via
//! `textDocument/diagnostic` — and both land here, so the rest of the code has
//! one place to read from.
//!
//! Every answer says which document version it describes. That is what makes
//! "has the server given a verdict on the edit I just sent?" a comparison
//! rather than a guess. Without it, the presence of an entry means only "the
//! server said something about this file at some point", which cannot tell a
//! file that is genuinely clean now from one that was clean before the edit
//! that broke it.
//!
//! The version comes from the protocol wherever the protocol provides one: a
//! pull knows which revision it asked about, and a pushed report may carry the
//! version it was computed for. Only a push that omits it falls back to
//! arrival order — it is credited with the newest version we had sent when it
//! arrived.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};

use async_lsp::lsp_types::Diagnostic;

/// The server's latest word on one document. The items and the `result_id` that names them are one value on purpose. An id is a promise that
/// what it names is what a reader would find, and a promise kept by remembering to update two containers together is a promise that eventually
/// gets broken. Here there is nothing to keep in step: an answer the store turns away takes its id with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub items: Vec<Diagnostic>,
    /// The document version this verdict describes.
    pub covers: i32,
    /// Result id from a pull, valid only for the `items` beside it. Sending it
    /// back lets the server reply "unchanged" instead of recomputing.
    pub result_id: Option<String>,
}

impl Answer {
    pub fn new(items: Vec<Diagnostic>, covers: i32, result_id: Option<String>) -> Self {
        Self {
            items,
            covers,
            result_id,
        }
    }
}

/// The version of a document the server cannot have a verdict on, because we
/// have never told it about one. Real documents start at
/// [`super::documents::FIRST_VERSION`].
pub const NO_VERSION: i32 = 0;

/// Diagnostics for every document one server has reported on. Cheap to clone (shared handle) so the pull tasks, the router and the manager can
/// each hold one. Lock poisoning is recovered from in one place rather than being spelled differently at each call site: a panicking writer
/// leaves the map structurally intact, and stale diagnostics beat no diagnostics.
#[derive(Debug, Clone, Default)]
pub struct DiagnosticsStore {
    inner: Arc<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    documents: RwLock<HashMap<String, Answer>>,
    publishes: AtomicBool,
    /// URIs whose latest nonempty push has not yet been taken by a drain.
    ///
    /// An empty pull can settle pending before the first `publishDiagnostics`
    /// lands. The push is still the report the reader is owed (rust-analyzer
    /// leaves `cargo check` on that channel). The drain has to be able to
    /// find it after pending is already gone.
    fresh_nonempty_pushes: Mutex<HashSet<String>>,
}

impl DiagnosticsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether this server publishes diagnostics of its own accord. Set by the first
    /// `publishDiagnostics` to arrive and never cleared. Take the pull answer as the whole picture
    /// and every clippy and type error in the crate disappears.
    pub fn server_publishes(&self) -> bool {
        self.inner.publishes.load(Ordering::Acquire)
    }

    /// Write `answer` down unless what we hold is newer. Returns whether it landed. This is the
    /// only rule in the store, and every write goes through it.
    pub fn install(&self, uri: &str, answer: Answer) -> bool {
        self.install_if(uri, answer, || true)
    }

    /// The same, for a writer whose answer may have been overtaken by something the store cannot see — a refresh, or the server revealing that it
    /// publishes. `still_wanted` is evaluated under the same lock that installs, so nothing can slip between deciding to write and writing. It must
    /// not touch the store, or it will deadlock; the flags it reads are atomics for that reason.
    pub fn install_if(
        &self,
        uri: &str,
        answer: Answer,
        still_wanted: impl FnOnce() -> bool,
    ) -> bool {
        let mut documents = self.write();
        if let Some(held) = documents.get(uri)
            && held.covers > answer.covers
            // An empty pull covering a later revision is not a stronger report
            // than the nonempty check that only the push channel runs.
            && !(held.items.is_empty() && !answer.items.is_empty())
        {
            return false;
        }
        if !still_wanted() {
            return false;
        }
        documents.insert(uri.to_string(), answer);
        true
    }

    /// Record a pushed report. `reported` is the version the server said it analyzed, and `latest_sent` the newest version
    /// we have sent it. A server that names a version is taken at its word; one that does not is credited with the text it
    /// had most recently been given, which is all arrival order can tell us.
    pub fn record_push(
        &self,
        uri: &str,
        items: Vec<Diagnostic>,
        reported: Option<i32>,
        latest_sent: Option<i32>,
    ) -> bool {
        self.inner.publishes.store(true, Ordering::Release);
        // Version 0 is how a mock (and some servers) omit a real revision in
        // JSON. Treating it as a named revision would cover nothing of ours
        // (`FIRST_VERSION` is 1) and refuse the nonempty push after an empty
        // pull had already settled the file.
        let named = reported.filter(|&v| v > NO_VERSION);
        let covers = match (named, latest_sent) {
            // Never above what we sent. A server naming a version we never gave it — its own
            // numbering, or a counter left over from a previous connection — would otherwise set a
            // bar no later answer could clear, freezing that file's diagnostics for the session.
            (Some(reported), Some(sent)) => reported.min(sent),
            (None, Some(sent)) => sent,
            // We have told this server nothing about the document, so nothing
            // it says can be a verdict on text of ours.
            (_, None) => NO_VERSION,
        };
        // A push replaces the whole set for the document, and carries no id.
        let nonempty = !items.is_empty();
        let landed = self.install(uri, Answer::new(items, covers, None));
        if landed && nonempty {
            self.fresh_nonempty_pushes().insert(uri.to_string());
        }
        landed
    }

    /// URIs with a nonempty push the drain has not yet taken. Sorted so what
    /// a reader sees does not depend on hash-map layout.
    pub fn take_fresh_nonempty_pushes(&self) -> Vec<String> {
        let mut uris: Vec<String> = self.fresh_nonempty_pushes().drain().collect();
        uris.sort_unstable();
        uris
    }

    /// The pending drain already reported this URI; do not report it twice.
    pub fn forget_fresh_push(&self, uri: &str) {
        self.fresh_nonempty_pushes().remove(uri);
    }

    /// Put a nonempty push back so a later drain can still find it. Used when
    /// the URI is still waiting: taking it now would drop cargo-check results
    /// that are not yet a verdict on the edit in flight.
    pub fn remember_fresh_push(&self, uri: String) {
        self.fresh_nonempty_pushes().insert(uri);
    }

    fn fresh_nonempty_pushes(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.inner
            .fresh_nonempty_pushes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Record that the server stands by its previous answer for `uri`, as an `unchanged` pull
    /// report does: same items, but a verdict on newer text. Nothing to stand by means nothing to
    /// record — the id we sent named an answer that has since been forgotten.
    pub fn confirm_unchanged(
        &self,
        uri: &str,
        covers: i32,
        result_id: String,
        still_wanted: impl FnOnce() -> bool,
    ) -> bool {
        let Some(held) = self.answer(uri) else {
            return false;
        };
        self.install_if(
            uri,
            Answer::new(held.items, covers, Some(result_id)),
            still_wanted,
        )
    }

    /// The version of the latest answer for `uri`, or `None` if the server has
    /// never answered for it.
    pub fn covers(&self, uri: &str) -> Option<i32> {
        self.read().get(uri).map(|answer| answer.covers)
    }

    /// Whether the server has given a verdict on `uri` at `version` or later. "No problems" is a
    /// verdict like any other. Conflating it with silence is what makes a clean file wait forever
    /// for an answer it has already had.
    pub fn answered_for(&self, uri: &str, version: i32) -> bool {
        self.covers(uri).is_some_and(|covers| covers >= version)
    }

    /// The whole of the latest answer for `uri`, items and id together.
    pub fn answer(&self, uri: &str) -> Option<Answer> {
        self.read().get(uri).cloned()
    }

    /// The latest diagnostics for `uri`; empty both when the server has
    /// answered "clean" and when it has not answered at all. Callers that need
    /// to tell those apart use [`Self::answered_for`].
    pub fn items(&self, uri: &str) -> Vec<Diagnostic> {
        self.read()
            .get(uri)
            .map(|answer| answer.items.clone())
            .unwrap_or_default()
    }

    /// Forget a document, for when it is closed.
    pub fn forget(&self, uri: &str) {
        self.write().remove(uri);
    }

    fn read(&self) -> RwLockReadGuard<'_, HashMap<String, Answer>> {
        self.inner
            .documents
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, HashMap<String, Answer>> {
        self.inner
            .documents
            .write()
            .unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "file:///a.cs";

    fn diagnostic(message: &str) -> Diagnostic {
        Diagnostic {
            message: message.to_string(),
            ..Default::default()
        }
    }

    fn reported(message: &str, covers: i32) -> Answer {
        Answer::new(vec![diagnostic(message)], covers, None)
    }

    #[test]
    fn an_unanswered_document_has_no_verdict() {
        let store = DiagnosticsStore::new();
        assert_eq!(store.covers(A), None);
        assert!(!store.answered_for(A, 0));
        assert!(store.items(A).is_empty());
    }

    #[test]
    fn a_clean_answer_is_still_an_answer() {
        let store = DiagnosticsStore::new();
        assert!(store.install(A, Answer::new(vec![], 0, None)));
        assert!(
            store.answered_for(A, 0),
            "an empty report is the server saying the file is clean"
        );
        assert!(store.items(A).is_empty());
    }

    #[test]
    fn an_answer_from_before_the_edit_does_not_count_as_a_reply_to_it() {
        let store = DiagnosticsStore::new();
        store.install(A, Answer::new(vec![], 0, None));
        assert!(
            !store.answered_for(A, 1),
            "the pre-edit clean report must not be mistaken for a post-edit one"
        );

        store.install(A, reported("boom", 1));
        assert!(store.answered_for(A, 1));
        assert_eq!(store.items(A).len(), 1);
    }

    #[test]
    fn a_late_answer_does_not_overwrite_a_newer_one() {
        let store = DiagnosticsStore::new();
        assert!(store.install(A, reported("the current truth", 2)));
        assert!(
            !store.install(A, reported("the late pull", 1)),
            "an answer about text the server has since been sent a replacement for"
        );
        assert_eq!(
            store.items(A).first().map(|d| d.message.as_str()),
            Some("the current truth")
        );
        assert_eq!(store.covers(A), Some(2));
    }

    /// A stale answer written down anyway would erase the errors it should
    /// have deferred to, and the next pull would then have nothing to lose and
    /// believe the first mid-analysis blank it was given.
    #[test]
    fn an_overtaken_empty_answer_does_not_erase_what_we_know() {
        let store = DiagnosticsStore::new();
        store.install(A, reported("boom", 3));

        assert!(!store.install(A, Answer::new(vec![], 2, None)));
        assert_eq!(store.items(A).len(), 1, "the real error stands");
        assert_eq!(store.covers(A), Some(3));
    }

    /// The id and the items are one value, so an answer the store turns away
    /// cannot leave its id behind to be sent back later — which is how a file
    /// that had been fixed went on reporting its old errors.
    #[test]
    fn an_answer_the_store_refused_leaves_no_result_id_behind() {
        let store = DiagnosticsStore::new();
        store.install(A, Answer::new(vec![diagnostic("boom")], 3, None));

        assert!(!store.install(A, Answer::new(vec![], 2, Some("stale-id".into()))));
        assert_eq!(
            store.answer(A).and_then(|answer| answer.result_id),
            None,
            "the id belonged to the answer that did not land"
        );
    }

    #[test]
    fn unchanged_refreshes_the_verdict_without_losing_the_diagnostics() {
        let store = DiagnosticsStore::new();
        store.install(
            A,
            Answer::new(vec![diagnostic("boom")], 1, Some("id-1".into())),
        );

        assert!(store.confirm_unchanged(A, 2, "id-2".into(), || true));
        assert!(
            store.answered_for(A, 2),
            "standing by an answer is a verdict on the newer text"
        );
        assert_eq!(store.items(A).len(), 1, "and it keeps what it stands by");
        assert_eq!(
            store.answer(A).and_then(|answer| answer.result_id),
            Some("id-2".into())
        );
    }

    #[test]
    fn an_overtaken_unchanged_reply_does_not_reply_either() {
        let store = DiagnosticsStore::new();
        store.install(A, Answer::new(vec![diagnostic("boom")], 3, None));

        assert!(!store.confirm_unchanged(A, 2, "stale-id".into(), || true));
        assert!(!store.answered_for(A, 4));
        assert_eq!(store.covers(A), Some(3));
    }

    #[test]
    fn standing_by_an_answer_we_no_longer_hold_records_nothing() {
        let store = DiagnosticsStore::new();
        assert!(!store.confirm_unchanged(A, 1, "id".into(), || true));
        assert_eq!(store.covers(A), None);
    }

    #[test]
    fn a_nonempty_push_after_an_empty_pull_is_still_owed_to_the_drain() {
        let store = DiagnosticsStore::new();
        store.install(A, Answer::new(vec![], 1, Some("pull-clean".into())));
        store.record_push(A, vec![diagnostic("cargo check")], Some(1), Some(1));
        assert_eq!(
            store.take_fresh_nonempty_pushes(),
            vec![A.to_string()],
            "the drain has to find the push after pending was settled as clean"
        );
        assert!(
            store.take_fresh_nonempty_pushes().is_empty(),
            "a taken push is not reported twice"
        );
    }

    #[test]
    fn a_nonempty_push_replaces_an_empty_pull_even_when_the_push_names_no_revision() {
        let store = DiagnosticsStore::new();
        store.install(A, Answer::new(vec![], 1, Some("pull-clean".into())));
        assert!(
            store.record_push(A, vec![diagnostic("cargo check")], Some(0), Some(1)),
            "an empty pull covering v1 is not stronger than the check that only the push channel runs"
        );
        assert_eq!(store.items(A).len(), 1);
        assert!(store.answered_for(A, 1));
        assert_eq!(store.take_fresh_nonempty_pushes(), vec![A.to_string()]);
    }

    #[test]
    fn a_push_naming_its_version_is_taken_at_its_word() {
        let store = DiagnosticsStore::new();
        // The server is one revision behind: we are at 4, it analyzed 3.
        store.record_push(A, vec![diagnostic("boom")], Some(3), Some(4));

        assert!(store.answered_for(A, 3));
        assert!(
            !store.answered_for(A, 4),
            "a verdict on the previous revision does not settle the newest edit"
        );
    }

    #[test]
    fn a_push_without_a_version_is_credited_with_the_text_the_server_has() {
        let store = DiagnosticsStore::new();
        store.record_push(A, vec![diagnostic("boom")], None, Some(4));

        assert!(
            store.answered_for(A, 4),
            "arrival order is all a versionless report gives us"
        );
    }

    #[test]
    fn a_push_for_a_document_we_never_opened_is_still_kept() {
        let store = DiagnosticsStore::new();
        store.record_push(A, vec![diagnostic("boom")], None, None);
        assert_eq!(store.items(A).len(), 1);
    }

    /// The writer's own reason to change its mind is checked under the lock
    /// that installs, so there is no gap for a refresh or a push to fall into.
    #[test]
    fn an_answer_its_writer_no_longer_wants_does_not_land() {
        let store = DiagnosticsStore::new();
        store.install(A, reported("boom", 1));

        assert!(!store.install_if(A, Answer::new(vec![], 2, None), || false));
        assert_eq!(store.items(A).len(), 1);
        assert_eq!(store.covers(A), Some(1));

        assert!(store.install_if(A, Answer::new(vec![], 2, None), || true));
        assert!(store.items(A).is_empty());
    }

    #[test]
    fn forgetting_a_document_forgets_its_verdict() {
        let store = DiagnosticsStore::new();
        store.install(A, reported("boom", 1));
        store.forget(A);
        assert_eq!(store.covers(A), None);
    }
}
