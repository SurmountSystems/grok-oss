//! Pull-model diagnostics (`textDocument/diagnostic`).
//!
//! Most servers push diagnostics at us. Some — Roslyn among them — never
//! publish anything and only answer when asked, so without pulling we would see
//! no C# diagnostics at all.
//!
//! The split here is deliberate: [`PullDiagnostics::request`] performs exactly
//! one round trip and reports what came back as a [`PullOutcome`], while
//! [`PullDiagnostics::resolve`] decides what to do about it. Keeping the two
//! apart is what lets the transport be tested without a server, and what keeps
//! the one judgement call, [`CONFIRM_DELAY`], in one readable place.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use async_lsp::LanguageServer;
use async_lsp::lsp_types::{
    Diagnostic, DidChangeTextDocumentParams, DidSaveTextDocumentParams, DocumentDiagnosticParams,
    DocumentDiagnosticReport, DocumentDiagnosticReportResult, TextDocumentIdentifier, Url,
};

use super::DiagnosticsNotify;
use super::diagnostics::{Answer, DiagnosticsStore};
use super::documents::Documents;

/// How long to wait for a pull-diagnostics response before giving up on it.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Delay before asking a second time, when an empty answer is not yet worth believing. This deliberately runs past
/// [`super::DIAGNOSTICS_DRAIN_TIMEOUT`], and only ever does so on the path where the answer would erase. Being a turn late to say "it's fixed
/// now" costs the reader nothing — the previous, still-accurate errors stay on screen in the meantime.
const CONFIRM_DELAY: std::time::Duration = std::time::Duration::from_millis(600);

// Not an accident, and not a number to "fix" by shrinking: a server needs longer than the drain budget to re-analyze,
// so confirming that a broken file is now clean cannot happen within it. Stated here so that shrinking it below the
// budget — which would look like an optimisation — fails the build instead.
const _: () = assert!(CONFIRM_DELAY.as_millis() > super::DIAGNOSTICS_DRAIN_TIMEOUT.as_millis());

/// How long first discovery waits for a didOpen push before asking. A publisher
/// skips the pull when that push lands (`notified`), so this is only the
/// pull-only fallback. It must not be [`CONFIRM_DELAY`]: waiting that long
/// before the first ask means a server that then announces it is ready is
/// never pulled in time for a drain that has already spent its patience. It
/// must also stay under the drain budget so a pull-only server is still asked
/// in time.
///
/// [`super::pending::PendingEdits`] starts `asking_since` when the file is
/// marked pending, so this delay is counted as silence. It must stay under
/// an 80ms patience: that is the ready-wait contract, where the first ask
/// is refused, the server announces it is ready, and the drain after 200ms
/// must still wait. A publisher whose first `publishDiagnostics` lands after
/// this grace is still owed that push; an empty pull must not hide a later
/// nonempty report (see [`DiagnosticsStore`]).
const DISCOVERY_GRACE: std::time::Duration = std::time::Duration::from_millis(50);

const _: () = assert!(DISCOVERY_GRACE.as_millis() < CONFIRM_DELAY.as_millis());
const _: () = assert!(DISCOVERY_GRACE.as_millis() < super::DIAGNOSTICS_DRAIN_TIMEOUT.as_millis());
const _: () = assert!(DISCOVERY_GRACE.as_millis() < 80);

/// Whether a server answers `textDocument/diagnostic`. The advertised capability is not enough on its own: Roslyn
/// implements the handler but, depending on the build, advertises no diagnostic provider at all. So a server that did
/// not advertise one is still asked, and only its own rejection stops us asking again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullSupport {
    /// Worth asking — either the server advertised a provider, or it has not
    /// told us otherwise.
    Asking,
    /// The server answered `MethodNotFound`. Conclusive, and the only thing
    /// that is.
    Rejected,
}

