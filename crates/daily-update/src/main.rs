//! The Daily Update - Terminal news aggregator

mod keys;
mod logging;
mod phone;

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use crossterm::event::{self, Event};
use jiff::tz::TimeZone;
use ratatui::{backend::Backend, Terminal};
use tokio::runtime::Runtime;

use app::App;
use config::settings::Config;
use config::setup::{display_banner, run_setup_wizard};
use data::db::Database;

/// Set when any thread panics. The panic hook gives the terminal back, so the interface
/// must not go on drawing.
static PANICKED: AtomicBool = AtomicBool::new(false);

const CRASHED: &str = "Stopped because a background task crashed";

/// How long a normal exit may take after a request to stop
#[cfg(unix)]
const EXIT_GRACE: Duration = Duration::from_secs(1);

fn main() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Failed to start the async runtime")?;
    let handle = runtime.handle().clone();
    let runtime = Arc::new(Mutex::new(Some(runtime)));
    let result = handle.block_on(run(&runtime));
    if let Err(e) = &result {
        // A timer that runs this has nobody who reads what is printed
        log::error!("{e:#}");
    }
    stop(&runtime);
    result
}

/// The runtime, until it is stopped
type SharedRuntime = Arc<Mutex<Option<Runtime>>>;

/// End all tasks, and with them the programs that connectors started. Exiting the process
/// would leave those running.
fn stop(runtime: &SharedRuntime) {
    // Held until the end, so that a second caller waits for the first
    let mut runtime = runtime.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(runtime) = runtime.take() {
        // Dropping it would wait for blocking work such as a stalled DNS lookup
        runtime.shutdown_timeout(Duration::from_secs(1));
    }
}

/// What the program was asked to do
#[derive(Debug, PartialEq)]
enum Task {
    /// Show the news in the terminal, and first ask for keys that are missing if `setup`
    Show { setup: bool },
    /// Fetch the news once and write a page for a phone, into this folder or the usual one
    Phone(Option<PathBuf>),
}

const USAGE: &str = "Usage:
  daily-update                  show the news in the terminal
  daily-update --no-setup       the same, but never ask for missing keys
  daily-update phone [FOLDER]   fetch the news and write a web page for a phone";

fn parse_arguments(arguments: impl IntoIterator<Item = OsString>) -> Result<Task> {
    let mut arguments = arguments.into_iter();
    let task = match arguments.next() {
        None => Task::Show { setup: true },
        Some(name) if name == "--no-setup" => Task::Show { setup: false },
        Some(name) if name == "phone" => {
            let folder = arguments.next();
            // Most likely a wish for help or an unset variable, and not a name
            let is_mistake =
                |name: &OsString| name.is_empty() || name.to_string_lossy().starts_with('-');
            if folder.as_ref().is_some_and(is_mistake) {
                bail!(USAGE);
            }
            Task::Phone(folder.map(PathBuf::from))
        }
        Some(_) => bail!(USAGE),
    };
    match arguments.next() {
        None => Ok(task),
        Some(_) => bail!(USAGE),
    }
}

async fn run(runtime: &SharedRuntime) -> Result<()> {
    let task = parse_arguments(std::env::args_os().skip(1))?;
    let (zone, zone_problem) = local_zone(std::env::var_os("TZ").as_deref());
    // The interface covers anything printed, so problems go to a file as well
    if let Err(e) = Config::log_path().and_then(|path| logging::start(&path, zone.clone())) {
        eprintln!("Warning: no log will be kept: {e:#}");
    }
    let mut warnings: Vec<String> = zone_problem.into_iter().collect();
    match task {
        Task::Phone(folder) => update_phone_page(folder, zone, warnings, runtime).await,
        Task::Show { setup } => {
            let first_run = !Config::config_path()?.exists();
            let mut config = load_config(&mut warnings)?;
            if setup {
                ensure_keys(&mut config, first_run)?;
            }
            show(open_app(config, zone)?, runtime).await
        }
    }
}

/// Load the config and report what is wrong with it, after the `warnings` so far
fn load_config(warnings: &mut Vec<String>) -> Result<Config> {
    let config = Config::load();
    if let Ok(config) = &config {
        if !config.unknown_keys.is_empty() {
            warnings.push(format!(
                "the config file has unknown settings, which are ignored: {}. If setup runs, it \
                 leaves them out and keeps the old file as config.toml.bak",
                config.unknown_keys.join(", ")
            ));
        }
        for key in config.malformed_env_keys() {
            warnings.push(format!(
                "the environment variable {key} does not hold an API key and is ignored"
            ));
        }
    }
    // Printed before the interface starts, which then covers them
    for warning in warnings {
        eprintln!("Warning: {warning}");
        log::warn!("{warning}");
    }
    config
}

