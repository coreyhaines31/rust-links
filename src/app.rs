//! The redirector's routes: `GET /{slug}` redirects and records a click, and `/api/...`
//! needs `Authorization: Bearer <token>`.

use crate::form;
use crate::report::{clicks_by_campaign, clicks_by_link, clicks_in, DateRange};
use crate::store::{self, LinkEdit, NewLink};
use crate::time::format_rfc3339;
use serde::Serialize;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// What the server needs to run: where its files live and the token that unlocks `/api`.
/// Its `Debug` hides the token, so the token can't end up in a log line.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    pub data_dir: PathBuf,
    pub token: String,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("data_dir", &self.data_dir)
            .field("token", &"<hidden>")
            .finish()
    }
}

/// Where the app reads the time from, in whole seconds since the Unix epoch.
pub trait Clock: Send + Sync {
    fn now(&self) -> u64;
}

/// The system's wall clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }
}

/// An HTTP request as the app sees it. Header names are matched without regard to case.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    /// The path and query, such as `/api/reports/links?from=2026-12-01`.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn new(method: &str, target: &str) -> Self {
        Request {
            method: method.to_string(),
            target: target.to_string(),
            ..Request::default()
        }
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    pub fn with_body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// The value of the first header called `name`.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }

    fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or("")
    }

    fn query(&self) -> &str {
        self.target.split_once('?').map_or("", |(_, q)| q)
    }

    /// The token of an `Authorization: Bearer <token>` header.
    fn bearer(&self) -> Option<&str> {
        let value = self.header("authorization")?.trim();
        let (scheme, token) = value.split_once(' ')?;
        scheme
            .eq_ignore_ascii_case("bearer")
            .then(|| token.trim())
            .filter(|t| !t.is_empty())
    }
}

