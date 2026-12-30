//! A Model Context Protocol server, started as a program or reached over HTTP

use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;

use api::http::{client_for, HttpError};
use futures::future::{BoxFuture, FutureExt};
use reqwest::Client;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ContentBlock, ProtocolVersion,
    ReadResourceRequestParams, ResourceContents,
};
use rmcp::service::{ClientInitializeError, RunningService, ServiceError};
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransportConfig, StreamableHttpError,
};
use rmcp::transport::{DynamicTransportError, StreamableHttpClientTransport};
use rmcp::{ClientLifecycleMode, ClientServiceExt, RoleClient};
use serde::Deserialize;

use crate::command::{ErrorOutput, Program};
use crate::options::{self, settings};
use crate::parse::{stories, Fields, Mapping};
use crate::{short_text, Connector, ConnectorError, Context, Fetched};

/// How long a server may take to end by itself after the session
const STOP_WAIT: Duration = Duration::from_secs(2);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    tool: Option<String>,
    #[serde(default)]
    arguments: serde_json::Map<String, serde_json::Value>,
    resource: Option<String>,
    items: Option<String>,
    #[serde(default)]
    fields: Fields,
}

enum Server {
    Program(Program),
    Web {
        client: Client,
        config: Box<StreamableHttpClientTransportConfig>,
    },
}

enum Question {
    Tool(CallToolRequestParams),
    Resource(ReadResourceRequestParams),
}

struct Mcp {
    server: Server,
    question: Question,
    mapping: Mapping,
    limit: usize,
}

pub(crate) fn build(
    options: toml::Table,
    context: &Context,
) -> Result<Box<dyn Connector>, ConnectorError> {
    let options: Options = options::read(options)?;
    let ignored = if options.command.is_some() && !options.headers.is_empty() {
        Some("`headers` only works with `url`")
    } else if options.url.is_some() && !(options.args.is_empty() && options.env.is_empty()) {
        Some("`args` and `env` only work with `command`")
    } else if options.resource.is_some() && !options.arguments.is_empty() {
        Some("`arguments` only works with `tool`")
    } else {
        None
    };
    let server = match (options.command, options.url) {
        (Some(command), None) => Server::Program(Program::new(command, options.args, options.env)?),
        (None, Some(url)) => {
            let url = options::web_address(&url)?;
            let headers = options::headers(&options.headers)?;
            Server::Web {
                client: client_for(&url, !headers.is_empty())?,
                config: Box::new(
                    StreamableHttpClientTransportConfig::with_uri(url.as_str()).custom_headers(
                        headers
                            .into_iter()
                            .filter_map(|(name, value)| Some((name?, value)))
                            .collect(),
                    ),
                ),
            }
        }
        _ => return Err(settings("set either `command` or `url`")),
    };
    let question = match (options.tool, options.resource) {
        (Some(tool), None) => {
            let mut params = CallToolRequestParams::new(tool);
            params.arguments = Some(options.arguments);
            Question::Tool(params)
        }
        (None, Some(resource)) => Question::Resource(ReadResourceRequestParams::new(resource)),
        _ => return Err(settings("set either `tool` or `resource`")),
    };
    if let Some(problem) = ignored {
        return Err(settings(problem));
    }
    Ok(Box::new(Mcp {
        server,
        question,
        mapping: Mapping {
            items: options.items,
            fields: options.fields,
            ..Mapping::default()
        },
        limit: context.limit,
    }))
}

impl Connector for Mcp {
    fn fetch(&self) -> BoxFuture<'_, Result<Fetched, ConnectorError>> {
        async {
            match &self.server {
                Server::Program(program) => self.ask_program(program).await,
                Server::Web { client, config } => {
                    let transport =
                        StreamableHttpClientTransport::with_client(client.clone(), *config.clone());
                    let session = ().serve_with_lifecycle(transport, lifecycle()).await;
                    match session {
                        Ok(session) => self.ask(session).await,
                        Err(e) => Err(start_failed(e)),
                    }
                }
            }
        }
        .boxed()
    }
}

/// Try the current protocol, which has no handshake, then the one older servers expect
fn lifecycle() -> ClientLifecycleMode {
    ClientLifecycleMode::Auto {
        preferred_versions: vec![ProtocolVersion::LATEST],
        legacy_version: None,
    }
}

