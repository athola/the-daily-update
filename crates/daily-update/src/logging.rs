//! Log file for problems that happen while the interface is on screen

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use jiff::{tz::TimeZone, Timestamp};
use log::{LevelFilter, Log, Metadata, Record};

/// At this size a new log is started. One older log is kept.
const MAX_BYTES: u64 = 1024 * 1024;

/// The crates whose messages are kept. HTTP libraries log whole URLs, and
/// OpenWeatherMap's contain the API key.
const OWN_CRATES: &[&str] = &[
    "daily_update",
    "app",
    "ui",
    "data",
    "api",
    "config",
    "fetch",
    "connectors",
    "ranking",
];

/// Opens the file for each message, because another process can have set it aside
struct FileLog {
    path: PathBuf,
    zone: TimeZone,
}

impl Log for FileLog {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let source = metadata.target().split("::").next().unwrap_or_default();
        OWN_CRATES.contains(&source)
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            let time = self.zone.to_datetime(Timestamp::now());
            let time = time.strftime("%Y-%m-%d %H:%M:%S");
            let line = format!("{time} {} {}\n", record.level(), record.args());
            // In one piece, so that two processes do not mix their lines. A failure to log has
            // nowhere to be reported.
            let _ = append_to(&self.path).and_then(|mut file| file.write_all(line.as_bytes()));
        }
    }

    fn flush(&self) {}
}

fn append_to(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn open(path: &Path, zone: TimeZone) -> Result<FileLog> {
    let is_full = || fs::metadata(path).is_ok_and(|log| log.len() >= MAX_BYTES);
    let file = append_to(path).with_context(|| format!("Failed to open {path:?}"))?;
    if is_full() {
        // Another process can start now too. The one that waits finds a new log, and must not
        // set that aside.
        let _ = file.lock();
        if is_full() {
            fs::rename(path, path.with_extension("log.old"))
                .with_context(|| format!("Failed to rename {path:?}"))?;
        }
    }
    Ok(FileLog {
        path: path.to_path_buf(),
        zone,
    })
}

/// Append this program's messages to the log file from now on, with the time in `zone`
pub fn start(path: &Path, zone: TimeZone) -> Result<()> {
    log::set_boxed_logger(Box::new(open(path, zone)?)).context("A log was already started")?;
    log::set_max_level(LevelFilter::Info);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_programs_messages_are_kept_and_a_full_log_is_set_aside() {
        let name = format!("daily-update-log-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.log");
        fs::write(&path, vec![b'x'; MAX_BYTES as usize]).unwrap();

        let log = open(&path, TimeZone::UTC).unwrap();
        for (target, text) in [("api::weather", "ours"), ("reqwest::connect", "SECRET")] {
            let mut record = Record::builder();
            record.target(target).level(log::Level::Warn);
            log.log(&record.args(format_args!("{text}")).build());
        }
        // Another process sets the log aside, and the first goes on in the new one
        fs::write(&path, vec![b'y'; MAX_BYTES as usize]).unwrap();
        open(&path, TimeZone::UTC).unwrap();
        let mut record = Record::builder();
        record.target("app").level(log::Level::Warn);
        log.log(&record.args(format_args!("ours")).build());
        // A second start continues the same file
        let again = open(&path, TimeZone::UTC).unwrap();
        let mut record = Record::builder();
        record.target("app").level(log::Level::Error);
        again.log(&record.args(format_args!("later")).build());

        let text = fs::read_to_string(&path).unwrap();
        let old = fs::metadata(path.with_extension("log.old")).unwrap().len();
        fs::remove_dir_all(&dir).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].ends_with(" WARN ours"), "{text}");
        assert!(lines[1].ends_with(" ERROR later"), "{text}");
        assert_eq!(old, MAX_BYTES);
    }
}
