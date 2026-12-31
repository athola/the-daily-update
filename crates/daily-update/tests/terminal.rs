//! Runs the real program in a pseudo-terminal, with its own home directory and no network
#![cfg(unix)]

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use data::db::Database;
use data::models::NewsItem;
use data::test_helpers::create_test_news_item;
use jiff::{SignedDuration, Timestamp};
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::io::{fcntl_setfd, FdFlags};
use rustix::process::{kill_process, Pid, Signal};
use rustix::pty::{grantpt, openpt, ptsname, unlockpt, OpenptFlags};
use rustix::termios::{tcsetwinsize, Winsize};

const LEAVE_ALTERNATE_SCREEN: &str = "\u{1b}[?1049l";
const TIMEOUT: Duration = Duration::from_secs(20);

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let name = format!("home-{}-{name}", std::process::id());
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn command(&self, key: Option<&str>) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_daily-update"));
        command
            .env_clear()
            .env("HOME", &self.0)
            .env("TERM", "xterm-256color")
            // Requests fail at once and never leave the machine
            .env("HTTPS_PROXY", broken_proxy());
        for name in ["NEWS_API_KEY", "WEATHER_API_KEY", "TIINGO_API_KEY"] {
            if let Some(key) = key {
                command.env(name, key);
            }
        }
        command
    }

    /// Write a config file where the program looks for it
    fn configure(&self, content: &str) {
        let dirs = [
            ".config/daily-update",
            "Library/Application Support/daily-update",
        ];
        for dir in dirs {
            fs::create_dir_all(self.0.join(dir)).unwrap();
            fs::write(self.0.join(dir).join("config.toml"), content).unwrap();
        }
    }

    /// The process id that an `ENDLESS` connector wrote
    #[track_caller]
    fn wait_for_pid(&self) -> String {
        wait_until("the program was started", || {
            self.read("pid").is_some_and(|pid| pid.ends_with('\n'))
        });
        self.read("pid").unwrap().trim().to_string()
    }

    fn has_config(&self) -> bool {
        self.read("config.toml").is_some()
    }

    fn read(&self, name: &str) -> Option<String> {
        self.find(name)
            .map(|path| fs::read_to_string(path).unwrap())
    }

    /// Find a file by name, wherever it is: the directories differ between systems
    fn find(&self, name: &str) -> Option<PathBuf> {
        fn find(dir: &Path, name: &str) -> Option<PathBuf> {
            fs::read_dir(dir).unwrap().find_map(|entry| {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    find(&path, name)
                } else {
                    path.ends_with(name).then_some(path)
                }
            })
        }
        find(&self.0, name)
    }
}

/// Whether a process has not ended
fn is_running(pid: &str) -> bool {
    let ps = Command::new("ps").args(["-o", "stat=", "-p", pid]).output();
    let state = String::from_utf8(ps.unwrap().stdout).unwrap();
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

#[track_caller]
fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < TIMEOUT, "still not: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A connector whose program writes its process id and then never answers
const ENDLESS: &str = "\n[[connectors]]\ntype = 'command'\ncommand = 'sh'\n\
                       args = ['-c', 'echo $$ > \"$HOME/pid\"; exec sleep 60']\n";

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Without its settings tmux has keys that reach a shell. A stand-in for tmux says what it got.
#[test]
fn the_browser_terminal_starts_only_with_its_settings() {
    let unit = include_str!("../../../contrib/phone/daily-update-terminal.service");
    let settings = include_str!("../../../contrib/phone/tmux.conf");
    let script = unit.split_once("sh -c '").unwrap().1;
    let script = script.split_once("' \\\n").unwrap().0;
    // As systemd reads it
    let script = script.replace("\\\n", " ").replace("$$", "$");

    let home = Home::new("settings");
    let tmux = home.0.join("tmux");
    fs::write(&tmux, "#!/bin/sh\necho \"tmux $*\"\n").unwrap();
    fs::set_permissions(&tmux, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let path = format!("{}:/usr/bin:/bin", home.0.display());
    let file = home.0.join("tmux.conf");
    let run = || {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &script, "sh"]).arg(&file).arg("app");
        let output = command.env("PATH", &path).output().unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        (output.status.success(), said)
    };
    let refused = (
        false,
        format!("{} is missing or was changed\n", file.display()),
    );
    assert_eq!(run(), refused);
    fs::write(&file, "").unwrap();
    assert_eq!(run(), refused);
    fs::write(&file, settings).unwrap();
    let started = "new-session -A -s news app --no-setup";
    let started = format!("tmux -u -L daily-update -f {} {started}\n", file.display());
    assert_eq!(run(), (true, started));
}

