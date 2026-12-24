//! What a test says when this machine's adapter keeps it from checking what
//! it is for. The test harness hides what a passing test prints, so these
//! lines go past it, and `scripts/run_tests.py` lists them at its end: a test
//! that returned early is no proof.

use std::io::Write;

use super::Gpu;

/// Say what this test program draws with.
pub fn drawn_with(gpu: &Gpu) {
    let adapter = gpu.adapter_summary();
    let kind = if adapter.software { " (software)" } else { "" };
    line(&format!("drawn with: {}{kind}\n", adapter.name));
}

/// Say that the calling test did not check what it is for, or only in part,
/// and why.
pub fn not_run(why: &str) {
    let thread = std::thread::current();
    line(&format!(
        "not run: {}: {why}\n",
        thread.name().unwrap_or("a test")
    ));
}

/// For a test that needs rays: say so if the device traces none, or fail
/// under `scripts/run_tests.py --rays`. The helpers that hand out a device
/// with ray queries call this.
#[track_caller]
pub fn asked_for_rays(gpu: &Gpu) {
    if let Some(refusal) = gpu.ray_refusal() {
        assert!(
            std::env::var_os("RUSTY_TESTS_NEED_RAYS").is_none(),
            "this test needs rays: {refusal}"
        );
        not_run(&format!("no rays ({refusal})"));
    }
}

fn line(text: &str) {
    // One write, so that lines of several tests stay whole.
    let _ = std::io::stderr().write_all(text.as_bytes());
}