/// An HTTP response from the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn empty(status: u16) -> Self {
        Response {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn text(status: u16, body: &str) -> Self {
        Response::empty(status)
            .with_header("Content-Type", "text/plain; charset=utf-8")
            .with_body(body)
    }

    pub fn json(status: u16, value: &impl Serialize) -> Self {
        // Serializing these plain structs of strings and numbers can't fail.
        let body = serde_json::to_vec(value).unwrap_or_default();
        Response::empty(status)
            .with_header("Content-Type", "application/json")
            .with_body(body)
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    fn with_body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// The value of the first header called `name`.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }

    /// The body as text.
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[derive(Serialize)]
struct LinkList<T> {
    links: T,
}

#[derive(Serialize)]
struct CampaignReport<T> {
    campaigns: T,
}

#[derive(Serialize)]
struct ApiError<'a> {
    error: &'a str,
}

fn error_json(status: u16, message: &str) -> Response {
    Response::json(status, &ApiError { error: message })
}

const BAD_SLUG: &str =
    "slug must be 1 to 64 letters, digits, '-' or '_', and not 'api' or 'healthz'";
const BAD_URL: &str = "url must be an absolute http:// or https:// URL without spaces";

/// The routes the app answers, matched on the path alone.
enum Route<'a> {
    Home,
    Health,
    Links,
    Link(&'a str),
    LinkReport,
    CampaignReport,
    Redirect(&'a str),
}

impl<'a> Route<'a> {
    fn of(path: &'a str) -> Option<Self> {
        let route = match path {
            "/" => Route::Home,
            "/healthz" => Route::Health,
            "/api/links" => Route::Links,
            "/api/reports/links" => Route::LinkReport,
            "/api/reports/campaigns" => Route::CampaignReport,
            _ => {
                if let Some(slug) = path.strip_prefix("/api/links/") {
                    Route::Link(single_segment(slug)?)
                } else {
                    Route::Redirect(single_segment(path.strip_prefix('/')?)?)
                }
            }
        };
        Some(route)
    }

    fn allowed(&self) -> &'static [&'static str] {
        match self {
            Route::Links => &["GET", "POST"],
            Route::Link(_) => &["PUT", "DELETE"],
            _ => &["GET"],
        }
    }
}

fn single_segment(s: &str) -> Option<&str> {
    (!s.is_empty() && !s.contains('/')).then_some(s)
}

/// The redirector. One instance serves every connection; it runs one request at a time
/// against the data files so concurrent writes can't interleave.
pub struct App {
    cfg: Config,
    clock: Box<dyn Clock>,
    lock: Mutex<()>,
}

impl App {
    /// An app that reads the time from the system clock.
    pub fn new(cfg: Config) -> Self {
        App::with_clock(cfg, Box::new(SystemClock))
    }

    pub fn with_clock(cfg: Config, clock: Box<dyn Clock>) -> Self {
        App {
            cfg,
            clock,
            lock: Mutex::new(()),
        }
    }

    pub fn handle(&self, req: &Request) -> Response {
        let Some(route) = Route::of(req.path()) else {
            return Response::text(404, "not found\n");
        };
        let allowed = route.allowed();
        if !allowed.contains(&req.method.as_str()) {
            return Response::text(405, "method not allowed\n")
                .with_header("Allow", &allowed.join(", "));
        }
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        match self.respond(route, req) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("rust-links: storage error: {e}");
                if e.kind() == io::ErrorKind::InvalidData {
                    error_json(500, "storage file is not valid UTF-8")
                } else {
                    error_json(500, "storage error")
                }
            }
        }
    }

    fn respond(&self, route: Route, req: &Request) -> io::Result<Response> {
        let dir = &self.cfg.data_dir;
        let get = req.method == "GET";
        match route {
            Route::Home => Ok(Response::text(200, "rust-links\n")),
            Route::Health => Ok(Response::text(200, "ok\n")),
            Route::Redirect(slug) => self.redirect(slug, req),
            _ if !self.authorized(req) => Ok(error_json(401, "missing or wrong bearer token")
                .with_header("WWW-Authenticate", "Bearer")),
            Route::Links if get => Ok(Response::json(
                200,
                &LinkList {
                    links: store::load_links(dir)?,
                },
            )),
            Route::Links => self.create(req),
            Route::Link(slug) if req.method == "PUT" => self.edit(slug, req),
            Route::Link(slug) => match store::delete_link(dir, slug) {
                Ok(()) => Ok(Response::empty(204)),
                Err(store::Error::Io(e)) => Err(e),
                Err(_) => Ok(error_json(404, "no such link")),
            },
            Route::LinkReport => self.report(req, true),
            Route::CampaignReport => self.report(req, false),
        }
    }

    /// Clicks per link when `by_link`, otherwise per campaign, within the request's dates.
    fn report(&self, req: &Request, by_link: bool) -> io::Result<Response> {
        let dir = &self.cfg.data_dir;
        let range = match range_of(req) {
            Ok(range) => range,
            Err(e) => return Ok(error_json(400, &e.0)),
        };
        let clicks = clicks_in(store::load_clicks(dir)?, &range);
        Ok(if by_link {
            let links = store::load_links(dir)?;
            Response::json(
                200,
                &LinkList {
                    links: clicks_by_link(&links, &clicks),
                },
            )
        } else {
            Response::json(
                200,
                &CampaignReport {
                    campaigns: clicks_by_campaign(&clicks),
                },
            )
        })
    }

    /// Sends the visitor on with `302 Found` and `Cache-Control: no-store`, so browsers come
    /// back through the short link and every visit is counted. A click that can't be written
    /// still redirects: the visitor matters more than the count.
    fn redirect(&self, slug: &str, req: &Request) -> io::Result<Response> {
        let dir = &self.cfg.data_dir;
        let Some(link) = store::find_link(dir, slug)? else {
            return Ok(Response::text(404, "no such link\n"));
        };
        let referrer = req.header("referer").unwrap_or("");
        if let Err(e) = store::record_click(dir, &link, referrer, &self.now()) {
            eprintln!("rust-links: click on '{slug}' not saved: {e}");
        }
        Ok(Response::empty(302)
            .with_header("Location", &link.url)
            .with_header("Cache-Control", "no-store")
            .with_header("Referrer-Policy", "no-referrer-when-downgrade"))
    }

    fn create(&self, req: &Request) -> io::Result<Response> {
        let Ok(new) = serde_json::from_slice::<NewLink>(&req.body) else {
            return Ok(error_json(
                400,
                r#"body must be JSON like {"slug": "...", "url": "..."}"#,
            ));
        };
        Ok(
            match store::add_link(&self.cfg.data_dir, new, &self.now()) {
                Ok(link) => Response::json(201, &link),
                Err(store::Error::BadSlug) => error_json(400, BAD_SLUG),
                Err(store::Error::SlugTaken) => error_json(409, "slug is already taken"),
                Err(store::Error::Io(e)) => return Err(e),
                Err(store::Error::BadUrl | store::Error::NotFound) => error_json(400, BAD_URL),
            },
        )
    }

    fn edit(&self, slug: &str, req: &Request) -> io::Result<Response> {
        let Ok(edit) = serde_json::from_slice::<LinkEdit>(&req.body) else {
            return Ok(error_json(400, r#"body must be JSON like {"url": "..."}"#));
        };
        Ok(
            match store::update_link(&self.cfg.data_dir, slug, &edit.url) {
                Ok(link) => Response::json(200, &link),
                Err(store::Error::NotFound) => error_json(404, "no such link"),
                Err(store::Error::Io(e)) => return Err(e),
                // `update_link` keeps the slug, so of the other errors only `BadUrl` can happen.
                Err(_) => error_json(400, BAD_URL),
            },
        )
    }

    /// True when the request carries `Authorization: Bearer <token>` matching the configured
    /// token, compared in constant time. An empty configured token never matches.
    fn authorized(&self, req: &Request) -> bool {
        let want = self.cfg.token.as_bytes();
        match req.bearer() {
            Some(given) if !want.is_empty() => {
                let given = given.as_bytes();
                given.len() == want.len()
                    && given.iter().zip(want).fold(0, |acc, (a, b)| acc | (a ^ b)) == 0
            }
            _ => false,
        }
    }

    fn now(&self) -> String {
        format_rfc3339(self.clock.now())
    }
}

/// The report's `?from=YYYY-MM-DD&to=YYYY-MM-DD` range. Either one, or both, may be left out.
fn range_of(req: &Request) -> Result<DateRange, crate::report::BadDateRange> {
    let pairs = form::parse(req.query());
    DateRange::new(
        form::get(&pairs, "from").unwrap_or(""),
        form::get(&pairs, "to").unwrap_or(""),
    )
}
