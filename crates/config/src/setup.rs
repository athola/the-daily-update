//! First-run setup wizard

use anyhow::Result;
use std::io::{self, Write};

use super::settings::Config;

/// Display security guidance
fn display_security_guidance() {
    println!(
        r#"
╭─────────────────── API Key Security ───────────────────╮
│                                                        │
│  Your API keys grant access to paid services.          │
│  Keep them secure:                                     │
│                                                        │
│  ✓ Use environment variables (recommended)             │
│    export NEWS_API_KEY="your-key"                      │
│                                                        │
│  ✓ Or use a .env file (add to .gitignore)              │
│                                                        │
│  ✗ Avoid committing keys to version control            │
│  ✗ Don't share config files containing keys            │
│                                                        │
╰────────────────────────────────────────────────────────╯
"#
    );
}

/// Print a prompt and read one trimmed line
fn prompt(text: &str) -> Result<String> {
    print!("{}", text);
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    Ok(input.trim().to_string())
}

/// Run interactive setup wizard
pub fn run_setup_wizard(config: &mut Config) -> Result<()> {
    println!();
    println!("═══════════════════════════════════════════════════════════");
    println!("           Welcome to The Daily Update!");
    println!("═══════════════════════════════════════════════════════════");
    println!();

    // Check for existing env vars
    let missing = config.missing_api_keys();

    if missing.is_empty() {
        println!("✓ All API keys found in environment variables!");
    } else {
        println!("Missing API keys: {}", missing.join(", "));
        println!();
        println!("You can set them as environment variables:");
        for key in &missing {
            println!("  export {}=\"your-key-here\"", key);
        }
        println!();

        // Ask if user wants to enter them now
        if prompt("Would you like to enter them now? (y/n): ")?.to_lowercase() == "y" {
            prompt_for_api_keys(config, &missing)?;
        }
    }

    // Prompt for default location with format guidance
    println!();
    println!("Enter your default location for weather.");
    println!("  Format: City, State (e.g., New York, NY or London, UK)");
    let input = prompt(&format!(
        "  Location [{}]: ",
        config.general.default_location
    ))?;

    if !input.is_empty() {
        config.general.default_location = clean_location_input(&input);
    }

    // Watchlist configuration
    println!();
    println!("Configure your default stock watchlist.");
    println!("  Available: SPY, QQQ, DIA, AAPL, GOOGL, MSFT, AMZN, TSLA, META, NVDA");
    println!("  Enter comma-separated symbols (e.g., SPY,AAPL,MSFT)");
    let input = prompt(&format!(
        "  Watchlist [{}]: ",
        config.general.default_watchlist.join(",")
    ))?;

    let symbols: Vec<String> = input
        .split(',')
        .map(|s| s.trim().to_uppercase())
        .filter(|s| !s.is_empty())
        .collect();
    if !symbols.is_empty() {
        config.general.default_watchlist = symbols;
    }

    // Ask about vim mode
    config.general.vim_mode =
        prompt("Enable vim-style keybindings? (y/n) [n]: ")?.to_lowercase() == "y";

    // Save config
    config.save()?;

    display_security_guidance();

    println!("Configuration saved to: {:?}", Config::config_path()?);
    println!();

    Ok(())
}

fn prompt_for_api_keys(config: &mut Config, missing: &[&str]) -> Result<()> {
    println!();
    println!("Note: Keys entered here will be saved to config file.");
    println!("For better security, use environment variables instead.");
    println!();

    for key in missing {
        let value = prompt(&format!("Enter {}: ", key))?;

        if !value.is_empty() {
            match *key {
                "NEWS_API_KEY" => config.apis.news_api_key = Some(value),
                "WEATHER_API_KEY" => config.apis.weather_api_key = Some(value),
                "TIINGO_API_KEY" => config.apis.tiingo_api_key = Some(value),
                _ => {}
            }
        }
    }

    Ok(())
}

/// Clean up user-provided location input
///
/// Attempts to normalize common variations:
/// - Trims whitespace
/// - Normalizes multiple spaces to single space
/// - Handles "city state" vs "city, state" formats
fn clean_location_input(input: &str) -> String {
    let input = input.trim();

    // Normalize whitespace
    let parts: Vec<&str> = input.split_whitespace().collect();

    if parts.is_empty() {
        return input.to_string();
    }

    // If there's no comma but there's a potential state abbreviation at the end
    if !input.contains(',') && parts.len() >= 2 {
        let last = &parts[parts.len() - 1];
        // Check if last part looks like a state/country code (2-3 uppercase letters)
        if last.len() <= 3 && last.chars().all(|c| c.is_alphabetic()) {
            // Insert comma before the state code
            let city_parts = &parts[..parts.len() - 1];
            let city = city_parts.join(" ");
            return format!("{}, {}", city, last.to_uppercase());
        }
    }

    // Just normalize whitespace
    parts.join(" ")
}

/// Display startup banner
pub fn display_banner() {
    println!();
    println!("╔═════════════════════════════════════════╗");
    println!(
        "║       The Daily Update v{}           ║",
        env!("CARGO_PKG_VERSION")
    );
    println!("╚═════════════════════════════════════════╝");
}
