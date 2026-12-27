//! The routes, called through `App::handle` without a socket.

#[path = "../src/testdir.rs"]
mod testdir;

use rust_links::app::{App, Clock, Config, Request, Response};
use rust_links::store::load_clicks;
use rust_links::utm::Utm;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use testdir::TestDir;

const TOKEN: &str = "test-token-0123456789";

/// A clock that starts at the Unix epoch and moves only when told to.
#[derive(Clone, Default)]
struct TestClock(Arc<AtomicU64>);

impl TestClock {
    fn advance(&self, secs: u64) {
        self.0.fetch_add(secs, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Harness {
    dir: TestDir,
    app: App,
    clock: TestClock,
}

impl Harness {
    fn new() -> Self {
        Harness::with_token(TOKEN)
    }

    fn with_token(token: &str) -> Self {
        let dir = TestDir::new();
        let clock = TestClock::default();
        let cfg = Config {
            data_dir: dir.path().join("data"),
            token: token.to_string(),
        };
        let app = App::with_clock(cfg, Box::new(clock.clone()));
        Harness { dir, app, clock }
    }

    fn call(&self, req: Request) -> Response {
        self.app.handle(&req)
    }

    fn get(&self, target: &str) -> Response {
        self.call(Request::new("GET", target))
    }

    fn authed(&self, method: &str, target: &str, body: &str) -> Response {
        self.call(
            Request::new(method, target)
                .with_header("Authorization", &format!("Bearer {TOKEN}"))
                .with_body(body),
        )
    }

    fn create_link(&self, slug: &str, url: &str) -> Response {
        self.authed(
            "POST",
            "/api/links",
            &format!(r#"{{"slug":"{slug}","url":"{url}"}}"#),
        )
    }

    fn clicks(&self) -> Vec<rust_links::store::Click> {
        load_clicks(&self.dir.path().join("data")).unwrap()
    }

    fn links_body(&self) -> String {
        self.authed("GET", "/api/links", "").body_text()
    }
}

#[test]
fn a_short_link_redirects_to_its_destination_and_records_the_click() {
    let h = Harness::new();
    let url = "https://shop.example/sale?utm_source=newsletter&utm_medium=email&utm_campaign=black-friday&utm_content=top&utm_term=boots";
    let made = h.create_link("bf", url);
    assert_eq!(made.status, 201);
    assert_eq!(made.header("content-type"), Some("application/json"));
    let r = h.call(Request::new("GET", "/bf").with_header("Referer", "https://mail.example/inbox"));
    assert_eq!(r.status, 302);
    assert_eq!(r.header("location"), Some(url));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert!(r.body.is_empty());
    let clicks = h.clicks();
    assert_eq!(clicks.len(), 1);
    assert_eq!(clicks[0].slug, "bf");
    assert_eq!(clicks[0].at, "1970-01-01T00:00:00Z");
    assert_eq!(clicks[0].referrer, "https://mail.example/inbox");
    assert_eq!(
        clicks[0].utm,
        Utm {
            utm_source: "newsletter".into(),
            utm_medium: "email".into(),
            utm_campaign: "black-friday".into(),
            utm_content: "top".into(),
            utm_term: "boots".into(),
        }
    );
}

#[test]
fn each_visit_is_recorded_with_its_own_time_and_referrer() {
    let h = Harness::new();
    assert_eq!(h.create_link("go", "https://example.com/").status, 201);
    h.clock.advance(90);
    let r = h.call(Request::new("GET", "/go").with_header("referer", "https://a.example/"));
    assert_eq!(r.status, 302);
    h.clock.advance(30);
    assert_eq!(h.get("/go?ignored=1").status, 302);
    let clicks = h.clicks();
    assert_eq!(clicks.len(), 2);
    assert_eq!(clicks[0].at, "1970-01-01T00:01:30Z");
    assert_eq!(clicks[0].referrer, "https://a.example/");
    assert_eq!(clicks[1].at, "1970-01-01T00:02:00Z");
    assert_eq!(clicks[1].referrer, "");
    assert_eq!(clicks[1].utm, Utm::default());
}

#[test]
fn an_unknown_short_link_is_a_404_and_records_nothing() {
    let h = Harness::new();
    assert_eq!(h.get("/nope").status, 404);
    assert_eq!(h.get("/api").status, 404);
    assert_eq!(h.get("/nope/deeper").status, 404);
    assert!(h.clicks().is_empty());
}

#[test]
fn home_and_health_answer_without_a_token() {
    let h = Harness::new();
    let health = h.get("/healthz");
    assert_eq!((health.status, health.body_text().as_str()), (200, "ok\n"));
    assert_eq!(h.get("/").body_text(), "rust-links\n");
}

#[test]
fn a_wrong_method_is_a_405_with_the_allowed_methods() {
    let h = Harness::new();
    assert_eq!(h.create_link("x", "https://example.com/").status, 201);
    let post = h.call(Request::new("POST", "/x"));
    assert_eq!(post.status, 405);
    assert_eq!(post.header("allow"), Some("GET"));
    let get = h.authed("GET", "/api/links/x", "");
    assert_eq!(get.status, 405);
    assert_eq!(get.header("allow"), Some("PUT, DELETE"));
    assert_eq!(
        h.authed("DELETE", "/api/links", "").header("allow"),
        Some("GET, POST")
    );
    assert!(h.clicks().is_empty());
}

#[test]
fn the_campaign_report_api_groups_clicks_by_utm_campaign() {
    let h = Harness::new();
    assert_eq!(
        h.create_link("a", "https://x.example/?utm_campaign=launch")
            .status,
        201
    );
    assert_eq!(
        h.create_link("b", "https://y.example/?utm_source=ads&utm_campaign=launch")
            .status,
        201
    );
    assert_eq!(
        h.create_link("c", "https://x.example/?utm_campaign=retarget")
            .status,
        201
    );
    assert_eq!(h.create_link("d", "https://x.example/").status, 201);
    for path in ["/a", "/b", "/c", "/a", "/d", "/c", "/a"] {
        assert_eq!(h.get(path).status, 302);
    }
    let r = h.authed("GET", "/api/reports/campaigns", "");
    assert_eq!(r.status, 200);
    assert_eq!(
        r.body_text(),
        r#"{"campaigns":[{"utm_campaign":"launch","clicks":4},{"utm_campaign":"retarget","clicks":2},{"utm_campaign":"(none)","clicks":1}]}"#
    );
    let by_link = h.authed("GET", "/api/reports/links", "");
    assert_eq!(by_link.status, 200);
    assert_eq!(
        by_link.body_text(),
        r#"{"links":[{"slug":"a","url":"https://x.example/?utm_campaign=launch","clicks":3},{"slug":"c","url":"https://x.example/?utm_campaign=retarget","clicks":2},{"slug":"b","url":"https://y.example/?utm_source=ads&utm_campaign=launch","clicks":1},{"slug":"d","url":"https://x.example/","clicks":1}]}"#
    );
}

#[test]
fn the_api_refuses_requests_without_the_right_token() {
    let h = Harness::new();
    let none = h.call(
        Request::new("POST", "/api/links")
            .with_body(r#"{"slug":"x","url":"https://example.com/"}"#),
    );
    assert_eq!(none.status, 401);
    assert_eq!(none.header("www-authenticate"), Some("Bearer"));
    let with = |value: &str| {
        h.call(Request::new("GET", "/api/links").with_header("Authorization", value))
            .status
    };
    assert_eq!(with("Bearer wrong"), 401);
    assert_eq!(with(&format!("Bearer {TOKEN}x")), 401);
    assert_eq!(with(&format!("Basic {TOKEN}")), 401);
    assert_eq!(with(TOKEN), 401);
    let report = Request::new("GET", "/api/reports/campaigns")
        .with_header("Authorization", &format!("Bearer {TOKEN}x"));
    assert_eq!(h.call(report).status, 401);
    assert_eq!(with(&format!("Bearer {TOKEN}")), 200);
    assert_eq!(with(&format!("bearer  {TOKEN}")), 200);
    assert_eq!(h.links_body(), r#"{"links":[]}"#);
}

#[test]
fn an_empty_configured_token_locks_the_api() {
    let h = Harness::with_token("");
    let r = Request::new("GET", "/api/links").with_header("Authorization", "Bearer ");
    assert_eq!(h.call(r).status, 401);
    assert_eq!(h.get("/api/links").status, 401);
}

#[test]
fn creating_a_link_rejects_bad_input_and_taken_slugs() {
    let h = Harness::new();
    assert_eq!(h.create_link("ok", "https://example.com/").status, 201);
    let taken = h.create_link("ok", "https://example.org/");
    assert_eq!(taken.status, 409);
    assert_eq!(taken.body_text(), r#"{"error":"slug is already taken"}"#);
    assert_eq!(h.create_link("api", "https://example.org/").status, 400);
    let bad_url = h.create_link("fine", "notaurl");
    assert_eq!(bad_url.status, 400);
    assert!(bad_url.body_text().contains("url must be"));
    assert_eq!(h.authed("POST", "/api/links", "{not json").status, 400);
    assert_eq!(
        h.authed("POST", "/api/links", r#"{"slug":"x"}"#).status,
        400
    );
    assert_eq!(h.authed("POST", "/api/links", "").status, 400);
    assert_eq!(
        h.links_body(),
        r#"{"links":[{"slug":"ok","url":"https://example.com/","created_at":"1970-01-01T00:00:00Z"}]}"#
    );
}

#[test]
fn editing_a_link_through_the_api_changes_where_it_redirects_and_what_clicks_record() {
    let h = Harness::new();
    assert_eq!(
        h.create_link("bf", "https://shop.example/?utm_campaign=early")
            .status,
        201
    );
    assert_eq!(h.create_link("other", "https://other.example/").status, 201);
    assert_eq!(h.get("/bf").status, 302);
    let edited = h.authed(
        "PUT",
        "/api/links/bf",
        r#"{"url":"https://shop.example/?utm_campaign=late"}"#,
    );
    assert_eq!(edited.status, 200);
    assert_eq!(
        edited.body_text(),
        r#"{"slug":"bf","url":"https://shop.example/?utm_campaign=late","created_at":"1970-01-01T00:00:00Z"}"#
    );
    let r = h.get("/bf");
    assert_eq!(r.status, 302);
    assert_eq!(
        r.header("location"),
        Some("https://shop.example/?utm_campaign=late")
    );
    assert_eq!(
        h.get("/other").header("location"),
        Some("https://other.example/")
    );
    assert_eq!(
        h.authed("GET", "/api/reports/campaigns", "").body_text(),
        r#"{"campaigns":[{"utm_campaign":"early","clicks":1},{"utm_campaign":"late","clicks":1},{"utm_campaign":"(none)","clicks":1}]}"#
    );
}

#[test]
fn editing_rejects_a_bad_url_or_an_unknown_slug_and_changes_nothing() {
    let h = Harness::new();
    assert_eq!(h.create_link("ok", "https://example.com/").status, 201);
    let edit = |slug: &str, body: &str| h.authed("PUT", &format!("/api/links/{slug}"), body).status;
    assert_eq!(edit("ok", r#"{"url":"javascript:alert(1)"}"#), 400);
    assert_eq!(edit("missing", r#"{"url":"https://example.org/"}"#), 404);
    assert_eq!(edit("ok", "{not json"), 400);
    assert_eq!(
        h.get("/ok").header("location"),
        Some("https://example.com/")
    );
    assert_eq!(
        h.links_body(),
        r#"{"links":[{"slug":"ok","url":"https://example.com/","created_at":"1970-01-01T00:00:00Z"}]}"#
    );
}

#[test]
fn deleting_a_link_through_the_api_makes_it_a_404() {
    let h = Harness::new();
    assert_eq!(h.create_link("gone", "https://example.com/").status, 201);
    assert_eq!(h.create_link("kept", "https://example.org/").status, 201);
    assert_eq!(h.get("/gone").status, 302);
    let d = h.authed("DELETE", "/api/links/gone", "");
    assert_eq!(d.status, 204);
    assert!(d.body.is_empty());
    assert_eq!(h.get("/gone").status, 404);
    assert_eq!(h.get("/kept").status, 302);
    assert_eq!(h.authed("DELETE", "/api/links/gone", "").status, 404);
    assert_eq!(
        h.links_body(),
        r#"{"links":[{"slug":"kept","url":"https://example.org/","created_at":"1970-01-01T00:00:00Z"}]}"#
    );
    assert_eq!(h.clicks().len(), 2);
}

#[test]
fn editing_and_deleting_need_the_token() {
    let h = Harness::new();
    assert_eq!(h.create_link("safe", "https://example.com/").status, 201);
    let evil = r#"{"url":"https://evil.example/"}"#;
    let put = h.call(Request::new("PUT", "/api/links/safe").with_body(evil));
    assert_eq!(put.status, 401);
    assert_eq!(put.header("www-authenticate"), Some("Bearer"));
    let wrong = |method| {
        Request::new(method, "/api/links/safe")
            .with_header("Authorization", "Bearer wrong")
            .with_body(evil)
    };
    assert_eq!(h.call(wrong("PUT")).status, 401);
    assert_eq!(
        h.call(Request::new("DELETE", "/api/links/safe")).status,
        401
    );
    assert_eq!(h.call(wrong("DELETE")).status, 401);
    assert_eq!(
        h.get("/safe").header("location"),
        Some("https://example.com/")
    );
}

#[test]
fn reports_take_an_optional_from_and_to_date() {
    let h = Harness::new();
    assert_eq!(
        h.create_link("a", "https://x.example/?utm_campaign=launch")
            .status,
        201
    );
    assert_eq!(
        h.create_link("b", "https://x.example/?utm_campaign=promo")
            .status,
        201
    );
    assert_eq!(h.get("/a").status, 302);
    // Day 2 is 1970-01-02, day 3 is 1970-01-03.
    h.clock.advance(86_400);
    assert_eq!(h.get("/b").status, 302);
    assert_eq!(h.get("/a").status, 302);
    h.clock.advance(86_400);
    assert_eq!(h.get("/b").status, 302);
    let report = |target: &str| h.authed("GET", target, "");
    assert_eq!(
        report("/api/reports/campaigns").body_text(),
        r#"{"campaigns":[{"utm_campaign":"launch","clicks":2},{"utm_campaign":"promo","clicks":2}]}"#
    );
    let day2 = report("/api/reports/campaigns?from=1970-01-02&to=1970-01-02");
    assert_eq!(day2.status, 200);
    assert_eq!(
        day2.body_text(),
        r#"{"campaigns":[{"utm_campaign":"promo","clicks":1},{"utm_campaign":"launch","clicks":1}]}"#
    );
    assert_eq!(
        report("/api/reports/links?from=1970-01-02").body_text(),
        r#"{"links":[{"slug":"b","url":"https://x.example/?utm_campaign=promo","clicks":2},{"slug":"a","url":"https://x.example/?utm_campaign=launch","clicks":1}]}"#
    );
    assert_eq!(
        report("/api/reports/links?to=1970-01-01").body_text(),
        r#"{"links":[{"slug":"a","url":"https://x.example/?utm_campaign=launch","clicks":1},{"slug":"b","url":"https://x.example/?utm_campaign=promo","clicks":0}]}"#
    );
}

#[test]
fn a_report_with_a_bad_date_range_is_a_400() {
    let h = Harness::new();
    let bad = h.authed("GET", "/api/reports/campaigns?from=yesterday", "");
    assert_eq!(bad.status, 400);
    assert_eq!(
        bad.body_text(),
        r#"{"error":"from must be a date like 2026-12-26, not 'yesterday'"}"#
    );
    let backwards = h.authed(
        "GET",
        "/api/reports/links?from=1970-01-05&to=1970-01-01",
        "",
    );
    assert_eq!(backwards.status, 400);
    assert!(backwards.body_text().contains("after"));
    assert_eq!(
        h.authed("GET", "/api/reports/links?to=1970-13-01", "")
            .status,
        400
    );
    assert_eq!(h.get("/api/reports/links?from=yesterday").status, 401);
}

#[test]
fn a_links_file_that_isnt_utf8_is_a_500() {
    let h = Harness::new();
    let data = h.dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("links.tsv"), b"\xff\n").unwrap();
    let r = h.get("/anything");
    assert_eq!(r.status, 500);
    assert_eq!(
        r.body_text(),
        r#"{"error":"storage file is not valid UTF-8"}"#
    );
}

#[test]
fn a_click_that_cant_be_saved_still_redirects() {
    let h = Harness::new();
    assert_eq!(h.create_link("go", "https://example.com/").status, 201);
    // A folder where the clicks file should be makes every append fail.
    std::fs::create_dir_all(h.dir.path().join("data").join("clicks.tsv")).unwrap();
    let r = h.get("/go");
    assert_eq!(r.status, 302);
    assert_eq!(r.header("location"), Some("https://example.com/"));
}

#[test]
fn the_config_debug_output_hides_the_token() {
    let cfg = Config {
        data_dir: "data".into(),
        token: TOKEN.into(),
    };
    assert!(!format!("{cfg:?}").contains(TOKEN));
}