/// [`PullSupport`] shared between the client and its detached pull tasks. Only `MethodNotFound`
/// writes a server off; timeouts do not, since concurrent pulls would spend any such budget at once
/// on a single slow episode.
#[derive(Debug)]
struct SupportFlag {
    rejected: AtomicBool,
}

impl SupportFlag {
    fn new() -> Self {
        Self {
            rejected: AtomicBool::new(false),
        }
    }

    fn get(&self) -> PullSupport {
        if self.rejected.load(Ordering::Relaxed) {
            PullSupport::Rejected
        } else {
            PullSupport::Asking
        }
    }

    /// The server said it does not implement the request.
    fn write_off(&self) {
        self.rejected.store(true, Ordering::Relaxed);
    }
}

/// What one `textDocument/diagnostic` round trip came back with.
#[derive(Debug, PartialEq)]
enum PullOutcome {
    /// The server reported problems.
    Reported {
        items: Vec<Diagnostic>,
        result_id: Option<String>,
    },
    /// The server answered, and had nothing to report.
    Clean { result_id: Option<String> },
    /// The server stands by the answer we told it we already have.
    Unchanged { result_id: String },
    /// The server does not implement pull diagnostics.
    Unsupported,
    /// The request failed, timed out, or returned a partial result we did not
    /// ask for. Nothing to write down.
    Failed,
}

/// Pull-diagnostics state for one server connection. Cheap to clone: every field is a shared
/// handle, so a detached task takes a whole clone rather than five separate ones.
#[derive(Clone)]
pub struct PullDiagnostics {
    server_name: Arc<str>,
    socket: async_lsp::ServerSocket,
    store: DiagnosticsStore,
    documents: Documents,
    notify: DiagnosticsNotify,
    support: Arc<SupportFlag>,
    in_flight: Arc<std::sync::Mutex<InFlight>>,
    /// Whether this server has ever answered a pull. Until it has, we do not know what kind of server it is. It may be
    /// pull-only, like Roslyn, or it may be one that publishes and has simply not had anything to publish yet — and those
    /// want opposite treatment. One way, and never cleared.
    answered_a_pull: Arc<AtomicBool>,
    /// Bumped when the server says its answers no longer describe the code. A document version cannot express this: the text did not change, the
    /// server's knowledge of it did. Without it, a pull already in flight when the refresh arrives comes back with the very answer the server has
    /// just disowned, and — being about the current version — passes for a reply to the question the refresh re-opened.
    generation: Arc<AtomicU64>,
}

/// Which documents have a pull running, which were edited again while it ran,
/// and which `didChange`s wait until that leftover pull has left stdin.
/// One lock so enqueue cannot race abandon into sending `didChange` in front
/// of a pull that is about to be written, or leaving one queued forever.
#[derive(Debug, Default)]
struct InFlight {
    running: HashSet<String>,
    superseded: HashSet<String>,
    queued: HashMap<String, Vec<AfterIdle>>,
}

/// A document notification that must not go on stdin until the leftover pull
/// for the same document has been consumed. The mock (and real servers) read
/// stdio in order: a `textDocument/diagnostic` sitting unread in front of
/// `didChange` is answered first, and the push the drain is waiting for does
/// not run until that pull is handled.
#[derive(Debug)]
pub(crate) enum AfterIdle {
    Document {
        change: DidChangeTextDocumentParams,
        save: Option<DidSaveTextDocumentParams>,
    },
}