fn start_failed(error: ClientInitializeError) -> ConnectorError {
    match error {
        ClientInitializeError::TransportError { error, .. } => transport_failed(error),
        // An older server answers only the second attempt, so that one counts
        ClientInitializeError::LegacyFallbackFailed { fallback, .. } => start_failed(*fallback),
        e => failed(&e),
    }
}

fn request_failed(error: ServiceError) -> ConnectorError {
    match error {
        ServiceError::TransportSend(error) => transport_failed(error),
        e => failed(&e),
    }
}

fn transport_failed(error: DynamicTransportError) -> ConnectorError {
    match error
        .error
        .downcast::<StreamableHttpError<reqwest::Error>>()
    {
        Ok(error) => match *error {
            StreamableHttpError::Client(e) => HttpError::from(e).into(),
            // An earlier failure ended the connection, and the library does not say which
            StreamableHttpError::TransportChannelClosed => {
                ConnectorError::Failed("The connection to the server failed".to_string())
            }
            // The page that follows the status can repeat the address
            StreamableHttpError::UnexpectedServerResponse(text) => {
                failed(&text.split(':').next().unwrap_or_default())
            }
            e => failed(&e),
        },
        Err(e) => failed(&e),
    }
}

fn failed(error: &impl std::fmt::Display) -> ConnectorError {
    ConnectorError::Failed(short_text(&error.to_string()))
}

impl Mcp {
    async fn ask_program(&self, program: &Program) -> Result<Fetched, ConnectorError> {
        let mut running = program.start(Stdio::piped())?;
        let output = running.0.stdout().take();
        let input = running.0.stdin().take();
        let (Some(output), Some(input)) = (output, input) else {
            return Err(ConnectorError::Failed(
                "The server has no output".to_string(),
            ));
        };
        let errors = ErrorOutput::read(running.0.stderr().take());
        let answer = match ().serve_with_lifecycle((output, input), lifecycle()).await {
            Ok(session) => self.ask(session).await,
            Err(e) => Err(start_failed(e)),
        };
        // The session is over, which tells the server to end
        let stopping = async move {
            let _ = tokio::time::timeout(STOP_WAIT, running.ended()).await;
            drop(running);
            errors.last_line().await
        };
        match answer {
            // What the server printed usually says more than "connection closed"
            Err(e @ (ConnectorError::Failed(_) | ConnectorError::Content(_))) => {
                Err(e.with_printed(stopping.await))
            }
            answer => {
                // The stories need not wait
                tokio::spawn(stopping);
                answer
            }
        }
    }

    /// Ends the session on return
    async fn ask(
        &self,
        session: RunningService<RoleClient, ()>,
    ) -> Result<Fetched, ConnectorError> {
        match &self.question {
            Question::Tool(params) => {
                let result = session.call_tool(params.clone()).await;
                self.read_tool_result(result.map_err(request_failed)?)
            }
            Question::Resource(params) => {
                let result = session.read_resource(params.clone()).await;
                let mut answer = Answer::default();
                for contents in result.map_err(request_failed)?.contents {
                    answer.add_resource(contents);
                }
                self.read(&answer)
            }
        }
    }

    fn read_tool_result(&self, result: CallToolResult) -> Result<Fetched, ConnectorError> {
        let mut answer = Answer::default();
        for block in result.content {
            answer.add_block(block);
        }
        if result.is_error == Some(true) {
            return Err(ConnectorError::Refused(format!(
                "The tool failed: {}",
                short_text(&answer.texts.join("\n"))
            )));
        }
        // Some servers wrap plain text as structured content, so the text is a fallback
        match result.structured_content {
            Some(content) => self
                .stories(content.to_string().as_bytes())
                .or_else(|error| self.read(&answer).map_err(|_| error)),
            None => self.read(&answer),
        }
    }

    fn read(&self, answer: &Answer) -> Result<Fetched, ConnectorError> {
        if answer.texts.is_empty() && !answer.unreadable.is_empty() {
            return Err(ConnectorError::Content(format!(
                "The answer holds {}, which the app cannot read",
                answer.unreadable.join(" and ")
            )));
        }
        self.stories(answer.texts.join("\n").as_bytes())
    }

