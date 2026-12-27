//! The server over a real socket on 127.0.0.1, with raw HTTP requests.

#[path = "../src/testdir.rs"]
mod testdir;

use rust_links::app::{App, Config};
use rust_links::server::serve;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use testdir::TestDir;

const TOKEN: &str = "test-token-0123456789";

struct Server {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<std::io::Result<()>>>,
    _dir: TestDir,
}

impl Server {
    fn start() -> Self {
        let dir = TestDir::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Arc::new(App::new(Config {
            data_dir: dir.path().join("data"),
            token: TOKEN.to_string(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = Some(thread::spawn({
            let stop = Arc::clone(&stop);
            move || serve(listener, app, stop)
        }));
        Server {
            addr,
            stop,
            thread,
            _dir: dir,
        }
    }

    /// Sends `raw` as written and returns the whole response.
    fn send(&self, raw: &str) -> String {
        let mut s = TcpStream::connect(self.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    fn request(&self, method: &str, target: &str, headers: &str, body: &str) -> String {
        self.send(&format!(
            "{method} {target} HTTP/1.1\r\nHost: links.test\r\n{headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        ))
    }

    fn api(&self, method: &str, target: &str, body: &str) -> String {
        let auth = format!("Authorization: Bearer {TOKEN}\r\n");
        self.request(method, target, &auth, body)
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            t.join().unwrap().unwrap();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

fn body(response: &str) -> &str {
    response.split_once("\r\n\r\n").map_or("", |(_, b)| b)
}

#[test]
fn creates_redirects_and_reports_over_http() {
    let server = Server::start();
    let url =
        "https://shop.example/?utm_source=newsletter&utm_medium=email&utm_campaign=black-friday";
    let created = server.api(
        "POST",
        "/api/links",
        &format!(r#"{{"slug":"bf","url":"{url}"}}"#),
    );
    assert!(created.starts_with("HTTP/1.1 201 Created\r\n"), "{created}");
    assert!(created.contains("Content-Type: application/json\r\n"));
    assert!(body(&created).starts_with(r#"{"slug":"bf","url":"https://shop.example/"#));

    let visit = server.request("GET", "/bf", "Referer: https://mail.example/\r\n", "");
    assert!(visit.starts_with("HTTP/1.1 302 Found\r\n"), "{visit}");
    assert!(visit.contains(&format!("Location: {url}\r\n")));
    assert!(visit.contains("Cache-Control: no-store\r\n"));
    assert!(visit.contains("Content-Length: 0\r\n"));
    assert!(visit.contains("Connection: close\r\n"));
    assert!(server
        .request("GET", "/bf", "", "")
        .starts_with("HTTP/1.1 302"));

    let report = server.api("GET", "/api/reports/campaigns", "");
    assert!(report.starts_with("HTTP/1.1 200 OK\r\n"));
    assert_eq!(
        body(&report),
        r#"{"campaigns":[{"utm_campaign":"black-friday","clicks":2}]}"#
    );
    let deleted = server.api("DELETE", "/api/links/bf", "");
    assert!(
        deleted.starts_with("HTTP/1.1 204 No Content\r\n"),
        "{deleted}"
    );
    assert!(!deleted.contains("Content-Length"));
    assert!(server
        .request("GET", "/bf", "", "")
        .starts_with("HTTP/1.1 404 Not Found\r\n"));
}

#[test]
fn health_and_auth_over_http() {
    let server = Server::start();
    let health = server.request("GET", "/healthz", "", "");
    assert!(health.starts_with("HTTP/1.1 200 OK\r\n"));
    assert_eq!(body(&health), "ok\n");
    let denied = server.request("GET", "/api/links", "Authorization: Bearer nope\r\n", "");
    assert!(denied.starts_with("HTTP/1.1 401 Unauthorized\r\n"));
    assert!(denied.contains("WWW-Authenticate: Bearer\r\n"));
    let wrong_method = server.request("POST", "/healthz", "", "");
    assert!(wrong_method.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));
    assert!(wrong_method.contains("Allow: GET\r\n"));
}

#[test]
fn refuses_malformed_requests_over_http() {
    let server = Server::start();
    assert!(server
        .send("nonsense\r\n\r\n")
        .starts_with("HTTP/1.1 400 Bad Request\r\n"));
    let chunked = "POST /api/links HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n";
    assert!(server
        .send(chunked)
        .starts_with("HTTP/1.1 501 Not Implemented\r\n"));
    let big = "POST /api/links HTTP/1.1\r\nContent-Length: 10000000\r\n\r\n";
    assert!(server
        .send(big)
        .starts_with("HTTP/1.1 413 Content Too Large\r\n"));
    // The server keeps serving after bad requests and after a client that sends nothing.
    drop(TcpStream::connect(server.addr).unwrap());
    assert!(server
        .request("GET", "/healthz", "", "")
        .starts_with("HTTP/1.1 200"));
}

#[test]
fn answers_100_continue_like_curl_expects_for_larger_bodies() {
    let server = Server::start();
    let url = format!("https://example.com/?utm_campaign={}", "x".repeat(1500));
    let json = format!(r#"{{"slug":"long","url":"{url}"}}"#);
    let mut s = TcpStream::connect(server.addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let head = format!(
        "POST /api/links HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
        json.len()
    );
    s.write_all(head.as_bytes()).unwrap();
    let mut interim = [0u8; 25];
    s.read_exact(&mut interim).unwrap();
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    s.write_all(json.as_bytes()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    assert!(out.starts_with("HTTP/1.1 201 Created\r\n"), "{out}");
}

#[test]
fn stopping_lets_an_open_request_finish() {
    let mut server = Server::start();
    let mut s = TcpStream::connect(server.addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"GET /healthz HTTP/1.1\r\n").unwrap();
    // Give the server time to accept the connection before it is asked to stop.
    thread::sleep(Duration::from_millis(200));
    server.stop.store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(100));
    s.write_all(b"Host: links.test\r\n\r\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    assert!(out.starts_with("HTTP/1.1 200 OK\r\n"), "{out}");
    server.stop();
    assert!(TcpStream::connect(server.addr).is_err());
}

#[test]
fn concurrent_creates_of_one_slug_store_it_once() {
    let server = Arc::new(Server::start());
    let workers: Vec<_> = (0..8)
        .map(|i| {
            let server = Arc::clone(&server);
            thread::spawn(move || {
                server.api(
                    "POST",
                    "/api/links",
                    &format!(r#"{{"slug":"race","url":"https://example.com/{i}"}}"#),
                )
            })
        })
        .collect();
    let statuses: Vec<String> = workers
        .into_iter()
        .map(|w| w.join().unwrap()[9..12].to_string())
        .collect();
    assert_eq!(
        statuses.iter().filter(|s| *s == "201").count(),
        1,
        "{statuses:?}"
    );
    assert_eq!(
        statuses.iter().filter(|s| *s == "409").count(),
        7,
        "{statuses:?}"
    );
}
