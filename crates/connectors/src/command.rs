//! A program that prints stories

use std::collections::BTreeMap;
use std::process::Stdio;

use api::http::{HttpError, MAX_BODY_BYTES};
use data::models::{clean_text, Story};
use futures::future::{BoxFuture, FutureExt};
use process_wrap::tokio::{ChildWrapper, CommandWrap};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::parse::{stories, Fields, Mapping};
use crate::{options, Connector, ConnectorError, Context};

/// The end of the error output that is kept, in bytes
const MAX_ERROR_BYTES: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    items: Option<String>,
    #[serde(default)]
    fields: Fields,
}

struct Command {
    program: Program,
    mapping: Mapping,
    limit: usize,
}

/// A program from the config file. It is started directly, not through a shell.
pub(crate) struct Program {
    command: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

impl Program {
    pub(crate) fn new(
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    ) -> Result<Self, ConnectorError> {
        let env = env
            .into_iter()
            .map(|(name, value)| Ok((name, options::expand(&value)?)))
            .collect::<Result<_, ConnectorError>>()?;
        Ok(Self { command, args, env })
    }

    pub(crate) fn to_command(&self) -> CommandWrap {
        CommandWrap::with_new(&self.command, |command| {
            command.args(&self.args);
            // The app's own keys are none of its business, unless `env` passes them on
            for key in ["NEWS_API_KEY", "WEATHER_API_KEY", "TIINGO_API_KEY"] {
                command.env_remove(key);
            }
            command.envs(self.env.iter().map(|(name, value)| (name, value)));
        })
    }

    pub(crate) fn start_error(&self, error: &std::io::Error) -> ConnectorError {
        ConnectorError::Failed(format!("Could not start {}: {error}", self.command))
    }
}

/// Stops the program and everything it started when the fetch ends or is given up
struct Running(Box<dyn ChildWrapper>);

impl Drop for Running {
    fn drop(&mut self) {
        // Fails if everything has already ended
        let _ = self.0.start_kill();
    }
}

pub(crate) fn build(
    options: toml::Table,
    context: &Context,
) -> Result<Box<dyn Connector>, ConnectorError> {
    let options: Options = options::read(options)?;
    Ok(Box::new(Command {
        program: Program::new(options.command, options.args, options.env)?,
        mapping: Mapping {
            items: options.items,
            fields: options.fields,
        },
        limit: context.limit,
    }))
}

impl Command {
    async fn run(&self) -> Result<Vec<Story>, ConnectorError> {
        let mut command = self.program.to_command();
        // The terminal belongs to the interface, so the program gets none of it
        command
            .command_mut()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        command.wrap(process_wrap::tokio::ProcessGroup::leader());
        #[cfg(windows)]
        command.wrap(process_wrap::tokio::JobObject);
        let start_error = |e| self.program.start_error(&e);
        let mut running = Running(command.spawn().map_err(start_error)?);

        let output = running.0.stdout().take();
        let errors = running.0.stderr().take();
        let (output, errors) = tokio::join!(read_output(output), last_error(errors));
        let output = output?;
        let status = running.0.wait().await.map_err(start_error)?;
        if !status.success() {
            let reason = errors.unwrap_or_else(|| "no reason given".to_string());
            return Err(ConnectorError::Failed(format!(
                "{} failed ({status}): {reason}",
                self.program.command
            )));
        }
        stories(&output, &self.mapping, self.limit)
    }
}

impl Connector for Command {
    fn fetch(&self) -> BoxFuture<'_, Result<Vec<Story>, ConnectorError>> {
        self.run().boxed()
    }
}

async fn read_output(output: Option<impl AsyncRead + Unpin>) -> Result<Vec<u8>, ConnectorError> {
    let mut bytes = Vec::new();
    if let Some(output) = output {
        let mut output = output.take(MAX_BODY_BYTES as u64 + 1);
        output
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| ConnectorError::Failed(e.to_string()))?;
    }
    if bytes.len() > MAX_BODY_BYTES {
        return Err(HttpError::TooLarge.into());
    }
    Ok(bytes)
}

/// Read all error output, so the program is never held up, and return its last line
pub(crate) async fn last_error(errors: Option<impl AsyncRead + Unpin>) -> Option<String> {
    let mut errors = errors?;
    let mut end = Vec::new();
    let mut chunk = [0; 1024];
    while let Ok(length @ 1..) = errors.read(&mut chunk).await {
        end.extend_from_slice(&chunk[..length]);
        let excess = end.len().saturating_sub(MAX_ERROR_BYTES);
        end.drain(..excess);
    }
    String::from_utf8_lossy(&end)
        .lines()
        .map(clean_text)
        .rfind(|line| !line.is_empty())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::time::{Duration, Instant};

    fn shell(script: &str, env: &[(&str, &str)]) -> Command {
        let env = env
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        let args = vec!["-c".to_string(), script.to_string()];
        Command {
            program: Program::new("sh".to_string(), args, env).unwrap(),
            mapping: Mapping::default(),
            limit: 5,
        }
    }

    #[tokio::test]
    async fn printed_stories_are_read() {
        let command = shell(
            r#"cat; echo "warning" >&2; echo "{\"title\": \"$GREETING\"}""#,
            &[("GREETING", "Hello")],
        );
        assert_eq!(command.fetch().await.unwrap()[0].headline, "Hello");
    }

    #[test]
    fn programs_get_an_api_key_only_if_it_is_passed_on() {
        let program = shell("true", &[("NEWS_API_KEY", "given")]).program;
        let wrap = program.to_command();
        let changes: BTreeMap<_, _> = wrap.command().as_std().get_envs().collect();
        for (key, value) in [
            ("NEWS_API_KEY", Some("given")),
            ("WEATHER_API_KEY", None),
            ("TIINGO_API_KEY", None),
        ] {
            assert_eq!(changes[OsStr::new(key)], value.map(OsStr::new), "{key}");
        }
    }

    #[tokio::test]
    async fn failures_give_the_last_line_of_the_error_output() {
        let error = shell("echo first >&2; echo 'no \u{1b}[31mtoken' >&2; exit 3", &[])
            .fetch()
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "sh failed (exit status: 3): no  [31mtoken"
        );

        let missing = Command {
            program: Program::new("no-such-program-x".to_string(), vec![], BTreeMap::new())
                .unwrap(),
            mapping: Mapping::default(),
            limit: 5,
        };
        let error = missing.fetch().await.unwrap_err().to_string();
        assert!(
            error.starts_with("Could not start no-such-program-x: "),
            "{error}"
        );
    }

    #[tokio::test]
    async fn endless_output_is_cut_off() {
        let error = shell("yes", &[]).fetch().await.unwrap_err();
        assert_eq!(error.to_string(), "Response is too large");
    }

    /// A shell passes work on to other programs, which must not outlive the fetch
    #[tokio::test]
    async fn giving_up_stops_the_whole_process_tree() {
        let marker = std::env::temp_dir().join(format!("connector-pid-{}", std::process::id()));
        let script = format!("sleep 60 & echo $! > '{}'; wait", marker.display());
        let command = shell(&script, &[]);
        let fetch = command.fetch();
        assert!(tokio::time::timeout(Duration::from_millis(500), fetch)
            .await
            .is_err());

        let pid = std::fs::read_to_string(&marker).unwrap();
        std::fs::remove_file(&marker).unwrap();
        let alive = || {
            std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
                .is_ok_and(|stat| !stat.contains(") Z "))
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive() {
            assert!(Instant::now() < deadline, "process {pid} is still running");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
