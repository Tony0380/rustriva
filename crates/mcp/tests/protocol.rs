//! Run the real blocking entry point in a child so stdio and environment
//! variables are isolated from the test runner.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use rustriva_mcp::{Action, Transport, serve};
use serde_json::{Value, json};

const MODE: &str = "RUSTRIVA_TEST_MCP_MODE";
const TOKEN: &str = "RUSTRIVA_MCP_TOKEN";

fn initialize() -> Value {
    json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{
        "protocolVersion":"2025-11-25", "capabilities":{},
        "clientInfo":{"name":"synthetic-client", "version":"1"}
    }})
}

fn call(name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0", "id":3, "method":"tools/call",
           "params":{"name":name, "arguments":arguments}})
}

#[test]
fn mock_browser() {
    let Ok(mode) = std::env::var(MODE) else {
        // A client may disconnect even before sending initialize.
        let exit = child("stdio").output().unwrap();
        assert!(exit.status.success() && exit.stderr.is_empty());
        return;
    };
    // Keep a broken pipe handshake or a failed parent assertion from hanging CI.
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(20));
        std::process::exit(2);
    });
    let transport = match mode.as_str() {
        "stdio" => Transport::Stdio,
        _ => Transport::Http {
            port: mode.parse().unwrap(),
        },
    };
    let server_thread = thread::current().id();
    let result = serve(transport, move |action| {
        assert_ne!(thread::current().id(), server_thread);
        match action {
            Action::Snapshot => Ok(json!([{"index":0, "label":"untrusted"}])),
            Action::Fill { index: 0, text } if text == "synthetic\ninput" => {
                Ok(json!({"filled":true}))
            }
            Action::Click { index: 1 } => Err("Snapshot expired.".into()),
            Action::ListTabs => Ok(json!({"tabs":[7]})),
            _ => Ok(json!({"accepted":true})),
        }
    });
    if std::env::var_os("RUSTRIVA_TEST_BAD_TOKEN").is_some() {
        assert!(result.unwrap_err().contains(TOKEN));
    } else {
        result.unwrap();
    }
}