impl PullDiagnostics {
    pub fn new(
        server_name: &str,
        socket: async_lsp::ServerSocket,
        store: DiagnosticsStore,
        documents: Documents,
        notify: DiagnosticsNotify,
    ) -> Self {
        Self {
            server_name: Arc::from(server_name),
            socket,
            store,
            documents,
            notify,
            support: Arc::new(SupportFlag::new()),
            in_flight: Arc::new(std::sync::Mutex::new(InFlight::default())),
            answered_a_pull: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn support(&self) -> PullSupport {
        self.support.get()
    }

    /// Ask the server for `uri`'s diagnostics and fold the answer into the store, so pulled and pushed diagnostics reach readers by the same path.
    /// Detached, because the callers are synchronous notification paths that must not block on a server round trip. At most one task per document:
    /// an edit arriving while a pull is running re-runs it once at the end rather than racing a second task against the first.
    pub fn will_answer(&self, uri: Url) -> bool {
        if !self.worth_asking() {
            return false;
        }
        let key = uri.as_str().to_string();
        if !self.begin(&key) {
            // Already running, and now queued to run again — the caller's
            // question will be answered, just not by a task of its own.
            return true;
        }

        let pull = self.clone();
        tokio::spawn(async move {
            // didOpen/didChange was queued on this socket first. One yield lets
            // the main loop write it before we submit a pull, so a publisher's
            // push is not sitting behind `textDocument/diagnostic` on stdio.
            tokio::task::yield_now().await;
            let mut first_round = true;
            loop {
                if pull.should_stop(&key) {
                    // Revealed as a publisher (or wrote itself off) while this
                    // task was queued. Its own reports are the truth; do not
                    // ask again, and free the slot so a later pull-only server
                    // can use it after restart.
                    pull.abandon(&key);
                    break;
                }
                // First discovery only: wait for a push, not a long timer. A
                // leftover `textDocument/diagnostic` already on stdin is read
                // before the next `didChange`, and the push the drain waits
                // for never runs until that pull is handled. Pull-only servers
                // never notify, so a short grace is the fallback rather than a
                // stall. That timer is not how a publisher skips the pull;
                // `notified` is. A refresh has already told us to ask again,
                // so do not wait before the re-pull.
                if first_round && pull.still_discovering() {
                    let notified = pull.notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    tokio::select! {
                        biased;
                        _ = notified => {}
                        _ = tokio::time::sleep(DISCOVERY_GRACE) => {}
                    }
                    if pull.should_stop(&key) {
                        pull.abandon(&key);
                        break;
                    }
                }
                first_round = false;
                pull.resolve(&uri, &key).await;
                if pull.should_stop(&key) {
                    pull.abandon(&key);
                    break;
                }
                if !pull.finish(&key) {
                    break;
                }
            }
        });
        true
    }

    /// Whether asking this server is the right way to learn what it thinks. No, if it has told us it does not implement the
    /// request, and no if it publishes: a server with a push channel has said how it reports, and what it returns from a
    /// pull may be only part of it. Both are one-way — once either is true it stays true — so this cannot oscillate.
    fn worth_asking(&self) -> bool {
        self.support.get() == PullSupport::Asking && !self.store.server_publishes()
    }

    /// First ask, and the server has not told us it publishes or that its
    /// answers are stale. A refresh skips discovery: the re-pull is the point.
    fn still_discovering(&self) -> bool {
        !self.answered_a_pull.load(Ordering::Acquire)
            && self.generation.load(Ordering::Acquire) == 0
    }

    /// Stop the in-flight pull without another round: the server publishes, or
    /// a `didChange` is already waiting for stdin.
    fn should_stop(&self, key: &str) -> bool {
        !self.worth_asking() || self.has_queued(key)
    }

    /// Re-ask about every open document, for when the server says its answers have changed. Coalescing means a burst of these costs one pull per
    /// document, however many arrive. What the server said before is forgotten first. It has just told us those answers are out of date, and
    /// keeping one would both misreport it as current and make the re-pull look like it had already been answered.
    pub fn refresh_all(&self) -> bool {
        if !self.worth_asking() {
            // Nothing we can do about it, so nothing is thrown away either. A
            // server we do not ask keeps whatever it has already told us —
            // discarding that would leave the reader with nothing at all.
            tracing::debug!(server = %self.server_name, "server asked for a diagnostics refresh, but it is not one we pull from");
            return false;
        }
        // Everything computed before this point is now the server's own old
        // news. Bumped before anything is forgotten or asked, so no answer can
        // slip between the two and be kept.
        self.generation.fetch_add(1, Ordering::AcqRel);

        let mut asked = false;
        for uri in self.documents.uris() {
            let Ok(parsed) = Url::parse(&uri) else {
                tracing::debug!(server = %self.server_name, %uri, "cannot re-pull an unparseable uri");
                continue;
            };
            if !self.will_answer(parsed) {
                continue;
            }
            // Forgotten only once the replacement is on its way. What the server has disowned is worse than nothing — reported as
            // current it is wrong, and left in place it makes the re-pull look like it has already been answered — but throwing it
            // away with no replacement coming would just blind the reader.
            self.store.forget(&uri);
            asked = true;
        }
        if asked {
            // A drain sitting on silence has already spent its patience. The
            // announcement is the server speaking; wake the drain so it
            // re-opens the questions and waits for the re-pull.
            self.notify.notify_waiters();
        }
        asked
    }

    /// Ask, and write down what comes back. The one judgement call in this module lives here. This is the only guess in the
    /// diagnostics path. The mechanism that makes it merely a matter of latency rather than of correctness is
    /// [`super::refresh`]: when the server finishes analyzing, it says so, and everything is asked again.
    async fn resolve(&self, uri: &Url, key: &str) {
        // The revision we are asking about, read just before the request goes out and used to describe the answer.
        // `textDocument/diagnostic` carries no version, so an answer to a request that predates an edit may or may not have
        // taken that edit into account — and one that cannot be shown to postdate it must not settle it.
        let Some(asked) = self.documents.version(key) else {
            return;
        };

        // What the server knew when we asked. An answer from before a refresh
        // describes code the server has since disowned; the re-ask that the
        // refresh queued is the one worth listening to.
        let generation = self.generation.load(Ordering::Acquire);
        // Two reasons not to believe the first "nothing to report" we are given, both answered by asking again a moment later. The second is that we
        // may not yet know what kind of server this is. A server that publishes keeps some of what it knows on that channel — rust-analyzer leaves
        // `cargo check` there — so its pull answer is a part rather than the whole, and its first publish is what tells us so.
        let mut confirming = self
            .store
            .answer(key)
            .is_some_and(|answer| !answer.items.is_empty())
            || (!self.answered_a_pull.load(Ordering::Acquire) && !self.store.server_publishes());

        loop {
            // A publish can land at any point, including after this task was
            // queued and before the request goes out. Asking then occupies the
            // server's stdin with a pull it never needed, and what it returns
            // is only a slice of the picture it already pushed.
            if self.should_stop(key) {
                return;
            }
            // Read afresh each time round: the id is only worth sending while
            // it names what the store holds, and the wait below is long enough
            // for that to have changed.
            let previous_result_id = self.store.answer(key).and_then(|held| held.result_id);
            match self.request(uri, key, previous_result_id).await {
                PullOutcome::Reported { items, result_id } => {
                    self.note_answered();
                    tracing::debug!(
                        server = %self.server_name, uri = %key, count = items.len(),
                        "diagnostic pull returned"
                    );
                    self.commit(key, Answer::new(items, asked, result_id), generation);
                    return;
                }
                PullOutcome::Unchanged { result_id } => {
                    self.note_answered();
                    // Safe to take at face value: the id we sent came out of
                    // the store, beside the answer it names.
                    if self.store.confirm_unchanged(key, asked, result_id, || {
                        !self.disowned(key, generation)
                    }) {
                        self.notify.notify_waiters();
                    }
                    return;
                }
                PullOutcome::Clean { result_id } => {
                    self.note_answered();
                    // Already a publisher: its push is the report. Do not sleep
                    // into a confirmation pull that would occupy stdin before
                    // the next didChange.
                    if self.should_stop(key) {
                        tracing::debug!(
                            server = %self.server_name, uri = %key,
                            "server published; not confirming with another pull"
                        );
                        return;
                    }
                    if confirming {
                        confirming = false;
                        let notified = self.notify.notified();
                        tokio::pin!(notified);
                        notified.as_mut().enable();
                        tokio::select! {
                            biased;
                            _ = notified => {}
                            _ = tokio::time::sleep(CONFIRM_DELAY) => {}
                        }
                        // A publish or a queued didChange during the wait is
                        // the full picture; another pull only occupies stdin
                        // in front of the push the drain is waiting for.
                        if self.should_stop(key) {
                            tracing::debug!(
                                server = %self.server_name, uri = %key,
                                "server published during confirmation wait; not asking again"
                            );
                            return;
                        }
                        continue;
                    }
                    // An empty answer about text that has since been replaced is the weakest evidence there is: old text, and nothing to report about it. Writing
                    // it down would erase errors that may well still be there — and worse, leave the re-pull with nothing to protect, so it would believe the
                    // first premature blank it was given. The re-ask is already queued; this answer has nothing to add to it.
                    if self.documents.version(key) != Some(asked) {
                        tracing::debug!(
                            server = %self.server_name, uri = %key, asked,
                            "clean answer is about text that has since been replaced; leaving what we hold"
                        );
                        return;
                    }
                    tracing::debug!(
                        server = %self.server_name, uri = %key,
                        "diagnostic pull returned nothing"
                    );
                    self.commit(key, Answer::new(Vec::new(), asked, result_id), generation);
                    return;
                }
                PullOutcome::Unsupported | PullOutcome::Failed => return,
            }
        }
    }

    /// One round trip. Updates the support flag from what the server does, but
    /// writes no diagnostics — that is [`Self::resolve`]'s job.
    async fn request(
        &self,
        uri: &Url,
        key: &str,
        previous_result_id: Option<String>,
    ) -> PullOutcome {
        let params = DocumentDiagnosticParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            // No identifier: servers that split diagnostics across several
            // sources merge them into one report for us.
            identifier: None,
            previous_result_id,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };

        // Last chance before the write. A publish or a queued didChange
        // landing in the few instructions above must not put a pull on
        // stdin in front of the push the drain is waiting for. Do not
        // wait on `notify.notified()` here: a pull-only server never
        // publishes, and that wait would stall it.
        if self.should_stop(key) {
            return PullOutcome::Failed;
        }

        let mut socket = self.socket.clone();
        let response = match tokio::time::timeout(
            REQUEST_TIMEOUT,
            socket.document_diagnostic(params),
        )
        .await
        {
            Ok(Ok(response)) => response,
            Ok(Err(e)) => {
                // A server that does not implement pull diagnostics should
                // only ever be asked once.
                if matches!(
                    &e,
                    async_lsp::Error::Response(r)
                        if r.code == async_lsp::ErrorCode::METHOD_NOT_FOUND
                ) {
                    self.support.write_off();
                    tracing::debug!(server = %self.server_name, "server has no pull diagnostics; not asking again");
                    return PullOutcome::Unsupported;
                }
                tracing::debug!(server = %self.server_name, error = %e, "diagnostic pull failed");
                return PullOutcome::Failed;
            }
            Err(_) => {
                // Slow is not the same as absent: a server still loading a
                // solution is asked again on the next edit, and told us so
                // itself when it finishes.
                tracing::debug!(server = %self.server_name, uri = %uri, "diagnostic pull timed out");
                return PullOutcome::Failed;
            }
        };

        let DocumentDiagnosticReportResult::Report(report) = response else {
            // Partial results only arrive via `$/progress`, which we do not
            // request, so there is nothing to fold in.
            return PullOutcome::Failed;
        };

        match report {
            DocumentDiagnosticReport::Full(full) => {
                let report = full.full_document_diagnostic_report;
                if report.items.is_empty() {
                    PullOutcome::Clean {
                        result_id: report.result_id,
                    }
                } else {
                    PullOutcome::Reported {
                        items: report.items,
                        result_id: report.result_id,
                    }
                }
            }
            DocumentDiagnosticReport::Unchanged(unchanged) => PullOutcome::Unchanged {
                result_id: unchanged.unchanged_document_diagnostic_report.result_id,
            },
        }
    }

    /// Record that the server has answered a pull, and report whether that was
    /// the first time. Answering is what tells us it is a server we can ask.
    fn note_answered(&self) -> bool {
        !self.answered_a_pull.swap(true, Ordering::AcqRel)
    }

    /// Whether the server has disowned everything it knew when this pull was
    /// sent. The re-ask is already queued — `refresh_all` goes through
    /// `will_answer`, which marks a running document for one more round.
    fn disowned(&self, key: &str, generation: u64) -> bool {
        if self.store.server_publishes() {
            // It revealed itself while we were waiting. Its own reports are the
            // whole picture; ours may be a slice of it, and writing that down
            // would replace the picture with the slice.
            tracing::debug!(
                server = %self.server_name, uri = %key,
                "server publishes; discarding the answer to a pull we should not have sent"
            );
            return true;
        }
        if self.generation.load(Ordering::Acquire) == generation {
            return false;
        }
        tracing::debug!(
            server = %self.server_name, uri = %key,
            "pull answered from before the server disowned its answers; asking again"
        );
        true
    }

    /// Write an answer down and wake the readers if it landed.
    fn commit(&self, key: &str, answer: Answer, generation: u64) {
        if self
            .store
            .install_if(key, answer, || !self.disowned(key, generation))
        {
            self.notify.notify_waiters();
        } else {
            // The re-pull for the newer text is already queued: the edit that
            // overtook us went through `spawn`, which either marked this
            // document superseded or started a fresh pull.
            tracing::debug!(
                server = %self.server_name, uri = %key,
                "pull answered about text that has since been replaced; a newer answer stands"
            );
        }
    }

    fn has_queued(&self, key: &str) -> bool {
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .queued
            .get(key)
            .is_some_and(|jobs| !jobs.is_empty())
    }

    /// Queue `work` until the leftover pull for `key` has been consumed, so a
    /// later push is not sitting unread behind `textDocument/diagnostic`.
    /// `true` means this handle will send it when the slot is freed.
    /// `false` means nothing was running; the caller should send it itself.
    pub(crate) fn enqueue_after_idle(&self, key: &str, work: AfterIdle) -> bool {
        let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if !in_flight.running.contains(key) {
            return false;
        }
        in_flight
            .queued
            .entry(key.to_string())
            .or_default()
            .push(work);
        drop(in_flight);
        // Wake a discovery or confirmation wait so it can abandon and flush
        // this didChange instead of putting another pull on stdin in front of
        // it. `notify_waiters` so the drain sees it too.
        self.notify.notify_waiters();
        true
    }

    /// Claim the pull slot for `key`. `false` means one is already running, and
    /// has been told to run again when it finishes.
    fn begin(&self, key: &str) -> bool {
        let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if in_flight.running.contains(key) {
            in_flight.superseded.insert(key.to_string());
            return false;
        }
        in_flight.running.insert(key.to_string());
        true
    }

    /// Release the pull slot. `true` means the document was edited again while
    /// the pull ran, so it is worth one more round. Queued `didChange` is
    /// flushed either way, so a leftover pull is not written in front of it.
    fn finish(&self, key: &str) -> bool {
        let (again, jobs) = {
            let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            let again = in_flight.superseded.remove(key);
            if !again {
                in_flight.running.remove(key);
            }
            let jobs = in_flight.queued.remove(key).unwrap_or_default();
            (again, jobs)
        };
        self.send_after_idle(key, jobs);
        again
    }

    /// Drop the pull slot without another round. Used when the server showed
    /// it publishes (or wrote itself off) while this task was in flight.
    fn abandon(&self, key: &str) {
        let jobs = {
            let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            in_flight.superseded.remove(key);
            in_flight.running.remove(key);
            in_flight.queued.remove(key).unwrap_or_default()
        };
        self.send_after_idle(key, jobs);
    }

    fn send_after_idle(&self, key: &str, jobs: Vec<AfterIdle>) {
        for job in jobs {
            match job {
                AfterIdle::Document { change, save } => {
                    let mut socket = self.socket.clone();
                    if let Err(e) = socket.did_change(change) {
                        tracing::debug!(
                            server = %self.server_name, uri = %key, error = %e,
                            "failed to send didChange deferred until leftover pull left stdin"
                        );
                    }
                    if let Some(saved) = save
                        && let Err(e) = socket.did_save(saved)
                    {
                        tracing::debug!(
                            server = %self.server_name, uri = %key, error = %e,
                            "failed to send didSave deferred until leftover pull left stdin"
                        );
                    }
                }
            }
        }
    }
}

impl std::fmt::Debug for PullDiagnostics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PullDiagnostics")
            .field("server_name", &self.server_name)
            .field("support", &self.support.get())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_asked_until_it_says_no() {
        let flag = SupportFlag::new();
        assert_eq!(flag.get(), PullSupport::Asking);
        flag.write_off();
        assert_eq!(flag.get(), PullSupport::Rejected);
    }

