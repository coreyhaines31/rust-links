//! A small HTTP/1.1 server on `std::net`: one thread and one request per connection.

use crate::app::{App, Request, Response};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// Largest request head (request line and headers) and body the server reads, in bytes.
pub const MAX_HEAD_LEN: usize = 16 * 1024;
pub const MAX_BODY_LEN: usize = 64 * 1024;

/// How long a connection may sit idle while its request is read or its response written.
const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// How often the accept loop checks `stop` while no connection is waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Serves `app` on `listener` until `stop` becomes true, then waits for open requests to
/// finish before returning.
pub fn serve(listener: TcpListener, app: Arc<App>, stop: Arc<AtomicBool>) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                workers.retain(|w| !w.is_finished());
                let app = Arc::clone(&app);
                workers.push(thread::spawn(move || {
                    if let Err(e) = handle_connection(stream, &app) {
                        if !quiet(&e) {
                            eprintln!("rust-links: connection error: {e}");
                        }
                    }
                }));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(POLL_INTERVAL),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                // Such as running out of file descriptors: wait for some to close.
                eprintln!("rust-links: accept failed: {e}");
                thread::sleep(POLL_INTERVAL);
            }
        }
    }
    for w in workers {
        let _ = w.join();
    }
    Ok(())
}

/// Errors that only mean the client went away or was too slow, which aren't worth a log line.
fn quiet(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        e.kind(),
        WouldBlock | TimedOut | UnexpectedEof | BrokenPipe | ConnectionReset | ConnectionAborted
    )
}

fn handle_connection(stream: TcpStream, app: &App) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let response = match read_request(&mut reader, &mut writer) {
        Ok(req) => app.handle(&req),
        Err(Refused(status, message)) => Response::text(status, message),
        Err(Failed(e)) => return Err(e),
    };
    write_response(&mut writer, &response)?;
    writer.flush()?;
    let _ = writer.shutdown(std::net::Shutdown::Write);
    Ok(())
}

/// Why a request couldn't be read.
enum ReadError {
    /// The request was malformed or too big: answer with this status and message.
    Refused(u16, &'static str),
    /// The connection itself failed: answer nothing.
    Failed(io::Error),
}

use ReadError::{Failed, Refused};

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        Failed(e)
    }
}

fn read_request(reader: &mut impl BufRead, writer: &mut impl Write) -> Result<Request, ReadError> {
    let mut head_len = 0;
    let request_line = read_head_line(reader, &mut head_len)?;
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Refused(400, "bad request\n"));
    };
    if method.is_empty() || !target.starts_with('/') || !version.starts_with("HTTP/1.") {
        return Err(Refused(400, "bad request\n"));
    }
    let mut req = Request::new(method, target);
    loop {
        let line = read_head_line(reader, &mut head_len)?;
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(Refused(400, "bad request\n"));
        };
        if name.is_empty() || name.contains([' ', '\t']) {
            return Err(Refused(400, "bad request\n"));
        }
        req = req.with_header(name, value.trim());
    }
    if req.header("transfer-encoding").is_some() {
        return Err(Refused(501, "chunked request bodies are not supported\n"));
    }
    let mut lengths = req
        .headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("content-length"));
    let len = match (lengths.next(), lengths.next()) {
        (None, _) => 0,
        (Some((_, v)), None) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => {
            v.parse::<usize>().unwrap_or(usize::MAX)
        }
        _ => return Err(Refused(400, "bad request\n")),
    };
    if len > MAX_BODY_LEN {
        return Err(Refused(413, "request body is too large\n"));
    }
    if len > 0 {
        if req
            .header("expect")
            .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
        {
            writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            writer.flush()?;
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body)?;
        req.body = body;
    }
    Ok(req)
}