async fn show(mut app: App, runtime: &SharedRuntime) -> Result<()> {
    app.start_fetch();

    // `try_init` also makes panics restore the terminal before printing
    match ratatui::try_init() {
        Ok(mut terminal) => {
            watch_for_panics();
            let result = run_app(&mut terminal, &mut app, runtime).await;
            if ratatui::try_restore().is_err() {
                // Dropping `terminal` would print to it and panic
                std::mem::forget(terminal);
                return result.and(Err(anyhow!("The terminal is gone")));
            }
            result
        }
        Err(e) => {
            let _ = ratatui::try_restore();
            Err(e).context("Failed to set up the terminal")
        }
    }
}

/// Fetch the news once and write the page. A timer runs this, so there is nobody to ask for
/// keys. The page says which are missing, and also when nothing could be fetched at all.
async fn update_phone_page(
    folder: Option<PathBuf>,
    zone: TimeZone,
    mut warnings: Vec<String>,
    runtime: &SharedRuntime,
) -> Result<()> {
    let folder = match folder {
        Some(folder) => folder,
        None => Config::database_path()?.with_file_name("phone"),
    };
    // Before anything is fetched for nothing
    phone::refuse_other_site(&folder)?;

    let opened = load_config(&mut warnings).and_then(|config| open_app(config, zone));
    let mut app = match opened {
        Ok(app) => app,
        Err(e) => {
            if let Err(e) = phone::write_failure(&folder) {
                log::error!("The page does not say that the update failed: {e:#}");
            }
            return Err(e);
        }
    };
    let end = fetch_once(&mut app, runtime).await;
    match end {
        End::Stopped => bail!("Asked to stop before everything was fetched"),
        End::Crashed => {
            let missing = "a part of the update crashed, so something can be missing, \
                           see daily-update.log";
            warnings.push(missing.to_string());
        }
        End::Finished => {}
    }
    phone::write(&app, warnings, &folder)?;
    println!("{}", folder.join("index.html").display());
    if end == End::Crashed {
        bail!(CRASHED);
    }
    Ok(())
}

/// Run setup on first launch, and whenever a key is missing or malformed
fn ensure_keys(config: &mut Config, first_run: bool) -> Result<()> {
    if first_run || !config.missing_api_keys().is_empty() {
        display_banner();
        run_setup_wizard(config)?;
    }
    let missing = config.missing_api_keys();
    if !missing.is_empty() {
        eprintln!("Error: Missing or invalid API keys. Please set environment variables:");
        for key in missing {
            eprintln!("  export {}=\"your-key\"", key);
        }
        std::process::exit(1);
    }
    Ok(())
}

fn open_app(config: Config, zone: TimeZone) -> Result<App> {
    let db = Database::open(&Config::database_path()?)?;
    if let Err(e) = db.prune_news_older_than_days(app::NEWS_HISTORY_DAYS) {
        log::warn!("Old news not deleted: {e}");
    }
    Ok(App::new(config, db, zone))
}

/// How a fetch ended
#[derive(Debug, PartialEq)]
enum End {
    Finished,
    /// A part of it crashed, and the rest is there
    Crashed,
    /// Someone asked the program to stop
    Stopped,
}

/// Fetch everything and wait for it
async fn fetch_once(app: &mut App, runtime: &SharedRuntime) -> End {
    watch_for_panics();
    let terminated = watch_for_termination(Arc::clone(runtime));
    app.start_fetch();
    while app.fetching {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if terminated.load(Ordering::Relaxed) {
            return End::Stopped;
        }
        app.process_fetch_updates();
    }
    if PANICKED.load(Ordering::Relaxed) {
        End::Crashed
    } else {
        End::Finished
    }
}

/// The time zone to use, and what is wrong with the configured one. A typing error in `TZ`
/// must not silently move every day to UTC.
fn local_zone(configured: Option<&OsStr>) -> (TimeZone, Option<String>) {
    if let Some(name) = configured {
        if let Ok(zone) = TimeZone::try_system_with_tz_env(Some(name.as_encoded_bytes())) {
            return (zone, None);
        }
        let (zone, problem) = local_zone(None);
        let ignored = format!("TZ={name:?} is not a usable time zone and is ignored");
        let problems: Vec<String> = [ignored].into_iter().chain(problem).collect();
        return (zone, Some(problems.join("; ")));
    }
    match TimeZone::try_system_with_tz_env(None) {
        Ok(zone) => (zone, None),
        Err(e) => {
            let problem = format!("the computer's time zone is unknown, so UTC is used: {e}");
            (TimeZone::UTC, Some(problem))
        }
    }
}

