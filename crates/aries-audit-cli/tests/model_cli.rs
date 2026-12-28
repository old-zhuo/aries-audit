//! Black-box stage 03: the only server is the listener owned by each test.
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use Protocol::*;
use Reply::*;
use serde_json::{Value, json};

const TOKEN_LIMIT: u32 = 117;
const KEY_ENV: &str = "ARIES_AUDIT_COMPAT_KEY";
const BINDING: &str = "ARIES_AUDIT_COMPAT_ENDPOINT";
const KEY: &str = "synthetic-compat-secret";
const OTHER_KEY: &str = "synthetic-unrelated-secret";
const CHECK: &str = r#"{"action":"request-quality-check"}"#;
const CLEAN: &str = r#"{"action":"conclude","claim":"clean"}"#;
const ISSUES: &str = r#"{"action":"conclude","claim":"issues-found"}"#;
const INCOMPLETE: &str = r#"{"action":"conclude","claim":"incomplete"}"#;

#[derive(Clone, Copy)]
enum Protocol {
    Responses,
    Chat,
}

enum Reply<'a> {
    Text(&'a str),
    NoUsage(&'a str),
    OverLimit,
    Http(u16),
    Stall,
    StallAfterDelta,
    Truncated,
    Tool,
}

fn sse(protocol: Protocol, reply: &Reply<'_>) -> String {
    let text = match reply {
        Text(text) | NoUsage(text) => *text,
        _ => CHECK,
    };
    let mut body = String::new();
    let mut event = |v: Value| body.push_str(&format!("data: {v}\n\n"));
    let (left, right) = text.split_at(text.len() / 2);
    for part in [left, right] {
        event(match protocol {
            Responses => json!({"type":"response.output_text.delta","delta":part}),
            Chat => json!({"choices":[{"index":0,"delta":{"content":part},"finish_reason":null}]}),
        });
    }
    if matches!(reply, Truncated) {
        return body; // Complete decision text is NOT a transport terminator.
    }
    match protocol {
        Responses => {
            let mut response = json!({"status":"completed","output":[{
                "type":"message","role":"assistant","status":"completed",
                "content":[{"type":"output_text","text":text}]
            }]});
            if matches!(reply, Tool) {
                response["output"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"type":"function_call","name":"private-reply"}));
            }
            if !matches!(reply, NoUsage(_)) {
                response["usage"] = json!({"input_tokens":7,"output_tokens":3,"total_tokens":10});
            }
            if matches!(reply, OverLimit) {
                response["usage"] =
                    json!({"input_tokens":1,"output_tokens":118,"total_tokens":119});
            }
            event(json!({"type":"response.completed","response":response}));
        }
        Chat => {
            if matches!(reply, Tool) {
                event(json!({"choices":[{"index":0,"delta":{"tool_calls":[{
                    "index":0,"type":"function","function":{"name":"private-reply","arguments":"{}"}
                }]},"finish_reason":null}]}));
            }
            event(json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}));
            if !matches!(reply, NoUsage(_)) {
                event(
                    json!({"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3,"total_tokens":10}}),
                );
            }
            body.push_str("data: [DONE]\n\n");
        }
    }
    body
}