fn child(mode: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "mock_browser", "--nocapture", "--quiet"])
        .env(MODE, mode)
        .env_remove(TOKEN)
        .env_remove("RUSTRIVA_TEST_BAD_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

#[test]
fn stdio_negotiates_dispatches_rejects_bad_input_and_exits_on_eof() {
    let mut server = child("stdio").spawn().unwrap();
    let mut input = server.stdin.take().unwrap();
    let mut output = BufReader::new(server.stdout.take().unwrap())
        .lines()
        .map(Result::unwrap)
        .skip_while(|line| !line.starts_with('{'));
    let mut request = |message: Value| -> Value {
        writeln!(input, "{message}").unwrap();
        if message.get("id").is_none() {
            return Value::Null;
        }
        let response: Value = serde_json::from_str(&output.next().unwrap()).unwrap();
        assert_eq!(response["id"], message["id"]);
        response.get("result").unwrap_or(&response["error"]).clone()
    };
    let discovery = request(json!({"jsonrpc":"2.0", "id":0, "method":"server/discover",
        "params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28",
                           "io.modelcontextprotocol/clientCapabilities":{},
                           "io.modelcontextprotocol/clientInfo":{"name":"synthetic-client","version":"1"}}}}));
    assert!(
        discovery["supportedVersions"]
            .as_array()
            .unwrap()
            .contains(&json!("2026-07-28"))
    );
    let info = request(initialize());
    assert_eq!(info["protocolVersion"], "2025-11-25");
    assert!(info["capabilities"]["tools"].is_object());
    request(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let list = request(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let tools = list["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 14);
    for tool in tools {
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        let name = tool["name"].as_str().unwrap();
        let args = match name {
            "browser_list_tabs"
            | "browser_new_tab"
            | "browser_back"
            | "browser_forward"
            | "browser_reload"
            | "browser_snapshot"
            | "browser_list_workspaces" => json!({}),
            "browser_select_tab" | "browser_close_tab" | "browser_select_workspace" => {
                json!({"id":7})
            }
            "browser_click" => json!({"index":0}),
            "browser_fill" => json!({"index":0,"text":""}),
            "browser_navigate" => json!({"url":"https://example.test/"}),
            "browser_create_workspace" => json!({"name":"Synthetic"}),
            _ => panic!("Unexpected tool"),
        };
        assert_eq!(request(call(name, args))["isError"], false, "{name}");
    }
    let snapshot = request(call("browser_snapshot", json!({})));
    assert_eq!(snapshot["isError"], false);
    let controls: Value =
        serde_json::from_str(snapshot["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(controls[0]["index"], 0);
    let filled = request(call(
        "browser_fill",
        json!({"index":0,"text":"synthetic\ninput"}),
    ));
    assert_eq!(filled["structuredContent"]["filled"], true);
    let error = request(call("browser_click", json!({"index":1})));
    assert_eq!(error["isError"], true);
    assert_eq!(error["content"][0]["text"], "Snapshot expired.");
    for (name, args) in [
        ("browser_navigate", json!({"url":"javascript:private"})),
        ("browser_navigate", json!({"url":"file:///private"})),
        (
            "browser_navigate",
            json!({"url":"https://private@example.test"}),
        ),
        (
            "browser_fill",
            json!({"index":7, "text":"private".repeat(3000)}),
        ),
        ("browser_fill", json!({"index":0})),
        ("browser_click", json!({"index":-1})),
        ("browser_click", json!({"index":4294967296u64})),
        ("browser_click", json!({"index":1,"extra":"private"})),
        ("browser_new_tab", json!({"url":"private"})),
        ("browser_create_workspace", json!({"name":"   "})),
        ("browser_eval", json!({"script":"private"})),
    ] {
        let error = request(call(name, args));
        assert_eq!(error["isError"], true, "{name}");
        assert!(!error.to_string().contains("private"));
    }
    let large = call("browser_fill", json!({"index":1, "text":"x".repeat(65536)}));
    assert_eq!(request(large)["code"], -32600);
    let tabs = request(call("browser_list_tabs", json!({})));
    assert_eq!(tabs["structuredContent"]["tabs"], json!([7]));
    drop(input);
    let exit = server.wait_with_output().unwrap();
    assert!(exit.status.success() && exit.stderr.is_empty());
}

#[test]
fn http_refuses_to_start_without_a_valid_environment_token() {
    for token in [
        None,
        Some("short"),
        Some("                                "),
    ] {
        let mut server = child("1");
        if let Some(value) = token {
            server.env(TOKEN, value);
        }
        let exit = server.env("RUSTRIVA_TEST_BAD_TOKEN", "1").output().unwrap();
        assert!(exit.status.success() && exit.stderr.is_empty());
    }
}

struct HttpServer(Child);

impl Drop for HttpServer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn post(addr: SocketAddr, host: &str, headers: &str, body: Value) -> (u16, String) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut socket = loop {
        if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(100)) {
            break stream;
        }
        assert!(Instant::now() < deadline, "MCP listener did not start");
        thread::sleep(Duration::from_millis(10));
    };
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body = body.to_string();
    write!(
        socket,
        "POST /mcp HTTP/1.1\r\nHost: {host}\r\n{headers}\
        Accept: application/json, text/event-stream\r\nContent-Type: application/json\r\n\
        MCP-Protocol-Version: 2025-11-25\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = String::new();
    socket.read_to_string(&mut raw).unwrap();
    let (head, data) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, data.to_owned())
}

// A normal client can send the header and the JSON in separate TCP writes.
// On Windows, closing with unread bytes can reset the response stream.
fn split_post(addr: SocketAddr, headers: &str, expected: u16) {
    let mut socket = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
    socket.set_nodelay(true).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let body = initialize().to_string();
    write!(
        socket,
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\n{headers}Content-Length: {}\r\n\r\n",
        body.len()
    )
    .unwrap();
    // The rejection is already decided, but a bounded body is still in flight.
    let error = socket.peek(&mut [0]).unwrap_err();
    assert!(matches!(
        error.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ));
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket.write_all(body.as_bytes()).unwrap();
    let mut reply = String::new();
    socket.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with(&format!("HTTP/1.1 {expected} ")));
    assert!(reply.ends_with("\r\n\r\n"));
}

#[test]
fn loopback_http_authenticates_and_dispatches() {
    let addr = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap();
    let token = "x".repeat(32);
    let _server = HttpServer(
        child(&addr.port().to_string())
            .env(TOKEN, &token)
            .spawn()
            .unwrap(),
    );
    let host = addr.to_string();
    let auth = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(post(addr, &host, "", initialize()).0, 401);
    split_post(addr, "", 401);
    split_post(addr, &format!("{auth}Origin: null\r\n"), 403);
    assert_eq!(
        post(addr, &host, "Authorization: Bearer wrong\r\n", initialize()).0,
        401
    );
    assert_eq!(post(addr, &host, &auth.repeat(2), initialize()).0, 401);
    assert_eq!(post(addr, "other.test", &auth, initialize()).0, 403);
    for origin in ["null", "https://example.test"] {
        let headers = format!("{auth}Origin: {origin}\r\n");
        assert_eq!(post(addr, &host, &headers, initialize()).0, 403);
    }
    let (status, result) = post(addr, &host, &auth, initialize());
    assert_eq!(status, 200);
    assert!(!result.contains(&token));
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()["result"]["protocolVersion"],
        "2025-11-25"
    );
    let initialized = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    assert_eq!(post(addr, &host, &auth, initialized).0, 202);
    let (status, result) = post(addr, &host, &auth, call("browser_list_tabs", json!({})));
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()["result"]["structuredContent"]["tabs"],
        json!([7])
    );
    let large = call("browser_fill", json!({"index":1, "text":"x".repeat(65536)}));
    assert_eq!(post(addr, &host, &auth, large).0, 413);
}
