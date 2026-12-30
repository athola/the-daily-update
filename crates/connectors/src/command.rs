//! A program that prints stories

use std::collections::BTreeMap;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use api::http::{HttpError, MAX_BODY_BYTES};
use config::settings::API_KEY_VARIABLES;
use futures::future::{BoxFuture, FutureExt};
use process_wrap::tokio::{ChildWrapper, CommandWrap};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::parse::{stories, Fields, Mapping};
use crate::{options, short_text, Connector, ConnectorError, Context, Fetched};

/// The end of the error output that is kept, in bytes
const MAX_ERROR_BYTES: usize = 4096;

/// How long to wait for more output once a program has ended. A program that it started in
/// another process group can hold the output open for as long as it runs.
const LAST_OUTPUT_WAIT: Duration = Duration::from_secs(1);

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

    /// Start it with its input and output connected to the app, never to the terminal,
    /// which belongs to the interface
    pub(crate) fn start(&self, input: Stdio) -> Result<Running, ConnectorError> {
        let mut command = self.to_command();
        command
            .command_mut()
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        command.wrap(process_wrap::tokio::ProcessGroup::leader());
        #[cfg(windows)]
        command.wrap(process_wrap::tokio::JobObject);
        let running = command.spawn().map_err(|error| {
            ConnectorError::Failed(format!("Could not start {}: {error}", self.command))
        })?;
        Ok(Running(running))
    }

    fn to_command(&self) -> CommandWrap {
        CommandWrap::with_new(&self.command, |command| {
            command.args(&self.args);
            // The app's own keys are none of its business, unless `env` passes them on
            for key in API_KEY_VARIABLES {
                command.env_remove(key);
            }
            command.envs(self.env.iter().map(|(name, value)| (name, value)));
        })
    }
}

/// A started program. It is stopped with everything in its process group when this is
/// dropped, also when the app quits, which leaves no time for a task to do it. What it
/// started in another group, as `setsid` does, keeps running.
pub(crate) struct Running(pub Box<dyn ChildWrapper>);

impl Running {
    /// Wait until the program ends, but not for programs that it leaves running
    pub(crate) async fn ended(&mut self) -> std::io::Result<ExitStatus> {
        self.0.inner_mut().wait().await
    }
}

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
            ..Mapping::default()
        },
        limit: context.limit,
    }))
}

impl Command {
    async fn run(&self) -> Result<Fetched, ConnectorError> {
        let mut running = self.program.start(Stdio::null())?;
        let errors = ErrorOutput::read(running.0.stderr().take());
        let stdout = running.0.stdout().take();
        let mut output = Vec::new();
        let status = {
            let reading = read_output(stdout, &mut output);
            let ended = async {
                let status = running.ended().await;
                // What it leaves running would keep the output open
                let _ = running.0.start_kill();
                status.map_err(|e| ConnectorError::Failed(e.to_string()))
            };
            tokio::pin!(reading, ended);
            tokio::select! {
                read = &mut reading => {
                    read?;
                    ended.await?
                }
                status = &mut ended => {
                    if let Ok(read) = timeout(LAST_OUTPUT_WAIT, reading).await {
                        read?;
                    }
                    status?
                }
            }
        };
        let printed = errors.last_line().await;
        if !status.success() {
            let reason = printed.unwrap_or_else(|| "no reason given".to_string());
            return Err(ConnectorError::Failed(format!(
                "{} failed ({status}): {reason}",
                self.program.command
            )));
        }
        let mut fetched = match stories(&output, &self.mapping, self.limit) {
            Ok(fetched) => fetched,
            Err(e) => return Err(e.with_printed(printed)),
        };
        let printed = printed.map(|line| format!("{} printed: {line}", self.program.command));
        fetched.notes.extend(printed);
        Ok(fetched)
    }
}

impl Connector for Command {
    fn fetch(&self) -> BoxFuture<'_, Result<Fetched, ConnectorError>> {
        self.run().boxed()
    }
}