    fn detached_pull() -> PullDiagnostics {
        PullDiagnostics::new(
            "test",
            async_lsp::MainLoop::new_client(|_| async_lsp::router::Router::new(())).1,
            DiagnosticsStore::new(),
            Documents::new(),
            Arc::new(tokio::sync::Notify::new()),
        )
    }

    /// The case that made this counter necessary: a pull already in flight when the refresh lands comes back with exactly
    /// the answer the server has just disowned. It is about the current document version, so nothing about the text can
    /// tell it apart — only the fact that the server changed its mind while we were waiting.
    #[tokio::test]
    async fn an_answer_from_before_a_refresh_is_not_written_down() {
        let pull = detached_pull();
        pull.documents
            .commit("file:///a.cs", 0, "csharp", Default::default());

        let sent_before = pull.generation.load(Ordering::Acquire);
        pull.refresh_all();

        pull.commit(
            "file:///a.cs",
            Answer::new(vec![Diagnostic::default()], 0, None),
            sent_before,
        );
        assert_eq!(
            pull.store.covers("file:///a.cs"),
            None,
            "the answer the server disowned must not stand as its verdict"
        );

        // The re-ask that the refresh queued is heard.
        let now = pull.generation.load(Ordering::Acquire);
        pull.commit(
            "file:///a.cs",
            Answer::new(vec![Diagnostic::default()], 0, None),
            now,
        );
        assert_eq!(pull.store.covers("file:///a.cs"), Some(0));
    }

