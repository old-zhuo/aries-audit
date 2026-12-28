use super::*;
use aries_audit_core::resolve_target;
use aries_audit_runtime::{NoObserver, Phase, SessionConfig, render_session_text, run_session};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::thread;
use std::time::Instant;

fn server() -> (TcpListener, Config) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cfg = serde_json::json!({
        "provider":"openai-chat", "model":"synthetic", "timeout_ms":5000,
        "endpoint":format!("http://{}/v1/chat/completions", listener.local_addr().unwrap()),
    });
    let config = Config::parse(&cfg.to_string(), |_| panic!("anonymous")).unwrap();
    (listener, config)
}

#[test]
fn cancellation_interrupts_both_header_wait_and_unfinished_stream() {
    for send_delta in [false, true] {
        let (listener, config) = server();
        let session = SessionConfig::default();
        let stop = session.cancel.clone();
        let peer = thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(4);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    _ => panic!("expected a connection"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut buf = [0; 4096];
            assert!(socket.read(&mut buf).unwrap() > 0);
            if send_delta {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 9999\r\n\r\ndata: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"a\"}}]}\n\n").unwrap();
            } else {
                stop.cancel();
            }
            // A dropped request closes the socket, not just the caller's wait.
            loop {
                match socket.read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => continue,
                    Err(e)
                        if matches!(
                            e.kind(),
                            ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                        ) =>
                    {
                        break;
                    }
                    Err(e) => panic!("client did not disconnect: {e}"),
                }
            }
        });
        let token = session.cancel.clone();
        let mut provider = ModelProvider::new(config, token.clone(), move |step, bytes| {
            assert!(send_delta);
            assert_eq!((step, bytes), (1, 1));
            token.cancel();
        })
        .unwrap();
        let target = resolve_target(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let outcome = run_session(&target, &session, &mut provider, &mut NoObserver);
        peer.join().unwrap();
        assert_eq!(outcome.phase, Phase::Cancelled);
        assert_eq!((outcome.steps, outcome.exit_code()), (0, 6));
        assert!(outcome.audit.is_none());
        assert_eq!(outcome.usage, Some((1, Usage::default())));
        assert!(
            render_session_text(&outcome).contains("input=unknown output=unknown total=unknown")
        );
    }
}

#[test]
fn request_cap_also_blocks_a_reused_provider() {
    let (listener, cfg) = server();
    let mut provider = ModelProvider::new(cfg, CancelToken::new(), |_, _| {}).unwrap();
    provider.requests = MAX_REQUESTS;
    let request = ModelRequest {
        step: 1,
        max_steps: 64,
        phase: Phase::Started,
        target_root: "",
        notes: &[],
        observation: None,
    };
    assert_eq!(provider.decide(&request), Err(Failure::RequestLimit.into()));
    listener.set_nonblocking(true).unwrap();
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn totals_require_each_count_and_never_wrap() {
    let a = Usage {
        input_tokens: Some(u64::MAX),
        output_tokens: Some(1),
        total_tokens: None,
    };
    let b = Usage {
        input_tokens: Some(1),
        output_tokens: Some(0),
        total_tokens: Some(1),
    };
    assert_eq!(
        aggregate(a, b),
        Usage {
            input_tokens: None,
            output_tokens: Some(1),
            total_tokens: None
        }
    );
}
