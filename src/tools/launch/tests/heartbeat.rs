//! Wait for observable fixture progress, not for a fixed sampling interval.
use super::beats;
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) fn wait_for_heartbeat_after(directory: &Path, baseline: u64, budget: Duration) -> bool {
    let started = Instant::now();
    loop {
        if beats(directory) > baseline {
            return true;
        }
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

/// The fixture may be scheduled late, but it must make real progress after
/// the transition under test. An existing heartbeat is not evidence of that.
pub(super) fn wait_for_new_heartbeat(directory: &Path) -> bool {
    wait_for_heartbeat_after(directory, beats(directory), Duration::from_secs(5))
}

#[test]
fn a_delayed_heartbeat_is_observed_but_old_activity_does_not_count() {
    use crate::test_support::Directory;
    use std::io::Write;

    let fixture = Directory::new();
    let heartbeat = fixture.path().join("heartbeat");
    std::fs::write(&heartbeat, b"x").unwrap();
    let baseline = beats(fixture.path());
    assert!(!wait_for_heartbeat_after(
        fixture.path(),
        baseline,
        Duration::ZERO
    ));

    let writer = std::thread::spawn(move || {
        // Model a heartbeat arriving after the former 400 ms sample window.
        std::thread::sleep(Duration::from_millis(650));
        std::fs::OpenOptions::new()
            .append(true)
            .open(heartbeat)
            .unwrap()
            .write_all(b"x")
            .unwrap();
    });
    let progressed = wait_for_heartbeat_after(fixture.path(), baseline, Duration::from_secs(5));
    writer.join().unwrap();
    assert!(
        progressed,
        "the fixture wrote a new heartbeat after the delay"
    );
    assert!(!wait_for_heartbeat_after(
        fixture.path(),
        beats(fixture.path()),
        Duration::ZERO
    ));
}