/// The address of a proxy that drops every connection
fn broken_proxy() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || listener.incoming().for_each(drop));
        url
    })
}

/// The program running in a pseudo-terminal
struct Session {
    child: Child,
    keyboard: Option<File>,
    screen: Arc<Mutex<String>>,
    reader: Option<JoinHandle<()>>,
    closing: Arc<AtomicBool>,
}

impl Session {
    fn start(mut command: Command, errors_to_terminal: bool) -> Self {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        // Inherited by the program, it would keep the terminal open
        fcntl_setfd(&master, FdFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let path = ptsname(&master, Vec::new()).unwrap();
        let terminal = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path.to_str().unwrap())
            .unwrap();
        let size = Winsize {
            ws_row: 40,
            ws_col: 120,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        tcsetwinsize(&terminal, size).unwrap();

        let child = command
            .stdin(Stdio::from(terminal.try_clone().unwrap()))
            .stdout(Stdio::from(terminal.try_clone().unwrap()))
            .stderr(match errors_to_terminal {
                true => Stdio::from(terminal),
                false => Stdio::null(),
            })
            .spawn()
            .unwrap();

        let keyboard = File::from(master);
        let mut output = keyboard.try_clone().unwrap();
        let screen = Arc::new(Mutex::new(String::new()));
        let closing = Arc::new(AtomicBool::new(false));
        let (seen, stop) = (Arc::clone(&screen), Arc::clone(&closing));
        let reader = std::thread::spawn(move || {
            let wait = Timespec {
                tv_sec: 0,
                tv_nsec: 50_000_000,
            };
            let mut buffer = [0; 4096];
            while !stop.load(Ordering::Relaxed) {
                // Never block in a read, which would keep the terminal open
                if poll(&mut [PollFd::new(&output, PollFlags::IN)], Some(&wait)) == Ok(0) {
                    continue;
                }
                let Ok(length @ 1..) = output.read(&mut buffer) else {
                    return;
                };
                let text = String::from_utf8_lossy(&buffer[..length]);
                seen.lock().unwrap().push_str(&text);
            }
        });
        Self {
            child,
            keyboard: Some(keyboard),
            screen,
            reader: Some(reader),
            closing,
        }
    }

    /// Close the terminal as its window would: it goes away, and the program is told
    fn close_terminal(&mut self) {
        self.closing.store(true, Ordering::Relaxed);
        self.reader.take().unwrap().join().unwrap();
        self.keyboard = None;
        self.signal(Signal::HUP);
    }

    fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.child), signal).unwrap();
    }

    #[track_caller]
    fn wait_for(&self, text: &str) {
        let start = Instant::now();
        while !self.screen.lock().unwrap().contains(text) {
            let screen = self.screen.lock().unwrap().clone();
            assert!(start.elapsed() < TIMEOUT, "no {text:?} in {screen:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn type_text(&mut self, text: &str) {
        let mut keyboard = self.keyboard.as_ref().unwrap();
        keyboard.write_all(text.as_bytes()).unwrap();
    }

    #[track_caller]
    fn wait_for_exit(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(start.elapsed() < TIMEOUT, "still running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_wrong_time_zone_is_reported_at_startup() {
    let home = Home::new("zone");
    let mut command = home.command(Some("key"));
    command.env("TZ", "America/New_Yrok");
    let session = Session::start(command, true);
    session.wait_for("is not a usable time zone and is ignored");
    session.wait_for("Welcome to The Daily Update!");
    let log = home.read("daily-update.log").expect("a log file");
    assert!(log.contains("not a usable time zone"), "{log}");
}

#[test]
fn first_run_sets_up_and_the_terminal_is_restored_on_exit() {
    let home = Home::new("run");
    let mut session = Session::start(home.command(Some("key")), true);
    session.wait_for("Welcome to The Daily Update!");
    // Accept every default
    session.type_text("\n\n\n");
    session.wait_for("STOCKS");
    assert!(home.has_config());
    session.wait_for("⚠");
    let log = home.read("daily-update.log").expect("a log file");
    assert!(log.contains("newsapi fetch: Could not connect"), "{log}");
    session.type_text("q");
    assert!(session.wait_for_exit().success());
    session.wait_for(LEAVE_ALTERNATE_SCREEN);

    let database = home.find("data.db").unwrap();
    let aged = |days: i64| NewsItem {
        connector: "gone".to_string(),
        id: format!("{days} days"),
        published_at: Timestamp::now() - SignedDuration::from_hours(24 * days),
        fetched_at: Timestamp::now() - SignedDuration::from_hours(24 * days),
        ..create_test_news_item("Old")
    };
    let stored = || {
        let db = Database::open(&database).unwrap();
        let news = db.get_news_between(Timestamp::UNIX_EPOCH, Timestamp::now(), 100);
        news.unwrap().len()
    };
    let db = Database::open(&database).unwrap();
    // The older of them can no longer be browsed
    for days in [8, 6] {
        db.store_news(&[aged(days)]).unwrap();
    }
    assert_eq!(stored(), 2);
    // A later fetch of that connector, so that the story is not among its latest
    db.set_batch_time("gone", Timestamp::now()).unwrap();
    drop(db);

    // Set up now, so it starts at once. Being asked to stop is a normal exit.
    for signal in [Signal::TERM, Signal::HUP] {
        let mut session = Session::start(home.command(Some("key")), true);
        session.wait_for("STOCKS");
        session.signal(signal);
        assert!(session.wait_for_exit().success(), "{signal:?}");
        session.wait_for(LEAVE_ALTERNATE_SCREEN);
    }
    assert_eq!(stored(), 1, "old news is deleted at startup");
}

/// Reading from a closed terminal never returns and printing to one fails, so neither the
/// main loop nor an error message can be relied on. Whichever of the main loop and the
/// signal handler is first ends the program.
#[test]
fn closing_the_terminal_ends_the_program() {
    let home = Home::new("close");
    for errors_to_terminal in [true, false] {
        let mut session = Session::start(home.command(Some("key")), errors_to_terminal);
        if errors_to_terminal {
            session.wait_for("Welcome to The Daily Update!");
            session.type_text("\n\n\n");
        }
        session.wait_for("STOCKS");
        // Close it while the program waits for a key
        std::thread::sleep(Duration::from_millis(300));
        session.close_terminal();
        let status = session.wait_for_exit();
        assert!(status.code().is_some(), "crashed: {status}");
    }
}

/// They are in process groups of their own, which are not told that the terminal closed
#[test]
fn closing_the_terminal_stops_the_programs_that_fetch_stories() {
    let home = Home::new("programs");
    let mut session = Session::start(home.command(Some("key")), true);
    session.wait_for("Welcome to The Daily Update!");
    session.type_text("\n\n\n");
    session.wait_for("STOCKS");
    session.type_text("q");
    assert!(session.wait_for_exit().success());

    let config = home.find("config.toml").unwrap();
    let content = fs::read_to_string(&config).unwrap() + ENDLESS;
    fs::write(&config, content).unwrap();

    let mut session = Session::start(home.command(Some("key")), true);
    session.wait_for("STOCKS");
    let pid = home.wait_for_pid();
    session.close_terminal();
    session.wait_for_exit();
    wait_until("the program has ended", || !is_running(&pid));
}

#[test]
fn missing_keys_stop_the_program_after_setup() {
    let home = Home::new("keys");
    let mut child = home
        .command(None)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"n\nn\n\n\n\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("export TIINGO_API_KEY"), "{message}");
    assert!(home.has_config());
}

/// Whoever reaches the app in a browser must not be able to enter keys
#[test]
fn without_setup_missing_keys_are_shown_and_not_asked_for() {
    let home = Home::new("no-setup");
    let mut command = home.command(None);
    command.arg("--no-setup");
    let mut session = Session::start(command, false);
    session.wait_for("TIINGO_API_KEY");
    session.type_text("q");
    assert!(session.wait_for_exit().success());
    assert!(!home.has_config());
}

#[test]
fn closing_the_input_cancels_setup_without_saving() {
    let home = Home::new("cancel");
    let output = home.command(None).stdin(Stdio::null()).output().unwrap();
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("Setup cancelled"), "{message}");
    assert!(!home.has_config());
}

/// Neither a terminal nor keys are needed, so a timer can run it. Without a connection the
/// page says what is wrong and keeps the stories saved before.
#[test]
fn the_phone_page_is_written_without_a_terminal_and_keeps_saved_stories() {
    let home = Home::new("phone");
    let folder = home.0.join("site");
    let run = || {
        let mut command = home.command(None);
        command.arg("phone").arg(&folder).stdin(Stdio::null());
        command.output().unwrap()
    };
    let today = || fs::read_to_string(folder.join("today.json")).unwrap();

    let output = run();
    let message = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{message}");
    assert!(
        today().contains("hackernews: Could not connect"),
        "{}",
        today()
    );
    assert!(
        today().contains("WEATHER_API_KEY is missing"),
        "{}",
        today()
    );
    let page = fs::read_to_string(folder.join("index.html")).unwrap();
    assert!(page.contains("today.json"));

    let db = Database::open(&home.find("data.db").unwrap()).unwrap();
    db.store_news(&[NewsItem {
        connector: "hackernews".to_string(),
        ..create_test_news_item("Saved before")
    }])
    .unwrap();
    drop(db);
    assert!(run().status.success());
    assert!(today().contains("Saved before"), "{}", today());
    let unfinished = fs::read_dir(&folder).unwrap().filter(|entry| {
        let name = entry.as_ref().unwrap().file_name();
        name.to_string_lossy().contains("new")
    });
    assert_eq!(unfinished.count(), 0);
}

/// Ctrl-C included, which a terminal sends as a signal while there is no interface
#[test]
fn stopping_the_phone_page_changes_nothing_and_stops_programs() {
    let home = Home::new("phone-stop");
    let folder = home.0.join("site");
    let phone = || {
        let mut command = home.command(None);
        command.arg("phone").arg(&folder).stdin(Stdio::null());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        command
    };
    home.configure("connectors = []");
    assert!(phone().status().unwrap().success());
    let today = fs::read(folder.join("today.json")).unwrap();

    home.configure(ENDLESS);
    for signal in [Signal::TERM, Signal::INT] {
        let mut child = phone().spawn().unwrap();
        let pid = home.wait_for_pid();
        kill_process(Pid::from_child(&child), signal).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(1), "{signal:?}");
        wait_until("the program has ended", || !is_running(&pid));
        assert_eq!(fs::read(folder.join("today.json")).unwrap(), today);
        fs::remove_file(home.0.join("pid")).unwrap();
    }
    let log = home.read("daily-update.log").unwrap();
    assert!(log.contains("ERROR Asked to stop"), "{log}");
}

#[test]
fn the_phone_page_goes_beside_the_database_and_names_what_is_wrong_with_the_config() {
    let home = Home::new("phone-config");
    home.configure("connectors = []\n[general]\nvim = true");
    let run = || {
        let mut command = home.command(None);
        command.env("NEWS_API_KEY", "not a key").arg("phone");
        command.stdin(Stdio::null()).output().unwrap()
    };
    let output = run();
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{message}");
    let page = home.find("data.db").unwrap().with_file_name("phone");
    let printed = String::from_utf8(output.stdout).unwrap();
    assert_eq!(Path::new(printed.trim()), page.join("index.html"));

    let today = home.read("today.json").unwrap();
    for text in ["ignored: general.vim.", "NEWS_API_KEY does not hold"] {
        assert!(message.contains(text), "{message}");
        assert!(today.contains(text), "{today}");
    }

    // An error that stops everything is in the log, and the page says that there is one
    home.configure("connectors = 'SECRET'");
    let output = run();
    assert_eq!(output.status.code(), Some(1));
    let today = home.read("today.json").unwrap();
    assert!(today.contains("The last update failed"), "{today}");
    let log = home.read("daily-update.log").unwrap();
    assert!(log.contains(" ERROR "), "{log}");
    assert!(!(log + &today).contains("SECRET"));
}

#[test]
fn an_unknown_command_is_refused() {
    let home = Home::new("usage");
    let output = home.command(None).arg("fone").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("daily-update phone"), "{message}");
    assert!(!home.has_config());
}