fn watch_for_panics() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        PANICKED.store(true, Ordering::Relaxed);
        log::error!("{info}");
        report(info);
    }));
}

async fn run_app<B>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    runtime: &SharedRuntime,
) -> Result<()>
where
    B: Backend<Error: std::error::Error + Send + Sync + 'static>,
{
    let terminated = watch_for_termination(Arc::clone(runtime));

    while app.is_running() {
        if PANICKED.load(Ordering::Relaxed) {
            bail!(CRASHED);
        }
        app.process_fetch_updates();
        terminal.draw(|frame| ui::layout::render(frame, app))?;

        // Handle input with timeout for async updates
        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                keys::handle_key(app, key);
            }
        }

        // Leave normally when asked to stop, so the terminal is restored
        if terminated.load(Ordering::Relaxed) {
            app.quit();
        }
    }

    Ok(())
}

/// Set when the process is asked to stop or its terminal closes. Ctrl-C asks too, except
/// while the interface is on screen, which reads it as a key.
#[cfg(unix)]
fn watch_for_termination(runtime: SharedRuntime) -> Arc<AtomicBool> {
    use tokio::signal::unix::{signal, SignalKind};

    let requested = Arc::new(AtomicBool::new(false));
    // Registered here, so no signal is missed once the interface is on screen
    let listen = || -> std::io::Result<_> {
        Ok((
            signal(SignalKind::terminate())?,
            signal(SignalKind::hangup())?,
            signal(SignalKind::interrupt())?,
        ))
    };
    let (mut terminate, mut hangup, mut interrupt) = match listen() {
        Ok(signals) => signals,
        Err(e) => {
            log::warn!("Requests to stop will end the program without cleaning up: {e}");
            return requested;
        }
    };
    let request = Arc::clone(&requested);
    tokio::spawn(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
            _ = interrupt.recv() => {}
        }
        request.store(true, Ordering::Relaxed);

        // Once the terminal is gone, `event::poll` never returns and the main loop
        // cannot leave by itself
        tokio::time::sleep(EXIT_GRACE).await;
        // A task cannot stop the runtime that it runs on
        std::thread::spawn(move || {
            let _ = ratatui::try_restore();
            stop(&runtime);
            std::process::exit(1);
        });
    });
    requested
}

#[cfg(not(unix))]
fn watch_for_termination(_: SharedRuntime) -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, buffer::Buffer};

    #[test]
    fn arguments_choose_the_task() {
        let parse = |arguments: &[&str]| parse_arguments(arguments.iter().map(OsString::from));
        assert_eq!(parse(&[]).unwrap(), Task::Show { setup: true });
        let shown = parse(&["--no-setup"]).unwrap();
        assert_eq!(shown, Task::Show { setup: false });
        assert_eq!(parse(&["phone"]).unwrap(), Task::Phone(None));
        let folder = Task::Phone(Some("site".into()));
        assert_eq!(parse(&["phone", "site"]).unwrap(), folder);
        for wrong in [
            &["--help"][..],
            &["phone", "a", "b"],
            &["phone", "--help"],
            &["phone", ""],
            &["--no-setup", "a"],
        ] {
            assert_eq!(parse(wrong).unwrap_err().to_string(), USAGE);
        }
    }

    #[test]
    fn an_unusable_time_zone_is_reported_and_the_computers_own_is_used() {
        let (own, _) = local_zone(None);
        let (zone, problem) = local_zone(Some("America/New_Yrok".as_ref()));
        assert_eq!(zone, own);
        let problem = problem.unwrap();
        assert!(
            problem.contains("TZ=\"America/New_Yrok\" is not"),
            "{problem}"
        );

        let tokyo = TimeZone::get("Asia/Tokyo").unwrap();
        assert_eq!(local_zone(Some("Asia/Tokyo".as_ref())), (tokyo, None));
    }

    #[tokio::test]
    async fn a_crash_in_the_background_ends_the_program_without_drawing() {
        let mut app = App::new(
            Config::default(),
            Database::in_memory().unwrap(),
            TimeZone::UTC,
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let empty = Buffer::empty(*terminal.backend().buffer().area());

        watch_for_panics();
        let crash = tokio::spawn(async { panic!("this test crashes a task on purpose") });
        assert!(crash.await.is_err());

        let result = run_app(&mut terminal, &mut app, &SharedRuntime::default()).await;
        let error = result.unwrap_err().to_string();
        assert_eq!(error, "Stopped because a background task crashed");
        assert_eq!(terminal.backend().buffer(), &empty);

        // The page is written with what is there, and says that something is missing
        let end = fetch_once(&mut app, &SharedRuntime::default()).await;
        assert_eq!(end, End::Crashed);
    }
}