    #[test]
    fn a_document_with_a_pull_running_is_queued_rather_than_raced() {
        let pull = detached_pull();

        assert!(pull.begin("file:///a.cs"), "the first caller runs");
        assert!(
            !pull.begin("file:///a.cs"),
            "the second is queued behind it"
        );
        assert!(pull.finish("file:///a.cs"), "and asked for one more round");
        assert!(!pull.finish("file:///a.cs"), "which is the last");
        assert!(pull.begin("file:///a.cs"), "the slot is free again");
    }

    #[test]
    fn abandon_frees_the_slot_without_another_round() {
        let pull = detached_pull();
        assert!(pull.begin("file:///a.cs"));
        assert!(!pull.begin("file:///a.cs"), "queued behind the first");
        pull.abandon("file:///a.cs");
        assert!(
            pull.begin("file:///a.cs"),
            "abandon must drop both the running task and the queued round"
        );
    }

    fn deferred_change(uri: &str, version: i32) -> AfterIdle {
        AfterIdle::Document {
            change: DidChangeTextDocumentParams {
                text_document: async_lsp::lsp_types::VersionedTextDocumentIdentifier {
                    uri: Url::parse(uri).unwrap(),
                    version,
                },
                content_changes: vec![],
            },
            save: None,
        }
    }

