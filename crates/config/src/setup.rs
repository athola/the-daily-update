//! First-run setup wizard

use anyhow::{bail, Result};
use std::io::{self, BufRead, Write};

use super::feed::NEWSAPI;
use super::settings::Config;
use super::ApiKey;

/// Display security guidance
fn display_security_guidance() {
    println!(
        r#"
╭─────────────────── API Key Security ───────────────────╮
│                                                        │
│  Your API keys give access to your provider accounts.  │
│  Keep them secure:                                     │
│                                                        │
│  ✓ Use environment variables (recommended)             │
│    export NEWS_API_KEY="your-key"                      │
│                                                        │
│  ✗ Avoid committing keys to version control            │
│  ✗ Don't share config files containing keys            │
│                                                        │
╰────────────────────────────────────────────────────────╯
"#
    );
}

/// Print a prompt and read one trimmed line. End of input cancels the setup, because
/// it is not an answer to the questions that remain.
fn prompt(input: &mut impl BufRead, text: &str) -> Result<String> {
    print!("{}", text);
    io::stdout().flush()?;

    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        println!();
        bail!("Setup cancelled, nothing was saved");
    }
    Ok(line.trim().to_string())
}

fn is_yes(answer: &str) -> bool {
    ["y", "yes"].contains(&answer.to_lowercase().as_str())
}

/// Run interactive setup wizard and save the result
pub fn run_setup_wizard(config: &mut Config) -> Result<()> {
    ask_questions(config, &mut io::stdin().lock())?;
    config.save()?;

    display_security_guidance();
    println!("Configuration saved to: {:?}", Config::config_path()?);
    println!();

    Ok(())
}

fn ask_questions(config: &mut Config, input: &mut impl BufRead) -> Result<()> {
    println!();
    println!("═══════════════════════════════════════════════════════════");
    println!("           Welcome to The Daily Update!");
    println!("═══════════════════════════════════════════════════════════");
    println!();

    let missing = config.missing_api_keys();

    if missing.is_empty() {
        println!("✓ All API keys found!");
    } else {
        println!("Missing or invalid API keys: {}", missing.join(", "));
        println!();
        println!("You can set them as environment variables:");
        for key in &missing {
            println!("  export {}=\"your-key-here\"", key);
        }
        println!();

        // Ask if user wants to enter them now
        if is_yes(&prompt(input, "Would you like to enter them now? (y/n): ")?) {
            prompt_for_api_keys(config, input, &missing)?;
        }
        offer_to_drop_newsapi(config, input)?;
    }

    // Prompt for default location with format guidance
    println!();
    println!("Enter your default location for weather.");
    println!("  Format: City, State or City, Country (e.g., New York, NY or Toronto, Canada)");
    let location = prompt(
        input,
        &format!("  Location [{}]: ", config.general.default_location),
    )?;

    if !location.is_empty() {
        config.general.default_location = clean_location_input(&location);
    }

    // Watchlist configuration
    println!();
    println!("Configure your starting stock watchlist.");
    println!("  Used only if you have no watchlist yet; later, press 's' in the app to edit it.");
    println!("  Any Tiingo ticker works. Common ones: SPY, QQQ, DIA, AAPL, GOOGL, MSFT, AMZN");
    println!("  Enter comma-separated symbols (e.g., SPY,AAPL,MSFT)");
    let watchlist = prompt(
        input,
        &format!(
            "  Watchlist [{}]: ",
            config.general.default_watchlist.join(",")
        ),
    )?;

    let symbols: Vec<String> = watchlist
        .split([',', ' '])
        .filter(|s| !s.is_empty())
        .map(str::to_uppercase)
        .collect();
    if !symbols.is_empty() {
        config.general.default_watchlist = symbols;
    }

    // Ask about vim mode, keeping the current setting on Enter
    let current = if config.general.vim_mode { "y" } else { "n" };
    let answer = prompt(
        input,
        &format!("Enable vim-style keybindings? (y/n) [{current}]: "),
    )?;
    if !answer.is_empty() {
        config.general.vim_mode = is_yes(&answer);
    }

    Ok(())
}