/// Reads one line of the request head without its line ending, counting its bytes in
/// `head_len` so the whole head stays under `MAX_HEAD_LEN`.
fn read_head_line(reader: &mut impl BufRead, head_len: &mut usize) -> Result<String, ReadError> {
    let mut line = Vec::new();
    let limit = (MAX_HEAD_LEN - *head_len) as u64 + 1;
    let n = reader.by_ref().take(limit).read_until(b'\n', &mut line)?;
    if n == 0 {
        // The client closed the connection without sending (the rest of) a request.
        return Err(Failed(io::ErrorKind::UnexpectedEof.into()));
    }
    *head_len += n;
    if *head_len > MAX_HEAD_LEN {
        return Err(Refused(431, "request head is too large\n"));
    }
    if line.pop() != Some(b'\n') {
        // The client closed the connection partway through the head.
        return Err(Refused(400, "bad request\n"));
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8(line).map_err(|_| Refused(400, "bad request\n"))
}

fn write_response(w: &mut impl Write, r: &Response) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {} {}\r\n", r.status, reason(r.status));
    for (name, value) in &r.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if r.status != 204 {
        head.push_str(&format!("Content-Length: {}\r\n", r.body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    w.write_all(head.as_bytes())?;
    w.write_all(&r.body)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> Result<Request, (u16, String)> {
        let mut sent = Vec::new();
        read_request(&mut raw.as_bytes(), &mut sent).map_err(|e| match e {
            Refused(status, _) => (status, String::from_utf8_lossy(&sent).into_owned()),
            Failed(e) => (0, e.to_string()),
        })
    }

    fn status_of(raw: &str) -> u16 {
        parse(raw).err().map_or(0, |(status, _)| status)
    }

    #[test]
    fn reads_the_method_target_headers_and_body() {
        let req = parse("POST /api/links?x=1 HTTP/1.1\r\nHost: a\r\nAuthorization:  Bearer t \r\nContent-Length: 4\r\n\r\nbodyEXTRA").unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.target, "/api/links?x=1");
        assert_eq!(req.header("authorization"), Some("Bearer t"));
        assert_eq!(req.body, b"body");
    }

    #[test]
    fn accepts_bare_line_feeds() {
        let req = parse("GET /bf HTTP/1.0\nReferer: https://a.example/\n\n").unwrap();
        assert_eq!(req.header("referer"), Some("https://a.example/"));
        assert!(req.body.is_empty());
    }

    #[test]
    fn answers_100_continue_before_reading_an_expected_body() {
        let mut sent = Vec::new();
        let raw =
            "PUT /api/links/x HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n{}";
        let req = read_request(&mut raw.as_bytes(), &mut sent).ok().unwrap();
        assert_eq!(req.body, b"{}");
        assert_eq!(sent, b"HTTP/1.1 100 Continue\r\n\r\n");
    }

    #[test]
    fn refuses_malformed_or_oversized_requests() {
        assert_eq!(status_of("GET\r\n\r\n"), 400);
        assert_eq!(status_of("GET / HTTP/1.1 extra\r\n\r\n"), 400);
        assert_eq!(status_of("GET example.com HTTP/1.1\r\n\r\n"), 400);
        assert_eq!(status_of("GET / SPDY/3\r\n\r\n"), 400);
        assert_eq!(status_of("GET / HTTP/1.1\r\nno colon\r\n\r\n"), 400);
        assert_eq!(status_of("GET / HTTP/1.1\r\nBad Name: x\r\n\r\n"), 400);
        assert_eq!(status_of("GET / HTTP/1.1\r\nHost: a"), 400);
        assert_eq!(status_of("GET / HTTP/1.1\r\n"), 0);
        assert_eq!(status_of(""), 0);
        assert_eq!(
            status_of("POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n"),
            400
        );
        assert_eq!(
            status_of("POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab"),
            400
        );
        assert_eq!(
            status_of("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"),
            501
        );
        let big = format!(
            "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY_LEN + 1
        );
        assert_eq!(status_of(&big), 413);
        let long_header = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD_LEN));
        assert_eq!(status_of(&long_header), 431);
    }

    #[test]
    fn writes_a_response_with_its_length_and_closes() {
        let mut out = Vec::new();
        write_response(&mut out, &Response::text(404, "no such link\n")).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 13\r\nConnection: close\r\n\r\nno such link\n"
        );
        let mut out = Vec::new();
        write_response(&mut out, &Response::empty(204)).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"
        );
    }
}