    fn stories(&self, body: &[u8]) -> Result<Fetched, ConnectorError> {
        stories(body, &self.mapping, self.limit)
    }
}

/// The parts of an answer
#[derive(Default)]
struct Answer {
    texts: Vec<String>,
    /// Kinds of content without text
    unreadable: Vec<&'static str>,
}

impl Answer {
    fn add_block(&mut self, block: ContentBlock) {
        match block {
            ContentBlock::Text(text) => self.texts.push(text.text),
            ContentBlock::Resource(embedded) => self.add_resource(embedded.resource),
            ContentBlock::Image(_) => self.add_unreadable("an image"),
            ContentBlock::Audio(_) => self.add_unreadable("sound"),
            ContentBlock::ResourceLink(_) => self.add_unreadable("a link to a resource"),
            _ => self.add_unreadable("content of an unknown kind"),
        }
    }

    fn add_resource(&mut self, contents: ResourceContents) {
        match contents {
            ResourceContents::TextResourceContents { text, .. } => self.texts.push(text),
            ResourceContents::BlobResourceContents { .. } => self.add_unreadable("binary data"),
            _ => self.add_unreadable("content of an unknown kind"),
        }
    }

    fn add_unreadable(&mut self, kind: &'static str) {
        if !self.unreadable.contains(&kind) {
            self.unreadable.push(kind);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::test_processes::{assert_stopped, has_started, sleeper, wait_until};
    use crate::tests::connector;
    use api::test_server::serve_each;
    use data::models::Story;

    /// A server as a shell script. It answers `$answer` to a tool call or resource read.
    const SERVER: &str = r#"
        echo 'server started' >&2
        while IFS= read -r line; do
            id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
            reply() { printf '{"jsonrpc":"2.0","id":%s,%s}\n' "$id" "$1"; }
            case "$line" in
            *'"server/discover"'*)
                if [ "$modern" ]; then
                    reply '"result":{"resultType":"complete","supportedVersions":["2026-07-28"],"capabilities":{"tools":{}},"ttlMs":0,"cacheScope":"private"}'
                else
                    reply '"error":{"code":-32601,"message":"Method not found"}'
                fi ;;
            *'"initialize"'*)
                reply '"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"old","version":"1"}}' ;;
            *'"tools/call"'*'"count":5'* | *'"resources/read"'*'"feed://top"'*)
                reply "$answer" ;;
            esac
        done"#;

    const TOOL: &str = "tool = 'top'\narguments = { count = 5 }";

    async fn ask(entry: &str) -> Result<Vec<Story>, String> {
        let connector = connector(&format!("type = 'mcp'\n{entry}"))?;
        let fetched = connector.fetch().await.map_err(|e| e.to_string())?;
        Ok(fetched.stories)
    }

    async fn ask_script(
        script: &str,
        modern: bool,
        answer: &str,
        question: &str,
    ) -> Result<Vec<Story>, String> {
        let modern = if modern { "1" } else { "" };
        ask(&format!(
            "command = 'sh'\nargs = ['-c', '''{script}''']\n\
             env = {{ modern = '{modern}', answer = '''{answer}''' }}\n{question}"
        ))
        .await
    }

    #[tokio::test]
    async fn old_and_new_servers_answer_a_tool_call() {
        let text = r#""result":{"resultType":"complete","content":[
            {"type":"text","text":"{\"title\":\"One\"}"},
            {"type":"text","text":"{\"title\":\"Two\"}"}]}"#
            .replace('\n', "");
        for modern in [false, true] {
            let stories = ask_script(SERVER, modern, &text, TOOL).await.unwrap();
            let headlines: Vec<_> = stories.iter().map(|s| s.headline.as_str()).collect();
            assert_eq!(headlines, ["One", "Two"], "modern: {modern}");
        }
    }

    #[tokio::test]
    async fn structured_content_is_used_unless_it_only_wraps_text() {
        for (structured, expected) in [
            (r#"{"result":[{"title":"Structured"}]}"#, "Structured"),
            (r#"{"result":"[{\"title\": \"Text\"}]"}"#, "Text"),
        ] {
            let answer = format!(
                r#""result":{{"content":[{{"type":"text","text":"[{{\"title\":\"Text\"}}]"}}],"structuredContent":{structured}}}"#
            );
            let stories = ask_script(SERVER, false, &answer, TOOL).await.unwrap();
            assert_eq!(stories[0].headline, expected);
        }
    }

    #[tokio::test]
    async fn the_problem_with_structured_content_is_the_one_reported() {
        for content in ["", r#"{"type":"text","text":"Here are your stories"}"#] {
            let answer =
                format!(r#""result":{{"content":[{content}],"structuredContent":{{"found":[]}}}}"#);
            let question = format!("items = 'fond'\n{TOOL}");
            let error = ask_script(SERVER, false, &answer, &question).await;
            let error = error.unwrap_err();
            assert!(error.starts_with("There is no list at `fond`"), "{error}");
        }
    }

    #[tokio::test]
    async fn an_embedded_resource_is_read_and_other_content_is_named() {
        let answer = r#""result":{"content":[{"type":"resource","resource":{"uri":"feed://top","text":"[{\"title\":\"Story\"}]"}}]}"#;
        let stories = ask_script(SERVER, false, answer, TOOL).await.unwrap();
        assert_eq!(stories[0].headline, "Story");

        let image =
            r#""result":{"content":[{"type":"image","data":"aGk=","mimeType":"image/png"}]}"#;
        let error = ask_script(SERVER, false, image, TOOL).await.unwrap_err();
        assert!(error.starts_with("The answer holds an image,"), "{error}");
        let blob = r#""result":{"contents":[{"uri":"feed://top","blob":"aGk="}]}"#;
        let error = ask_script(SERVER, false, blob, "resource = 'feed://top'").await;
        let error = error.unwrap_err();
        assert!(
            error.starts_with("The answer holds binary data,"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_resource_can_be_read() {
        let answer =
            r#""result":{"contents":[{"uri":"feed://top","text":"[{\"title\":\"Story\"}]"}]}"#;
        let stories = ask_script(SERVER, false, answer, "resource = 'feed://top'").await;
        assert_eq!(stories.unwrap()[0].headline, "Story");
    }

    #[tokio::test]
    async fn failures_are_explained() {
        let answer =
            r#""result":{"isError":true,"content":[{"type":"text","text":"rate limited"}]}"#;
        assert_eq!(
            ask_script(SERVER, false, answer, TOOL).await,
            Err("The tool failed: rate limited".to_string())
        );
        let error = ask_script("echo 'TOKEN is not set' >&2", false, "", TOOL)
            .await
            .unwrap_err();
        assert!(error.ends_with(": TOKEN is not set"), "{error}");
        let answer = r#""result":{"content":[]}"#;
        assert_eq!(
            ask_script(SERVER, false, answer, TOOL).await,
            Err("The answer is empty: server started".to_string())
        );
    }

    #[test]
    fn quitting_stops_a_server_that_does_not_answer() {
        let (script, marker) = sleeper("mcp-quit");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.spawn(async move { ask_script(&script, false, "", TOOL).await });
        wait_until("the server has started", || has_started(&marker));
        runtime.shutdown_timeout(Duration::from_secs(1));
        assert_stopped(&marker);
    }

    /// The server is not in the way of the stories, but it has to go
    #[tokio::test]
    async fn a_server_that_ignores_the_end_of_the_session_is_stopped() {
        let (sleeper, marker) = sleeper("mcp-end");
        let answer = r#""result":{"content":[{"type":"text","text":"[{\"title\":\"One\"}]"}]}"#;
        let script = format!("{SERVER}\n{sleeper}");
        assert!(ask_script(&script, false, answer, TOOL).await.is_ok());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !has_started(&marker) {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(STOP_WAIT).await;
        assert_stopped(&marker);
    }

    #[tokio::test]
    async fn a_server_on_the_web_is_asked_without_showing_its_address() {
        let (url, requests) = serve_each(&[("401 Unauthorized", "", "no")]);
        let error = ask(&format!(
            "url = '{url}/mcp?token=SECRET'\nheaders = {{ X-Token = 'abc' }}\ntool = 'top'"
        ))
        .await
        .unwrap_err();
        assert!(!error.contains("SECRET"), "{error}");
        let request = requests.recv_timeout(Duration::from_secs(10));
        let request = request.unwrap().to_lowercase();
        assert!(request.starts_with("post /mcp?token=secret "), "{request}");
        assert!(request.contains("x-token: abc"), "{request}");
    }

    #[tokio::test]
    async fn a_server_that_is_not_running_is_reported_plainly() {
        // Held but not listening, so that no server of another test can get the port
        let closed = tokio::net::TcpSocket::new_v4().unwrap();
        closed.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = closed.local_addr().unwrap();
        let error = ask(&format!("url = 'http://{address}/mcp'\ntool = 'top'"))
            .await
            .unwrap_err();
        assert_eq!(
            error,
            "Nothing answers at this address. Is the server running?"
        );
    }

    #[tokio::test]
    async fn an_error_page_that_repeats_the_address_is_not_shown() {
        let page = "The requested URL /mcp/SECRET was not found";
        let (url, _requests) = serve_each(&[("404 Not Found", "", page); 5]);
        let error = ask(&format!("url = '{url}/mcp/SECRET'\ntool = 'top'"))
            .await
            .unwrap_err();
        assert_eq!(error, "HTTP 404 Not Found");
    }

    #[tokio::test]
    async fn an_address_the_server_redirects_to_is_not_shown() {
        // The second one does not answer over TLS, so connecting to it fails
        for scheme in ["http", "https"] {
            let (other, _requests) = serve_each(&[("401 Unauthorized", "", "no")]);
            let other = other.replace("http", scheme);
            let location = format!("Location: {other}/login?token=SECRET\r\n");
            let (url, _requests) = serve_each(&[("307 Temporary Redirect", &location, "")]);
            let error = ask(&format!("url = '{url}/mcp'\ntool = 'top'"))
                .await
                .unwrap_err();
            assert!(!error.contains("SECRET"), "{error}");
            assert!(!error.contains("rmcp"), "{error}");
        }
    }

    #[tokio::test]
    async fn an_address_in_a_redirect_loop_is_not_shown() {
        let location = "Location: /mcp?token=SECRET\r\n";
        let answers = [("307 Temporary Redirect", location, ""); 20];
        let (url, _requests) = serve_each(&answers);
        for padding in [0, 50, 100, 150, 200, 250, 300] {
            let path = "p".repeat(padding);
            let error = ask(&format!("url = '{url}/{path}?token=SECRET'\ntool = 'top'"))
                .await
                .unwrap_err();
            assert!(!error.contains("SECRET"), "{error}");
            assert!(!error.contains("http://"), "{error}");
        }
    }

    /// Answer JSON-RPC requests over HTTP like a server from before the current protocol
    fn serve_old_mcp() -> String {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                let mut chunk = [0; 4096];
                let body = loop {
                    let length = stream.read(&mut chunk).unwrap_or(0);
                    request.extend_from_slice(&chunk[..length]);
                    let text = String::from_utf8_lossy(&request).to_lowercase();
                    let expected = text
                        .split_once("content-length: ")
                        .and_then(|(_, rest)| rest.lines().next()?.trim().parse::<usize>().ok());
                    let start = text.find("\r\n\r\n").map(|end| end + 4);
                    match (start, expected) {
                        (Some(start), Some(expected)) if request.len() >= start + expected => {
                            break request.split_off(start);
                        }
                        (Some(_), None) => break Vec::new(),
                        _ if length == 0 => break Vec::new(),
                        _ => {}
                    }
                };
                let message: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let result = match message["method"].as_str() {
                    Some("initialize") => serde_json::json!({
                        "protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                        "serverInfo": {"name": "old", "version": "1"},
                    }),
                    Some("tools/call") => serde_json::json!({
                        "content": [{"type": "text", "text": "[{\"title\": \"Story\"}]"}],
                    }),
                    _ => serde_json::Value::Null,
                };
                let (status, body) = if !result.is_null() {
                    let reply = serde_json::json!({
                        "jsonrpc": "2.0", "id": message["id"], "result": result,
                    });
                    ("200 OK", reply.to_string())
                } else if message["id"].is_null() {
                    ("202 Accepted", String::new())
                } else {
                    ("400 Bad Request", String::new())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        url
    }

    #[tokio::test]
    async fn a_server_on_the_web_answers_a_tool_call() {
        let url = serve_old_mcp();
        let stories = ask(&format!("url = '{url}'\n{TOOL}")).await.unwrap();
        assert_eq!(stories[0].headline, "Story");
    }
}