/// Read into `bytes`, which keeps what has arrived if this is given up
async fn read_output(
    output: Option<impl AsyncRead + Unpin>,
    bytes: &mut Vec<u8>,
) -> Result<(), ConnectorError> {
    if let Some(output) = output {
        let mut output = output.take(MAX_BODY_BYTES as u64 + 1);
        output
            .read_to_end(bytes)
            .await
            .map_err(|e| ConnectorError::Failed(e.to_string()))?;
    }
    if bytes.len() > MAX_BODY_BYTES {
        return Err(HttpError::TooLarge.into());
    }
    Ok(())
}

/// Reads all error output of a program, so that it is never held up, and keeps the end
pub(crate) struct ErrorOutput {
    end: Arc<Mutex<Vec<u8>>>,
    reading: JoinHandle<()>,
}

impl ErrorOutput {
    pub(crate) fn read(errors: Option<impl AsyncRead + Unpin + Send + 'static>) -> Self {
        let end = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&end);
        let reading = tokio::spawn(async move {
            let Some(mut errors) = errors else { return };
            let mut chunk = [0; 1024];
            while let Ok(length @ 1..) = errors.read(&mut chunk).await {
                let mut end = kept.lock().unwrap_or_else(PoisonError::into_inner);
                end.extend_from_slice(&chunk[..length]);
                let excess = end.len().saturating_sub(MAX_ERROR_BYTES);
                end.drain(..excess);
            }
        });
        Self { end, reading }
    }

    /// The last line, once the program has ended
    pub(crate) async fn last_line(mut self) -> Option<String> {
        let _ = timeout(LAST_OUTPUT_WAIT, &mut self.reading).await;
        let end = self.end.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&end)
            .lines()
            .map(short_text)
            .rfind(|line| !line.is_empty())
    }
}

impl Drop for ErrorOutput {
    fn drop(&mut self) {
        self.reading.abort();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::test_processes::{assert_stopped, has_started, sleeper, wait_until};
    use std::ffi::OsStr;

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
            r#"cat; echo "warning" >&2; echo "[{\"title\": \"$GREETING\"}]""#,
            &[("GREETING", "Hello")],
        );
        let fetched = command.fetch().await.unwrap();
        assert_eq!(fetched.stories[0].headline, "Hello");
        assert_eq!(fetched.notes, ["sh printed: warning"]);
    }

    #[tokio::test]
    async fn a_program_that_ends_well_without_stories_is_quoted() {
        let error = shell("echo 'token expired' >&2", &[]).fetch().await;
        assert_eq!(
            error.unwrap_err().to_string(),
            "The answer is empty: token expired"
        );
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
    #[tokio::test(flavor = "multi_thread")]
    async fn giving_up_stops_the_whole_process_tree() {
        let (script, marker) = sleeper("command");
        let fetch = tokio::spawn(async move { shell(&script, &[]).fetch().await });
        wait_until("the program has started", || has_started(&marker));
        fetch.abort();
        assert_stopped(&marker);
    }

    /// What is left running holds the output open
    #[tokio::test]
    async fn a_program_is_done_when_it_ends_whatever_it_leaves_running() {
        let command = shell(r#"sleep 60 & echo '[{"title": "Story"}]'"#, &[]);
        let fetched = timeout(Duration::from_secs(10), command.fetch()).await;
        assert_eq!(fetched.unwrap().unwrap().stories[0].headline, "Story");
    }

    /// `setsid` starts it in a process group of its own, which is not stopped
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_detached_program_does_not_hold_up_the_stories() {
        let script = r#"setsid sleep 15 & sleep 0.3
            echo 'nearly' >&2; echo '[{"title": "Story"}]'"#;
        let started = std::time::Instant::now();
        let fetched = shell(script, &[]).fetch().await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(fetched.stories[0].headline, "Story");
        assert_eq!(fetched.notes, ["sh printed: nearly"]);
    }

    #[tokio::test]
    async fn web_addresses_are_left_out_of_the_error_output() {
        let script = "echo 'GET https://h.example/sse?token=SECRET: 401' >&2; exit 1";
        let error = shell(script, &[]).fetch().await.unwrap_err().to_string();
        assert!(error.ends_with(": GET [address]: 401"), "{error}");
    }
}
