//! The built `rust-links` binary: its exit codes, startup line, and shutdown on SIGTERM.

#[path = "../src/testdir.rs"]
mod testdir;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use testdir::TestDir;

const TOKEN: &str = "test-token-0123456789";

/// The binary with every `LINKS_` variable cleared, so the caller's environment can't leak in.
fn links() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rust-links"));
    for name in ["LINKS_TOKEN", "LINKS_DATA_DIR", "LINKS_PORT", "LINKS_HOST"] {
        cmd.env_remove(name);
    }
    cmd.stdin(Stdio::null());
    cmd
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn bad_settings_exit_with_2_and_say_what_to_fix() {
    let cases: [(&[(&str, &str)], &str); 4] = [
        (&[], "set LINKS_TOKEN to a secret of at least 16 characters"),
        (&[("LINKS_TOKEN", "short")], "LINKS_TOKEN"),
        (
            &[("LINKS_TOKEN", TOKEN), ("LINKS_PORT", "70000")],
            "LINKS_PORT",
        ),
        (
            &[("LINKS_TOKEN", TOKEN), ("LINKS_HOST", "example.com")],
            "LINKS_HOST",
        ),
    ];
    for (vars, expected) in cases {
        let out = links().envs(vars.iter().copied()).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{vars:?}: {stderr}");
        assert!(stderr.starts_with("rust-links: "), "{stderr}");
        assert!(stderr.contains(expected), "{vars:?}: {stderr}");
        assert!(!stderr.contains(TOKEN));
    }
}

#[test]
fn a_port_already_in_use_exits_with_1() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let out = links()
        .env("LINKS_TOKEN", TOKEN)
        .env("LINKS_PORT", &port)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!("can't listen on 127.0.0.1:{port}")),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn serves_until_sigterm_then_exits_with_0() {
    let dir = TestDir::new();
    let data = dir.path().join("links-data");
    let port = free_port();
    let mut child = links()
        .env("LINKS_TOKEN", TOKEN)
        .env("LINKS_PORT", port.to_string())
        .env("LINKS_DATA_DIR", &data)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut first = String::new();
    stderr.read_line(&mut first).unwrap();
    assert_eq!(
        first,
        format!(
            "rust-links: serving http://127.0.0.1:{port} with data in {}\n",
            data.display()
        )
    );

    let call = |raw: String| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    };
    let json = r#"{"slug":"go","url":"https://example.com/?utm_campaign=cli"}"#;
    let created = call(format!(
        "POST /api/links HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {}\r\n\r\n{json}",
        json.len()
    ));
    assert!(created.starts_with("HTTP/1.1 201"), "{created}");
    let visit = call("GET /go HTTP/1.1\r\n\r\n".to_string());
    assert!(visit.starts_with("HTTP/1.1 302"), "{visit}");

    let killed = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0));

    let links = std::fs::read_to_string(data.join("links.tsv")).unwrap();
    assert!(links.starts_with("go\thttps://example.com/?utm_campaign=cli\t"));
    let clicks = std::fs::read_to_string(data.join("clicks.tsv")).unwrap();
    assert!(clicks.ends_with("\tgo\t\t\t\tcli\t\t\n"), "{clicks:?}");
}