fn prompt_for_api_keys(
    config: &mut Config,
    input: &mut impl BufRead,
    missing: &[&str],
) -> Result<()> {
    println!();
    println!("Note: Keys entered here will be saved to config file.");
    println!("For better security, use environment variables instead.");
    println!();

    for key in missing {
        let value = loop {
            let value = prompt(input, &format!("Enter {} (Enter to skip): ", key))?;
            if value.is_empty() || ApiKey::parse(&value).is_some() {
                break value;
            }
            println!("  A key has only letters, digits, '-' and '_'. Leave out any quotes.");
        };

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

/// The other connectors need no key, so a missing news key need not stop the app
fn offer_to_drop_newsapi(config: &mut Config, input: &mut impl BufRead) -> Result<()> {
    if !config.missing_api_keys().contains(&"NEWS_API_KEY") {
        return Ok(());
    }
    println!();
    println!("NewsAPI headlines need NEWS_API_KEY. Your other connectors work without it.");
    if is_yes(&prompt(input, "Turn NewsAPI headlines off? (y/n): ")?) {
        for connector in &mut config.connectors {
            if connector.kind == NEWSAPI {
                connector.enabled = false;
            }
        }
    }
    Ok(())
}

/// Normalize whitespace, and write "Austin TX" as "Austin, TX".
///
/// Only a code typed as two capitals counts, so "Santa Fe" is left alone.
fn clean_location_input(input: &str) -> String {
    let words: Vec<&str> = input.split_whitespace().collect();
    match words.as_slice() {
        [city @ .., code]
            if !city.is_empty()
                && !input.contains(',')
                && code.len() == 2
                && code.chars().all(|c| c.is_ascii_uppercase()) =>
        {
            format!("{}, {}", city.join(" "), code)
        }
        _ => words.join(" "),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::ConnectorConfig;

    #[test]
    fn only_a_typed_state_code_gets_a_comma() {
        for (input, expected) in [
            ("Santa Fe", "Santa Fe"),
            ("Green Bay", "Green Bay"),
            ("Fort Lee", "Fort Lee"),
            ("Austin  TX", "Austin, TX"),
            ("New York, NY", "New York, NY"),
        ] {
            assert_eq!(clean_location_input(input), expected);
        }
    }

    fn answer(config: &mut Config, lines: &[&str]) {
        let input = lines.join("\n") + "\n";
        ask_questions(config, &mut input.as_bytes()).unwrap();
    }

    #[test]
    fn answers_are_stored() {
        let mut config = Config {
            connectors: ConnectorConfig::starter_set(),
            ..Config::default()
        };
        config.env_apis.news_api_key = Some("env".to_string());
        answer(
            &mut config,
            &[
                "Yes",
                "weather",
                "\"quoted\"",
                "tiingo",
                "Boston MA",
                "spy aapl, msft",
                "yes",
            ],
        );

        assert_eq!(config.apis.news_api_key, None);
        assert_eq!(config.apis.weather_api_key.as_deref(), Some("weather"));
        assert_eq!(config.apis.tiingo_api_key.as_deref(), Some("tiingo"));
        assert_eq!(config.general.default_location, "Boston, MA");
        assert_eq!(config.general.default_watchlist, ["SPY", "AAPL", "MSFT"]);
        assert!(config.general.vim_mode);
    }

    #[test]
    fn pressing_enter_keeps_current_settings() {
        let mut config = Config::default();
        config.general.vim_mode = true;
        config.general.default_location = "Paris, France".to_string();
        answer(&mut config, &["n", "", "", ""]);

        assert!(config.general.vim_mode);
        assert_eq!(config.general.default_location, "Paris, France");
        assert_eq!(config.general.default_watchlist, ["SPY", "QQQ", "DIA"]);
        assert_eq!(config.missing_api_keys().len(), 2);
    }

    #[test]
    fn newsapi_can_be_turned_off_instead_of_giving_a_key() {
        for (reply, enabled) in [("y", false), ("n", true)] {
            let mut config = Config {
                connectors: ConnectorConfig::starter_set(),
                ..Config::default()
            };
            answer(&mut config, &["n", reply, "", "", ""]);
            assert_eq!(config.connectors[0].enabled, enabled);
            assert!(config.connectors[1].enabled);
        }
    }

    #[test]
    fn end_of_input_cancels_setup() {
        for input in ["", "n\n", "n\nBoston, MA\n"] {
            let mut config = Config::default();
            assert!(ask_questions(&mut config, &mut input.as_bytes()).is_err());
        }
    }
}
