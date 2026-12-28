//! The Daily Update - Terminal news aggregator

mod keys;
mod logging;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use crossterm::event::{self, Event};
use ratatui::DefaultTerminal;

use app::App;
use config::settings::Config;
use config::setup::{display_banner, run_setup_wizard};
use data::db::Database;

/// Set when any thread panics. The panic hook gives the terminal back, so the interface
/// must not go on drawing.
static PANICKED: AtomicBool = AtomicBool::new(false);

/// How long a normal exit may take after a request to stop
#[cfg(unix)]
const EXIT_GRACE: Duration = Duration::from_secs(1);

fn main() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Failed to start the async runtime")?;
    let result = runtime.block_on(run());

    // Dropping the runtime would wait for blocking work such as a stalled DNS lookup
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

async fn run() -> Result<()> {
    // The interface covers anything printed, so problems go to a file as well
    if let Err(e) = Config::log_path().and_then(|path| logging::start(&path)) {
        eprintln!("Warning: no log will be kept: {e:#}");
    }

    // Load or create configuration
    let first_run = !Config::config_path()?.exists();
    let mut config = Config::load()?;
    if !config.unknown_keys.is_empty() {
        eprintln!(
            "Warning: the config file has unknown settings, which are ignored: {}\n\
             If setup runs, it leaves them out and keeps the old file as config.toml.bak",
            config.unknown_keys.join(", ")
        );
    }

    // Run setup on first launch, and whenever a key is missing or malformed
    if first_run || !config.has_api_keys() {
        display_banner();
        run_setup_wizard(&mut config)?;
    }

    // Check if we have API keys after setup
    if !config.has_api_keys() {
        eprintln!("Error: Missing or invalid API keys. Please set environment variables:");
        for key in config.missing_api_keys() {
            eprintln!("  export {}=\"your-key\"", key);
        }
        std::process::exit(1);
    }

    // Initialize database
    let db_path = Config::database_path()?;
    let db = Database::open(&db_path)?;

    // Prune stale data on startup
    if let Err(e) = db.prune_news_older_than_days(app::NEWS_HISTORY_DAYS) {
        log::warn!("Old news not deleted: {e}");
    }

    // Create application state
    let mut app = App::new(config, db);

    // Start initial background fetch
    app.start_fetch();

    // `try_init` also makes panics restore the terminal before printing
    match ratatui::try_init() {
        Ok(mut terminal) => {
            watch_for_panics();
            let result = run_app(&mut terminal, &mut app).await;
            if ratatui::try_restore().is_err() {
                // The terminal is gone. Dropping `terminal` would print to it and panic.
                std::process::exit(1);
            }
            result
        }
        Err(e) => {
            let _ = ratatui::try_restore();
            Err(e).context("Failed to set up the terminal")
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

async fn run_app(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let terminated = Terminated::watch();

    while app.is_running() {
        // Process any pending fetch updates
        app.process_fetch_updates();

        // Draw UI
        terminal.draw(|frame| ui::layout::render(frame, app))?;

        // Handle input with timeout for async updates
        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                keys::handle_key(app, key);
            }
        }

        if PANICKED.load(Ordering::Relaxed) {
            bail!("Stopped because a background task crashed");
        }
        // Leave normally when asked to stop, so the terminal is restored
        if terminated.is_requested() {
            app.quit();
        }
    }

    Ok(())
}

/// Notices when the process is asked to stop or its terminal closes
struct Terminated(Arc<AtomicBool>);

impl Terminated {
    #[cfg(unix)]
    fn watch() -> Self {
        use tokio::signal::unix::{signal, SignalKind};

        let requested = Arc::new(AtomicBool::new(false));
        // Registered here, so no signal is missed once the interface is on screen
        let (Ok(mut terminate), Ok(mut hangup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
        ) else {
            return Self(requested);
        };
        let request = Arc::clone(&requested);
        tokio::spawn(async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = hangup.recv() => {}
            }
            request.store(true, Ordering::Relaxed);

            // Once the terminal is gone, `event::poll` never returns and the main loop
            // cannot leave by itself
            tokio::time::sleep(EXIT_GRACE).await;
            let _ = ratatui::try_restore();
            std::process::exit(1);
        });
        Self(requested)
    }

    #[cfg(not(unix))]
    fn watch() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    fn is_requested(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}
