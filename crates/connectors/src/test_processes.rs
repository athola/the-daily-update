//! Checks that programs started by a test do not outlive it

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Shell code that starts a program and writes its process id to a file
pub(crate) fn sleeper(name: &str) -> (String, PathBuf) {
    let marker = std::env::temp_dir().join(format!("{name}-pid-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let script = format!("sleep 60 & echo $! > '{}'; wait", marker.display());
    (script, marker)
}

pub(crate) fn assert_stopped(marker: &Path) {
    let pid = std::fs::read_to_string(marker).unwrap();
    std::fs::remove_file(marker).unwrap();
    let alive = || {
        std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
            .is_ok_and(|stat| !stat.contains(") Z "))
    };
    wait_until("the process has ended", || !alive());
}

pub(crate) fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
