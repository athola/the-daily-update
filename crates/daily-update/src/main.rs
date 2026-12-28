//! The Daily Update - Terminal news aggregator

mod keys;

use std::time::Duration;

use anyhow::{Context, Result};
use crossterm::event::{self, Event};
use ratatui::DefaultTerminal;

use app::App;
use config::settings::Config;
use config::setup::{display_banner, run_setup_wizard};
use data::db::Database;

const NEWS_RETENTION_DAYS: u32 = 7;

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
    // Load or create configuration
    let first_run = !Config::config_path()?.exists();
    let mut config = Config::load()?;

    // Run first-time setup if needed
    if first_run || !config.has_api_keys() {
        display_banner();
        run_setup_wizard(&mut config)?;
    }

    // Check if we have API keys after setup
    if !config.has_api_keys() {
        eprintln!("Error: Missing API keys. Please set environment variables:");
        for key in config.missing_api_keys() {
            eprintln!("  export {}=\"your-key\"", key);
        }
        std::process::exit(1);
    }

    // Initialize database
    let db_path = Config::database_path()?;
    let db = Database::open(&db_path)?;

    // Prune stale data on startup
    if let Err(e) = db.prune_news_older_than_days(NEWS_RETENTION_DAYS) {
        eprintln!("Warning: failed to prune old data: {}", e);
    }

    // Create application state
    let mut app = App::new(config, db);

    // Start initial background fetch
    app.start_fetch();

    // `try_init` also makes panics restore the terminal before printing
    let result = match ratatui::try_init() {
        Ok(mut terminal) => run_app(&mut terminal, &mut app).await,
        Err(e) => Err(e).context("Failed to set up the terminal"),
    };
    ratatui::restore();
    result
}

async fn run_app(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let mut terminated = std::pin::pin!(termination());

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

        // Leave normally when asked to stop, so the terminal is restored
        tokio::select! {
            biased;
            () = &mut terminated => app.quit(),
            () = std::future::ready(()) => {}
        }
    }

    Ok(())
}

/// Wait until the process is asked to stop or its terminal closes
#[cfg(unix)]
async fn termination() {
    use tokio::signal::unix::{signal, SignalKind};

    let (Ok(mut terminate), Ok(mut hangup)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = hangup.recv() => {}
    }
}

#[cfg(not(unix))]
async fn termination() {
    std::future::pending().await
}