    #[test]
    fn a_change_is_not_queued_when_no_pull_is_on_stdin() {
        let pull = detached_pull();
        assert!(
            !pull.enqueue_after_idle("file:///a.rs", deferred_change("file:///a.rs", 2)),
            "nothing to wait for; the caller sends didChange itself"
        );
    }

    #[test]
    fn a_change_queued_behind_a_running_pull_is_sent_when_the_slot_is_freed() {
        let pull = detached_pull();
        assert!(pull.begin("file:///a.rs"));
        assert!(
            pull.enqueue_after_idle("file:///a.rs", deferred_change("file:///a.rs", 2)),
            "a leftover pull occupies stdin; didChange waits"
        );
        pull.abandon("file:///a.rs");
        assert!(
            !pull.enqueue_after_idle("file:///a.rs", deferred_change("file:///a.rs", 3)),
            "abandon must flush the deferred didChange and free the slot"
        );
    }

    #[test]
    fn a_superseded_round_still_sends_the_queued_change_before_asking_again() {
        let pull = detached_pull();
        assert!(pull.begin("file:///a.rs"));
        assert!(
            !pull.begin("file:///a.rs"),
            "the second caller is queued behind the first"
        );
        assert!(pull.enqueue_after_idle("file:///a.rs", deferred_change("file:///a.rs", 2)));
        assert!(
            pull.has_queued("file:///a.rs"),
            "didChange waits for the leftover pull"
        );
        assert!(
            pull.finish("file:///a.rs"),
            "the superseded round still runs"
        );
        assert!(
            !pull.has_queued("file:///a.rs"),
            "queued didChange must be flushed before the next pull, so the next \
             textDocument/diagnostic is not sitting in front of it"
        );
        assert!(
            pull.enqueue_after_idle("file:///a.rs", deferred_change("file:///a.rs", 3)),
            "the slot stays for the superseded round"
        );
    }

