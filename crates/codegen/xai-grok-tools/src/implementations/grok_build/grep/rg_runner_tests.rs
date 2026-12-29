use std::fs;
use std::time::Duration;

use tempfile::TempDir;

use super::*;
use crate::implementations::grok_build::grep::GrepTool;
use crate::implementations::grok_build::grep::card::finalize_grep;
use crate::implementations::grok_build::grep::offer::GrepSource;
use crate::implementations::grok_build::grep::tests::make_grep_input;
use crate::implementations::grok_build::grep::{GrepStep, prepare_grep};
use crate::types::resources::{Cwd, Resources};
use crate::types::tool_metadata::test_ctx;

/// A cancelled tool future drops the `Child` before any wait/kill path
/// runs; the spawn config must kill rg on drop.
#[cfg(unix)]
#[tokio::test]
async fn dropping_spawned_grep_child_kills_rg() {
    let tmp = TempDir::new().unwrap();
    // Overflow the stdout pipe so rg blocks on write and stays alive until killed.
    let line = format!("needle {}\n", "x".repeat(120));
    fs::write(tmp.path().join("big.txt"), line.repeat(20_000)).unwrap();

    let input = make_grep_input("needle");
    let output_mode = OutputMode::Content;
    let args = RgArgs {
        program: crate::implementations::grok_build::grep::ripgrep::rg_path().expect("rg path"),
        input: &input,
        output_mode: &output_mode,
        root: tmp.path(),
        globs: &[],
    };
    let rg = RgRunner::spawn(args.into_command()).expect("spawn rg");
    let pid = rg.child.id().expect("child pid");

    // Hold the read end open (no EPIPE death) and drop the child mid-run.
    let RgRunner {
        child,
        stdout: stdout_pipe,
        ..
    } = rg;
    drop(child);

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !xai_tty_utils::process_not_running(pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "rg (pid {pid}) still running 5s after its Child was dropped, leaked"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(stdout_pipe);
}

/// No FileSystem resource: prepare_grep must not spawn sidecar `rg`, even when
/// `RG_BIN_PATH` names a binary that is not there.
#[tokio::test]
async fn prepare_grep_without_offer_does_not_spawn_sidecar_rg() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("a.txt"), "needle in haystack\n").unwrap();

    let mut resources = Resources::new();
    resources.insert(Cwd(tmp.path().to_path_buf()));
    let shared = resources.into_shared();
    let input = make_grep_input("needle");

    let missing = tmp.path().join("no-such-rg-binary");
    let previous_rg_bin_path = std::env::var("RG_BIN_PATH").ok();
    // Test-only: prove a missing sidecar binary is not a spawn failure here.
    // SAFETY: nextest runs this test in its own process; Drop restores the var.
    unsafe {
        std::env::set_var("RG_BIN_PATH", &missing);
    }
    struct RestoreRgBinPath(Option<String>);
    impl Drop for RestoreRgBinPath {
        fn drop(&mut self) {
            match &self.0 {
                // SAFETY: same process as the set above; restores the prior value.
                Some(value) => unsafe { std::env::set_var("RG_BIN_PATH", value) },
                None => unsafe { std::env::remove_var("RG_BIN_PATH") },
            }
        }
    }
    let _restore = RestoreRgBinPath(previous_rg_bin_path);

    let step = prepare_grep(&test_ctx(shared.clone()), &input)
        .await
        .expect("prepare_grep");
    let ready = match step {
        GrepStep::Ready(ready) => ready,
        GrepStep::Early(out) => panic!("expected Ready, got Early spawn failure: {out:?}"),
    };
    assert!(
        matches!(ready.source, GrepSource::Embedded),
        "no FileSystem offer must use in-process search, not sidecar rg"
    );
    let embedded_text = String::from_utf8_lossy(&ready.stdout_buf);
    assert!(
        embedded_text.contains("needle"),
        "embedded stdout must contain the needle: {embedded_text}"
    );
    let from_buf = finalize_grep(
        ready.stdout_buf.clone(),
        false,
        Vec::new(),
        ready.exit_code,
        &ready.config,
    );
    let from_buf_text = String::from_utf8_lossy(&from_buf.stdout);
    assert!(
        from_buf_text.contains("needle"),
        "finalize_grep of embedded stdout must contain the needle: {from_buf_text}"
    );

    let output = xai_tool_runtime::Tool::run(&GrepTool, test_ctx(shared), input)
        .await
        .expect("run");
    let card = String::from_utf8_lossy(&output.stdout);
    assert!(
        card.contains("needle"),
        "Operator-visible result must contain the needle: {card}"
    );
}