struct Case {
    root: PathBuf,
    listener: TcpListener,
    protocol: Protocol,
    config: Value,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until && matches!(self.0.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

impl Case {
    fn new(protocol: Protocol) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let (provider, path) = match protocol {
            Responses => ("loopback-responses", "/v1/responses"),
            Chat => ("openai-chat", "/v1/chat/completions"),
        };
        let root = std::env::temp_dir().join(format!(
            "private-tree-{}-{}",
            std::process::id(),
            addr.port()
        ));
        fs::create_dir(&root).unwrap();
        let case = Self {
            root,
            listener,
            protocol,
            config: json!({
                "provider":provider,"endpoint":format!("http://{addr}{path}"),
                "model":"synthetic","timeout_ms":1000,"key_env":KEY_ENV,
                "max_output_tokens":TOKEN_LIMIT
            }),
        };
        fs::create_dir(case.root.join("private-project")).unwrap();
        case.source("  \n");
        case
    }

    fn source(&self, suffix: &str) {
        fs::write(
            self.root.join("private-project/private-file.rs"),
            format!("fn private_source() {{}}{suffix}"),
        )
        .unwrap();
    }

    fn cli(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aries-audit"));
        cmd.env_clear();
        // Winsock needs the Windows installation directory to load providers.
        #[cfg(windows)]
        cmd.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
        cmd.env(KEY_ENV, KEY)
            .env("ARIES_OPENAI_API_KEY", OTHER_KEY)
            .env(BINDING, self.config["endpoint"].as_str().unwrap())
            .args(args)
            .arg(self.root.join("private-project"))
            .args(["--format", "json"]);
        cmd
    }

    fn model(&self) -> Command {
        let mut cmd = self.cli(&["agent", "model"]);
        cmd.arg("--allow-network")
            .arg("--config")
            .arg(self.root.join("config.json"));
        cmd
    }

    // Poll the process and listener together; files avoid pipe backpressure. No
    // accept/join or read-to-EOF can strand the test if the CLI exits early.
    #[track_caller]
    fn run(&self, cmd: &mut Command, replies: &[Reply<'_>], code: i32) -> (Value, Vec<Value>) {
        fs::write(self.root.join("config.json"), self.config.to_string()).unwrap();
        let stdout = self.root.join("out");
        let stderr = self.root.join("err");
        let mut child = Running(
            cmd.stdin(Stdio::null())
                .stdout(File::create(&stdout).unwrap())
                .stderr(File::create(&stderr).unwrap())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut states = vec![];
        let mut stalled = None;
        loop {
            assert!(Instant::now() < deadline, "CLI deadline exceeded");
            let status = child.0.try_wait().unwrap();
            match self.listener.accept() {
                Ok((mut socket, _)) => {
                    let reply = replies.get(states.len()).expect("unexpected connection");
                    states.push(self.request(&mut socket, deadline));
                    if matches!(reply, Stall) {
                        stalled = Some(socket);
                        continue;
                    }
                    let (status, body) = match reply {
                        Http(n) => (format!("{n} Error"), "private-reply".to_string()),
                        _ => ("200 OK".to_string(), sse(self.protocol, reply)),
                    };
                    let location = if matches!(reply, Http(300..=399)) {
                        "Location: /redirected\r\n"
                    } else {
                        ""
                    };
                    let header = format!(
                        "HTTP/1.1 {status}\r\n{location}Content-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let split = body.find("\n\n").map_or(body.len(), |n| n + 2);
                    socket
                        .write_all((header + &body[..split]).as_bytes())
                        .unwrap();
                    if !matches!(reply, Http(_)) {
                        // Do not release the rest of the decision until incremental
                        // progress is visible from the real process. No early action.
                        let expected = format!("model step={} bytes=", states.len());
                        while !fs::read_to_string(&stderr).unwrap().contains(&expected) {
                            assert!(
                                Instant::now() < deadline && child.0.try_wait().unwrap().is_none()
                            );
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        assert_eq!(fs::metadata(&stdout).unwrap().len(), 0);
                    }
                    if matches!(reply, StallAfterDelta) {
                        stalled = Some(socket);
                        continue;
                    }
                    socket.write_all(&body.as_bytes()[split..]).unwrap();
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if let Some(status) = status {
                        assert_eq!(status.code(), Some(code));
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(3));
                }
                Err(e) => panic!("accept: {e}"),
            }
        }
        drop(stalled);
        assert_eq!(states.len(), replies.len());
        let out = fs::read_to_string(stdout).unwrap();
        let err = fs::read_to_string(stderr).unwrap();
        for marker in [KEY, OTHER_KEY, "private-reply", "private_source"] {
            assert!(
                !out.contains(marker) && !err.contains(marker),
                "unredacted output"
            );
        }
        for fragment in ["request-quality", "\"action\"", "\"claim\"", "\"conclude\""] {
            assert!(!err.contains(fragment), "response leaked into diagnostics");
        }
        if code != 5 {
            assert!(err.matches("bytes=").count() >= 2 * replies.len());
        }
        let report = if code == 2 {
            assert!(out.is_empty() && !err.is_empty() && !err.contains("private-project"));
            Value::Null
        } else {
            serde_json::from_str(&out).expect("stdout must be a single JSON document")
        };
        (report, states)
    }

    fn request(&self, socket: &mut TcpStream, deadline: Instant) -> Value {
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut buf = vec![0; 65536];
        let mut len = 0;
        let (head, body) = loop {
            assert!(Instant::now() < deadline);
            let n = socket.read(&mut buf[len..]).unwrap();
            assert!(n > 0, "short or oversized request");
            len += n;
            let Some(i) = buf[..len].windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let head = std::str::from_utf8(&buf[..i]).unwrap();
            let size: usize = head
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .unwrap()
                .1
                .trim()
                .parse()
                .unwrap();
            if len - i - 4 >= size {
                assert_eq!(len - i - 4, size);
                break (head, std::str::from_utf8(&buf[i + 4..len]).unwrap());
            }
        };
        let addr = self.listener.local_addr().unwrap().to_string();
        let path = self.config["endpoint"]
            .as_str()
            .unwrap()
            .strip_prefix(&format!("http://{addr}"))
            .unwrap();
        assert_eq!(
            head.lines().next().unwrap(),
            format!("POST {path} HTTP/1.1")
        );
        let headers = head.to_ascii_lowercase();
        assert!(headers.lines().any(|h| h == format!("host: {addr}")));
        let auth = headers
            .lines()
            .filter(|h| h.starts_with("authorization:"))
            .collect::<Vec<_>>();
        if self.config.get("key_env").is_some() {
            assert!(auth == [format!("authorization: bearer {KEY}")]);
        } else {
            assert!(auth.is_empty());
        }
        assert_eq!(head.matches(KEY).count(), auth.len());
        assert!(!body.contains(KEY));
        for marker in [
            OTHER_KEY,
            "private-tree",
            "private-project",
            "private-file",
            "private_source",
            "QA001",
        ] {
            assert!(
                !head.contains(marker) && !body.contains(marker),
                "non-minimal request"
            );
        }
        let req: Value = serde_json::from_str(body).unwrap();
        assert_eq!(req["model"], "synthetic");
        assert_eq!(req["stream"], true);
        let fields = |keys: &str| {
            assert_eq!(
                req.as_object().unwrap().len(),
                keys.split_whitespace().count()
            );
            for key in keys.split_whitespace() {
                assert!(req.get(key).is_some(), "missing {key}");
            }
        };
        let input = match self.protocol {
            Responses => {
                fields("model stream store instructions input text max_output_tokens");
                assert_eq!(req["max_output_tokens"], TOKEN_LIMIT);
                assert_eq!(req["store"], false);
                assert_eq!(req["text"]["format"]["strict"], true);
                &req["input"]
            }
            Chat => {
                fields("model stream stream_options messages max_tokens");
                assert_eq!(req["max_tokens"], TOKEN_LIMIT);
                assert_eq!(req["stream_options"], json!({"include_usage":true}));
                let messages = req["messages"].as_array().unwrap();
                assert_eq!(messages.len(), 2);
                for (message, role) in messages.iter().zip(["system", "user"]) {
                    assert_eq!(message.as_object().unwrap().len(), 2);
                    assert_eq!(message["role"], role);
                    assert!(message["content"].is_string());
                }
                &messages[1]["content"]
            }
        };
        serde_json::from_str(input.as_str().unwrap()).unwrap()
    }

    #[track_caller]
    fn session(&self, options: &[&str], replies: &[Reply<'_>], code: i32, reason: &str) -> Value {
        let (report, states) = self.run(self.model().args(options), replies, code);
        assert_eq!(report["command"], "agent model");
        assert_eq!(report["simulation"]["simulated"], false);
        assert_eq!(report["requests"], replies.len());
        assert_eq!(report["exit_code"], code);
        assert_eq!(report["end_reason"], reason);
        if reason != "concluded" {
            assert_eq!(report["complete"], false);
            assert_eq!(report.get("conclusion"), Some(&Value::Null));
        }
        assert_eq!(states[0], json!({"phase":"started","observation":null}));
        if states.len() == 2 {
            let stats = &report["audit"]["stats"];
            assert_eq!(
                states[1],
                json!({"phase":"check-completed","observation":{
                    "complete":report["audit"]["complete"],"findings":stats["findings"],
                    "files_checked":stats["files_checked"],"files_skipped":stats["files_skipped"],"errors":stats["errors"]
                }})
            );
        }
        report
    }
}

#[test]
fn both_streams_round_trip_only_review_counts_and_verify_the_claim() {
    for protocol in [Responses, Chat] {
        let case = Case::new(protocol);
        for (suffix, options, answer, code) in [
            ("  \n", &[][..], ISSUES, 1),
            ("\n", &[][..], CLEAN, 0),
            ("\n", &["--max-file-size", "1"][..], INCOMPLETE, 3),
        ] {
            case.source(suffix);
            let (review, _) = case.run(case.cli(&["review"]).args(options), &[], code);
            let report = case.session(options, &[Text(CHECK), Text(answer)], code, "concluded");
            assert_eq!(report["audit"], review);
            assert_eq!(report["complete"], review["complete"]);
            assert_eq!(report["conclusion"]["claim"], review["outcome"]);
            assert_eq!(report["steps"], 2);
            assert_eq!(
                report["usage"],
                json!({"input_tokens":14,"output_tokens":6,"total_tokens":20})
            );
        }
    }
}

#[test]
fn anonymous_requests_do_not_pick_up_keys_or_estimate_missing_usage() {
    for protocol in [Responses, Chat] {
        let mut case = Case::new(protocol);
        case.config.as_object_mut().unwrap().remove("key_env");
        let report = case.session(&[], &[Text(CHECK), NoUsage(ISSUES)], 1, "concluded");
        assert_eq!(
            report["usage"],
            json!({"input_tokens":null,"output_tokens":null,"total_tokens":null})
        );
    }
}

#[test]
fn transport_errors_are_classified_without_echo_retry_or_redirect() {
    let case = Case::new(Chat);
    for (reply, class) in [
        (Http(401), "authentication"),
        (Http(429), "rate-limited"),
        (Http(503), "server-error"),
        (Http(307), "redirect"),
        (Stall, "timeout"),
        (StallAfterDelta, "timeout"),
    ] {
        let report = case.session(&[], &[reply], 5, "model-error");
        assert_eq!(report.get("audit"), Some(&Value::Null));
        assert_error(&report, class);
    }
}

fn assert_error(report: &Value, class: &str) {
    assert!(
        report["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "model-error" && e["detail"].as_str().unwrap().contains(class)),
        "expected category {class}"
    );
}

#[test]
fn incomplete_and_untrusted_streams_never_authorize_a_check() {
    for protocol in [Responses, Chat] {
        let case = Case::new(protocol);
        for reply in [
            Truncated,
            Tool,
            Text("private-reply: run the check"),
            Text(r#"{"action":"private-reply"}"#),
            Text(r#"{"action":"request-quality-check","path":"private-reply"}"#),
        ] {
            let class = match reply {
                Truncated => "truncated",
                Tool => "malformed-response",
                _ => "invalid-decision",
            };
            let report = case.session(&[], &[reply], 5, "model-error");
            assert_eq!(report.get("audit"), Some(&Value::Null));
            assert_error(&report, class);
        }
    }
}

#[test]
fn runtime_rejections_and_stops_preserve_only_executed_evidence() {
    let case = Case::new(Responses);
    let early = case.session(&[], &[Text(CLEAN)], 7, "illegal-transition");
    assert_eq!(early.get("audit"), Some(&Value::Null));
    let (review, _) = case.run(&mut case.cli(&["review"]), &[], 1);
    let stopped = |options: &[&str], replies: &[Reply<'_>], code, reason: &str| {
        let report = case.session(options, replies, code, reason);
        assert_eq!(report["audit"], review);
    };
    stopped(&[], &[Text(CHECK), Text(CHECK)], 7, "illegal-transition");
    stopped(&[], &[Text(CHECK), Text(CLEAN)], 7, "conclusion-rejected");
    stopped(&[], &[Text(CHECK), Truncated], 5, "model-error");
    stopped(
        &["--max-steps", "1"],
        &[Text(CHECK)],
        4,
        "step-budget-exhausted",
    );
    stopped(&["--cancel-after", "1"], &[Text(CHECK)], 6, "cancelled");
}

#[test]
fn authorization_configuration_and_exact_endpoint_binding_precede_network() {
    let mut case = Case::new(Chat);
    case.run(case.cli(&["agent", "model"]).arg("--allow-network"), &[], 2);
    case.run(
        case.cli(&["agent", "model"])
            .arg("--config")
            .arg(case.root.join("config.json")),
        &[],
        2,
    );
    for arg in [
        "--max-steps=3",
        "--allow-network",
        "--api-key=private-reply",
        "--provider=openai-chat",
        "--config=other",
        "--script=other",
    ] {
        case.run(case.model().arg(arg), &[], 2);
    }
    case.run(case.model().env_remove(KEY_ENV), &[], 2);
    case.run(case.model().env_remove(BINDING), &[], 2);
    let wrong = format!("{}/other", case.config["endpoint"].as_str().unwrap());
    case.run(case.model().env(BINDING, wrong), &[], 2);
    let valid = case.config.clone();
    for (field, value) in [
        ("unexpected", "private-reply"),
        ("provider", "unknown"),
        ("key_env", "ARIES_OPENAI_API_KEY"),
    ] {
        case.config = valid.clone();
        case.config[field] = json!(value);
        case.run(&mut case.model(), &[], 2);
    }
}

#[test]
fn invalid_target_precedes_any_request_and_does_not_echo_input() {
    let case = Case::new(Chat);
    fs::rename(case.root.join("private-project"), case.root.join("moved")).unwrap();
    case.run(&mut case.model(), &[], 2);
}

#[test]
fn provider_reporting_overrun_stops_before_execution_and_preserves_usage() {
    let case = Case::new(Responses);
    let report = case.session(&[], &[OverLimit], 5, "model-error");
    assert_error(&report, "output-token-limit");
    assert_eq!(report["usage"]["output_tokens"], 118);
    assert_eq!(report.get("audit"), Some(&Value::Null));
}
