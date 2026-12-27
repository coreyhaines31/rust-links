# rust-links

A short-link and UTM redirector with click reports, in one small Rust binary.

This is the Rust version of [blood-links](https://github.com/coreyhaines31/blood-links), with the same routes, data files, and settings. There is also a Go version, [`go-links`](https://github.com/coreyhaines31/go-links).

You create a short link such as `/bf` that points at a destination URL. Each visit to `/bf` redirects to the destination and records the time, the referrer, and the destination's UTM parameters. You can then see clicks per link and per `utm_campaign`.

Everything stays on your machine in two plain text files. There are no accounts, no hosted service, no third-party analytics, and no tracking pixels. The server makes no outbound network calls.

## Build

You need Rust 1.85 or newer ([rustup.rs](https://rustup.rs)).

```sh
git clone https://github.com/coreyhaines31/rust-links && cd rust-links
cargo test                 # unit and end-to-end tests, all on 127.0.0.1
cargo build --release      # writes target/release/rust-links
```

### Dependencies

| Crate | Why |
|---|---|
| [`serde`](https://crates.io/crates/serde) and [`serde_json`](https://crates.io/crates/serde_json) | Reading and writing the API's JSON. |
| [`signal-hook`](https://crates.io/crates/signal-hook) | Stopping cleanly on Ctrl-C or `SIGTERM`. |

The HTTP server, URL decoding, and date handling use only the standard library. `Cargo.lock` is committed, so `cargo build --locked` uses the exact versions that were tested.

## Run

```sh
export LINKS_TOKEN="$(openssl rand -hex 24)"   # required, at least 16 characters
./target/release/rust-links
# rust-links: serving http://127.0.0.1:8080 with data in data
```

| Variable | Default | Meaning |
|---|---|---|
| `LINKS_TOKEN` | none (required) | Bearer token for the `/api` routes. The server won't start without one. |
| `LINKS_DATA_DIR` | `data` | Folder for `links.tsv` and `clicks.tsv`. Created when the first link is made. |
| `LINKS_PORT` | `8080` | Port to listen on. |
| `LINKS_HOST` | `127.0.0.1` | `127.0.0.1` for this machine only, or `0.0.0.0` for every interface. |

The server speaks plain HTTP. To serve it on your own domain, put it behind a reverse proxy that terminates TLS, such as Caddy or nginx, and forward the `Referer` header. Ctrl-C or `SIGTERM` stops it after open requests finish; a second signal stops it at once.

It exits with `0` after a clean stop, `1` when it can't listen (for example, the port is taken), and `2` for a missing or bad setting, with the reason on stderr:

```sh
./target/release/rust-links; echo $?
# rust-links: set LINKS_TOKEN to a secret of at least 16 characters
# 2
```

## Use

Create a link. The destination carries the UTM parameters, so every click on the short link is credited to that campaign.

```sh
curl -H "Authorization: Bearer $LINKS_TOKEN" \
  -d '{"slug":"bf","url":"https://shop.example/?utm_source=newsletter&utm_medium=email&utm_campaign=black-friday"}' \
  http://127.0.0.1:8080/api/links
# {"slug":"bf","url":"https://shop.example/?utm_source=newsletter&utm_medium=email&utm_campaign=black-friday","created_at":"2026-12-27T18:00:00Z"}
```

Share `https://your.domain/bf`. A visit gets `302 Found` with `Cache-Control: no-store`, so browsers come back through the short link and each visit is counted.

```sh
curl -i http://127.0.0.1:8080/bf
# HTTP/1.1 302 Found
# Location: https://shop.example/?utm_source=newsletter&utm_medium=email&utm_campaign=black-friday
# Cache-Control: no-store
```

See the numbers:

```sh
curl -H "Authorization: Bearer $LINKS_TOKEN" http://127.0.0.1:8080/api/reports/campaigns
# {"campaigns":[{"utm_campaign":"black-friday","clicks":3},{"utm_campaign":"(none)","clicks":1}]}

curl -H "Authorization: Bearer $LINKS_TOKEN" http://127.0.0.1:8080/api/reports/links
# {"links":[{"slug":"bf","url":"https://shop.example/?utm_...","clicks":2}, ...]}
```

Add `from` and `to` to count only the clicks between two UTC dates, both days included. Either one can be left out.

```sh
curl -H "Authorization: Bearer $LINKS_TOKEN" \
  "http://127.0.0.1:8080/api/reports/campaigns?from=2026-11-27&to=2026-11-30"
```

Point a link somewhere else, or delete it:

```sh
curl -X PUT -H "Authorization: Bearer $LINKS_TOKEN" \
  -d '{"url":"https://shop.example/?utm_source=newsletter&utm_medium=email&utm_campaign=cyber-monday"}' \
  http://127.0.0.1:8080/api/links/bf

curl -X DELETE -H "Authorization: Bearer $LINKS_TOKEN" http://127.0.0.1:8080/api/links/bf
```

### Routes

| Route | Auth | What it does |
|---|---|---|
| `GET /{slug}` | no | Redirects to the destination and records a click. `404` for an unknown slug. |
| `GET /healthz` | no | Answers `ok`. |
| `POST /api/links` | yes | Body `{"slug": "...", "url": "..."}`. `201` with the link, `400` for a bad slug, URL, or body, `409` when the slug is taken. |
| `GET /api/links` | yes | Lists every link. |
| `PUT /api/links/{slug}` | yes | Body `{"url": "..."}`. Changes the destination and keeps the slug and `created_at`. `200` with the link, `400` for a bad URL or body, `404` for an unknown slug. |
| `DELETE /api/links/{slug}` | yes | Deletes the link, so `/{slug}` answers `404`. `204`, or `404` for an unknown slug. |
| `GET /api/reports/links` | yes | Clicks per short link, most clicked first, including links with no clicks. Optional `?from=YYYY-MM-DD&to=YYYY-MM-DD`. |
| `GET /api/reports/campaigns` | yes | Clicks per `utm_campaign`, most clicked first. Clicks without one are under `(none)`. Optional `?from=YYYY-MM-DD&to=YYYY-MM-DD`. |

A request to `/api` without `Authorization: Bearer <LINKS_TOKEN>` gets `401` with `WWW-Authenticate: Bearer`. Errors from the API are JSON, such as `{"error":"slug is already taken"}`. A known path with the wrong method gets `405` with an `Allow` header.

A `from` or `to` that isn't a real `YYYY-MM-DD` date, or a `from` after `to`, is a `400`.

A slug is 1 to 64 letters, digits, `-` or `_`; `api` and `healthz` are reserved. A destination is an absolute `http://` or `https://` URL of printable ASCII, up to 2,048 bytes (percent-encode anything else).

## Data

Both files are tab-separated, one record per line, so you can read them with `cut`, `awk`, a spreadsheet, or DuckDB. `clicks.tsv` is only ever appended to. `links.tsv` gets a line appended for each new link and is rewritten in one atomic replace when a link is edited or deleted.

- `links.tsv`: `slug`, `url`, `created_at`
- `clicks.tsv`: `at`, `slug`, `referrer`, `utm_source`, `utm_medium`, `utm_campaign`, `utm_content`, `utm_term`

The files have the same format as blood-links, so either version can serve the other's data folder.

Times are RFC 3339 in UTC, to the second. A click stores the UTM parameters of the destination at the moment of the click, so editing a link doesn't move its earlier clicks to the new campaign. Deleting a link keeps its clicks: they still count in the campaign report, and they count toward a new link that later reuses the slug. Referrers are cut to 1,024 bytes, and tabs or line breaks in any value become spaces. A click records no IP address, user agent, or cookie.

## Not in v1

- Counting unique visitors and serving TLS directly are out of scope.
- Each request reads the link file from disk, and requests touch the files one at a time, which is fine for hundreds of links and a modest click rate.
- The server answers one request per connection (`Connection: close`) and doesn't accept chunked request bodies. Request heads are limited to 16 KiB and bodies to 64 KiB.
- Only one server process should use a data folder at a time.

## License

MIT. See [LICENSE](LICENSE).

## Related

This redirector records clicks and campaign parameters. For fuller marketing attribution, see [Headstream](https://headstream.app).

## Other Rust primitives

Other small open-source tools in the same set of Rust primitives:

- [rust-analytics](https://github.com/coreyhaines31/rust-analytics): a small self-hosted collector for pageviews and custom events
- [rust-seo-crawler](https://github.com/coreyhaines31/rust-seo-crawler): crawls a site and reports SEO problems
- [rust-forms](https://github.com/coreyhaines31/rust-forms): a single-binary endpoint that stores HTML form submissions
- [rust-email-verifier](https://github.com/coreyhaines31/rust-email-verifier): checks whether an email address can receive mail
- [rust-sitemap](https://github.com/coreyhaines31/rust-sitemap): checks sitemaps and robots.txt, and generates sitemaps
- [rust-structured-data](https://github.com/coreyhaines31/rust-structured-data): checks a page's JSON-LD structured data
- [rust-og-image](https://github.com/coreyhaines31/rust-og-image): writes 1200x630 Open Graph PNG images
- [rust-link-preview](https://github.com/coreyhaines31/rust-link-preview): reads a page's title, description, and Open Graph and Twitter tags
- [rust-uptime](https://github.com/coreyhaines31/rust-uptime): checks a site's status, response time, and TLS certificate expiry
- [rust-webhooks](https://github.com/coreyhaines31/rust-webhooks): stores incoming webhooks and forwards them with retries
- [rust-invoice](https://github.com/coreyhaines31/rust-invoice): renders an invoice PDF from JSON
- [rust-email-auth](https://github.com/coreyhaines31/rust-email-auth): checks a domain's SPF, DMARC, and DKIM records
- [rust-llms-txt](https://github.com/coreyhaines31/rust-llms-txt): checks that a site's llms.txt exists and has the usual shape