    #[test]
    fn a_queued_did_change_stops_the_in_flight_pull_before_another_request() {
        let pull = detached_pull();
        assert!(pull.begin("file:///a.rs"));
        assert!(
            !pull.should_stop("file:///a.rs"),
            "a running discovery pull is still the way to learn a pull-only server"
        );
        assert!(pull.enqueue_after_idle("file:///a.rs", deferred_change("file:///a.rs", 2)));
        assert!(
            pull.should_stop("file:///a.rs"),
            "a leftover pull must not write in front of the queued didChange"
        );
    }

    #[test]
    fn a_push_stops_an_in_flight_discovery_pull() {
        let pull = detached_pull();
        assert!(pull.begin("file:///a.rs"));
        pull.store.record_push(
            "file:///a.rs",
            vec![Diagnostic::default()],
            Some(1),
            Some(1),
        );
        assert!(
            pull.should_stop("file:///a.rs"),
            "once the server publishes, the discovery wait must abandon instead of \
             putting textDocument/diagnostic on stdin in front of the next didChange"
        );
    }

    #[test]
    fn a_refresh_is_not_a_first_discovery() {
        let pull = detached_pull();
        assert!(
            pull.still_discovering(),
            "until the server answers or asks for a refresh, we are still learning whether it publishes"
        );
        pull.generation.fetch_add(1, Ordering::AcqRel);
        assert!(
            !pull.still_discovering(),
            "the server has said its answers are stale; the re-pull must not wait for a push"
        );
    }

    #[test]
    fn a_server_that_publishes_is_not_asked() {
        let pull = detached_pull();
        pull.store.record_push(
            "file:///a.rs",
            vec![Diagnostic::default()],
            Some(1),
            Some(1),
        );
        assert!(
            !pull.will_answer(Url::parse("file:///a.rs").unwrap()),
            "a push channel is how this server reports; a pull would second-guess it"
        );
        assert!(
            pull.begin("file:///a.rs"),
            "will_answer must not have claimed the pull slot"
        );
    }
}
