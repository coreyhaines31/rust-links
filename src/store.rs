//! Links and clicks kept in two tab-separated files in one data folder.

use crate::utm::{utm_of, Utm};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// A short link: `/{slug}` redirects to `url`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    pub slug: String,
    pub url: String,
    pub created_at: String,
}

/// One recorded visit to a short link, with the UTM parameters of the destination it went to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Click {
    pub at: String,
    pub slug: String,
    pub referrer: String,
    pub utm: Utm,
}

/// A link to create: the JSON body of `POST /api/links`.
#[derive(Debug, Clone, Deserialize)]
pub struct NewLink {
    pub slug: String,
    pub url: String,
}

/// A new destination for an existing link: the JSON body of `PUT /api/links/{slug}`.
#[derive(Debug, Clone, Deserialize)]
pub struct LinkEdit {
    pub url: String,
}

/// Why a store operation failed.
#[derive(Debug)]
pub enum Error {
    BadSlug,
    BadUrl,
    SlugTaken,
    NotFound,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadSlug => f.write_str("bad slug"),
            Error::BadUrl => f.write_str("bad url"),
            Error::SlugTaken => f.write_str("slug is already taken"),
            Error::NotFound => f.write_str("no such link"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

/// Longest slug, destination URL, and referrer the store keeps, in bytes.
pub const MAX_SLUG_LEN: usize = 64;
pub const MAX_URL_LEN: usize = 2048;
pub const MAX_REFERRER_LEN: usize = 1024;

/// Slugs that can't be used because the server answers those paths itself.
const RESERVED_SLUGS: [&str; 2] = ["api", "healthz"];

/// The file that holds links, one tab-separated `slug, url, created_at` line each.
pub fn links_file(dir: &Path) -> PathBuf {
    dir.join("links.tsv")
}

/// The append-only file that holds clicks, one tab-separated line each.
pub fn clicks_file(dir: &Path) -> PathBuf {
    dir.join("clicks.tsv")
}

/// A slug is 1 to 64 ASCII letters, digits, `-` or `_`, and not a reserved path.
pub fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= MAX_SLUG_LEN
        && slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !RESERVED_SLUGS.contains(&slug)
}

/// A destination is an absolute `http://` or `https://` URL of printable ASCII, so it is safe
/// to send back in a `Location` header and to store on one line.
pub fn valid_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    match rest {
        Some(rest) => {
            !rest.is_empty() && url.len() <= MAX_URL_LEN && url.bytes().all(|b| b > b' ' && b < 127)
        }
        None => false,
    }
}

/// Every link in `dir`, oldest first. A missing file means no links yet.
pub fn load_links(dir: &Path) -> io::Result<Vec<Link>> {
    Ok(read_lines(&links_file(dir))?
        .iter()
        .filter_map(|line| match line.split('\t').collect::<Vec<_>>()[..] {
            [slug, url, created_at] => Some(Link {
                slug: slug.to_string(),
                url: url.to_string(),
                created_at: created_at.to_string(),
            }),
            _ => None,
        })
        .collect())
}

/// The link for `slug`, if there is one.
pub fn find_link(dir: &Path, slug: &str) -> io::Result<Option<Link>> {
    Ok(load_links(dir)?.into_iter().find(|l| l.slug == slug))
}

/// Checks and stores a new link created at `now`, creating `dir` when it is missing.
pub fn add_link(dir: &Path, new: NewLink, now: &str) -> Result<Link, Error> {
    if !valid_slug(&new.slug) {
        return Err(Error::BadSlug);
    }
    if !valid_url(&new.url) {
        return Err(Error::BadUrl);
    }
    if find_link(dir, &new.slug)?.is_some() {
        return Err(Error::SlugTaken);
    }
    fs::create_dir_all(dir)?;
    append_line(
        &links_file(dir),
        &format!("{}\t{}\t{}\n", new.slug, new.url, now),
    )?;
    Ok(Link {
        slug: new.slug,
        url: new.url,
        created_at: now.to_string(),
    })
}

/// Points the link for `slug` at `url`, keeping its slug and creation time. Clicks already
/// recorded keep the UTM parameters of the old destination.
pub fn update_link(dir: &Path, slug: &str, url: &str) -> Result<Link, Error> {
    if !valid_url(url) {
        return Err(Error::BadUrl);
    }
    let mut links = load_links(dir)?;
    let mut found = None;
    for link in links.iter_mut().filter(|l| l.slug == slug) {
        link.url = url.to_string();
        found = Some(link.clone());
    }
    let link = found.ok_or(Error::NotFound)?;
    save_links(dir, &links)?;
    Ok(link)
}

/// Removes the link for `slug`, so `/{slug}` answers `404`. Its clicks stay in `clicks.tsv`.
pub fn delete_link(dir: &Path, slug: &str) -> Result<(), Error> {
    let links = load_links(dir)?;
    let kept: Vec<Link> = links.iter().filter(|l| l.slug != slug).cloned().collect();
    if kept.len() == links.len() {
        return Err(Error::NotFound);
    }
    save_links(dir, &kept)?;
    Ok(())
}

/// Replaces `links.tsv` with `links` in one atomic rename, so a reader never sees half a file.
fn save_links(dir: &Path, links: &[Link]) -> io::Result<()> {
    let mut text = String::new();
    for l in links {
        text.push_str(&format!("{}\t{}\t{}\n", l.slug, l.url, l.created_at));
    }
    let path = links_file(dir);
    let tmp = dir.join(format!("links.tsv.tmp-{}", std::process::id()));
    let mut file = fs::File::create(&tmp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, &path)
}

/// Appends one click on `link` at `now`, taking the UTM parameters from its destination.
pub fn record_click(dir: &Path, link: &Link, referrer: &str, now: &str) -> io::Result<Click> {
    let u = utm_of(&link.url);
    let click = Click {
        at: now.to_string(),
        slug: link.slug.clone(),
        referrer: clean_field(referrer, MAX_REFERRER_LEN),
        utm: Utm {
            utm_source: clean_field(&u.utm_source, MAX_URL_LEN),
            utm_medium: clean_field(&u.utm_medium, MAX_URL_LEN),
            utm_campaign: clean_field(&u.utm_campaign, MAX_URL_LEN),
            utm_content: clean_field(&u.utm_content, MAX_URL_LEN),
            utm_term: clean_field(&u.utm_term, MAX_URL_LEN),
        },
    };
    fs::create_dir_all(dir)?;
    let t = &click.utm;
    append_line(
        &clicks_file(dir),
        &format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            click.at,
            click.slug,
            click.referrer,
            t.utm_source,
            t.utm_medium,
            t.utm_campaign,
            t.utm_content,
            t.utm_term
        ),
    )?;
    Ok(click)
}

/// Every click in `dir`, oldest first. Lines that are cut short are skipped.
pub fn load_clicks(dir: &Path) -> io::Result<Vec<Click>> {
    Ok(read_lines(&clicks_file(dir))?
        .iter()
        .filter_map(|line| match line.split('\t').collect::<Vec<_>>()[..] {
            [at, slug, referrer, source, medium, campaign, content, term] => Some(Click {
                at: at.to_string(),
                slug: slug.to_string(),
                referrer: referrer.to_string(),
                utm: Utm {
                    utm_source: source.to_string(),
                    utm_medium: medium.to_string(),
                    utm_campaign: campaign.to_string(),
                    utm_content: content.to_string(),
                    utm_term: term.to_string(),
                },
            }),
            _ => None,
        })
        .collect())
}

/// The non-empty lines of `path`. A missing file has none; a file that isn't UTF-8 is an
/// `InvalidData` error.
fn read_lines(path: &Path) -> io::Result<Vec<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn append_line(path: &Path, line: &str) -> io::Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// Replaces tabs, line breaks, and other control characters with spaces, and cuts `s` to at
/// most `max` bytes on a character boundary, so it fits in one field of one line.
fn clean_field(s: &str, max: usize) -> String {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end]
        .chars()
        .map(|c| if c < ' ' || c == '\u{7f}' { ' ' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    fn new_link(slug: &str, url: &str) -> NewLink {
        NewLink {
            slug: slug.to_string(),
            url: url.to_string(),
        }
    }

    fn link(slug: &str, url: &str, created_at: &str) -> Link {
        Link {
            slug: slug.to_string(),
            url: url.to_string(),
            created_at: created_at.to_string(),
        }
    }

    fn slugs(dir: &Path) -> Vec<String> {
        load_links(dir)
            .unwrap()
            .into_iter()
            .map(|l| l.slug)
            .collect()
    }

    #[test]
    fn slugs_must_be_short_url_safe_and_not_reserved() {
        assert!(valid_slug("spring-sale_2"));
        assert!(!valid_slug(""));
        assert!(!valid_slug("has space"));
        assert!(!valid_slug("a/b"));
        assert!(!valid_slug("api"));
        assert!(!valid_slug("healthz"));
        assert!(!valid_slug("café"));
        assert!(!valid_slug(&"a".repeat(65)));
        assert!(valid_slug(&"a".repeat(64)));
    }

    #[test]
    fn destinations_must_be_absolute_http_urls_without_spaces_or_control_bytes() {
        assert!(valid_url("https://example.com/a?utm_source=x"));
        assert!(valid_url("http://example.com"));
        assert!(!valid_url("https://"));
        assert!(!valid_url("ftp://example.com"));
        assert!(!valid_url("javascript:alert(1)"));
        assert!(!valid_url("https://example.com/a b"));
        assert!(!valid_url("https://example.com/\r\nSet-Cookie: x=1"));
        assert!(!valid_url("https://example.com/caf\u{e9}"));
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN));
        assert!(!valid_url(&long));
        assert!(valid_url(&long[..MAX_URL_LEN]));
    }

    #[test]
    fn a_created_link_can_be_found_again_and_its_slug_cant_be_reused() {
        let d = TestDir::new();
        let made = add_link(
            d.path(),
            new_link("launch", "https://example.com/?utm_campaign=launch"),
            "2026-12-26T00:00:00Z",
        )
        .unwrap();
        assert_eq!(find_link(d.path(), "launch").unwrap(), Some(made));
        assert_eq!(find_link(d.path(), "other").unwrap(), None);
        let err = |slug, url| add_link(d.path(), new_link(slug, url), "t").unwrap_err();
        assert!(matches!(
            err("launch", "https://example.org/"),
            Error::SlugTaken
        ));
        assert!(matches!(err("x y", "https://example.org/"), Error::BadSlug));
        assert!(matches!(err("xy", "example.org"), Error::BadUrl));
        assert_eq!(load_links(d.path()).unwrap().len(), 1);
    }

    #[test]
    fn a_click_keeps_its_time_referrer_and_the_destinations_utm_parameters() {
        let d = TestDir::new();
        let l = add_link(d.path(), new_link("promo", "https://shop.example/?utm_source=twitter&utm_medium=social&utm_campaign=bfcm&utm_content=thread&utm_term=boots#top"), "t0").unwrap();
        record_click(d.path(), &l, "https://t.co/abc", "2026-12-26T10:00:00Z").unwrap();
        let clicks = load_clicks(d.path()).unwrap();
        assert_eq!(
            clicks,
            vec![Click {
                at: "2026-12-26T10:00:00Z".to_string(),
                slug: "promo".to_string(),
                referrer: "https://t.co/abc".to_string(),
                utm: Utm {
                    utm_source: "twitter".to_string(),
                    utm_medium: "social".to_string(),
                    utm_campaign: "bfcm".to_string(),
                    utm_content: "thread".to_string(),
                    utm_term: "boots".to_string(),
                },
            }]
        );
    }

    #[test]
    fn tabs_and_line_breaks_in_a_referrer_or_utm_value_cant_split_a_stored_click() {
        let d = TestDir::new();
        let l = add_link(
            d.path(),
            new_link("evil", "https://example.com/?utm_campaign=a%09b%0Ac"),
            "t0",
        )
        .unwrap();
        record_click(d.path(), &l, "https://x.example/\tfake\nline", "t1").unwrap();
        record_click(d.path(), &l, "", "t2").unwrap();
        let clicks = load_clicks(d.path()).unwrap();
        assert_eq!(clicks.len(), 2);
        assert_eq!(clicks[0].referrer, "https://x.example/ fake line");
        assert_eq!(clicks[0].utm.utm_campaign, "a b c");
        assert_eq!(clicks[1].referrer, "");
        assert_eq!(clicks[1].at, "t2");
    }

    #[test]
    fn a_long_referrer_is_cut_on_a_character_boundary() {
        let d = TestDir::new();
        let l = add_link(d.path(), new_link("r", "https://example.com/"), "t0").unwrap();
        // 1,023 ASCII bytes and then a two-byte character that would end past 1,024.
        let referrer = format!("{}é tail", "a".repeat(MAX_REFERRER_LEN - 1));
        let c = record_click(d.path(), &l, &referrer, "t1").unwrap();
        assert_eq!(c.referrer, "a".repeat(MAX_REFERRER_LEN - 1));
        assert_eq!(load_clicks(d.path()).unwrap()[0].referrer, c.referrer);
    }

    #[test]
    fn editing_a_link_changes_only_its_destination_and_keeps_the_others_in_order() {
        let d = TestDir::new();
        add_link(d.path(), new_link("a", "https://a.example/"), "t1").unwrap();
        add_link(
            d.path(),
            new_link("b", "https://b.example/?utm_campaign=old"),
            "t2",
        )
        .unwrap();
        add_link(d.path(), new_link("c", "https://c.example/"), "t3").unwrap();
        let edited = update_link(d.path(), "b", "https://b.example/?utm_campaign=new").unwrap();
        assert_eq!(
            edited,
            link("b", "https://b.example/?utm_campaign=new", "t2")
        );
        assert_eq!(
            load_links(d.path()).unwrap(),
            vec![
                link("a", "https://a.example/", "t1"),
                link("b", "https://b.example/?utm_campaign=new", "t2"),
                link("c", "https://c.example/", "t3"),
            ]
        );
        assert!(matches!(
            update_link(d.path(), "nope", "https://x.example/"),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            update_link(d.path(), "a", "not a url"),
            Err(Error::BadUrl)
        ));
        assert_eq!(
            find_link(d.path(), "a").unwrap(),
            Some(link("a", "https://a.example/", "t1"))
        );
    }

    #[test]
    fn a_click_after_an_edit_carries_the_new_destinations_utm_parameters() {
        let d = TestDir::new();
        let old = add_link(
            d.path(),
            new_link("go", "https://x.example/?utm_campaign=spring"),
            "t0",
        )
        .unwrap();
        record_click(d.path(), &old, "", "t1").unwrap();
        let new = update_link(d.path(), "go", "https://x.example/?utm_campaign=summer").unwrap();
        record_click(d.path(), &new, "", "t2").unwrap();
        let clicks = load_clicks(d.path()).unwrap();
        assert_eq!(clicks[0].utm.utm_campaign, "spring");
        assert_eq!(clicks[1].utm.utm_campaign, "summer");
    }

    #[test]
    fn deleting_a_link_removes_only_that_link_and_keeps_its_clicks() {
        let d = TestDir::new();
        add_link(d.path(), new_link("a", "https://a.example/"), "t1").unwrap();
        let b = add_link(d.path(), new_link("b", "https://b.example/"), "t2").unwrap();
        add_link(d.path(), new_link("c", "https://c.example/"), "t3").unwrap();
        record_click(d.path(), &b, "", "t4").unwrap();
        delete_link(d.path(), "b").unwrap();
        assert_eq!(find_link(d.path(), "b").unwrap(), None);
        assert_eq!(slugs(d.path()), ["a", "c"]);
        assert_eq!(load_clicks(d.path()).unwrap().len(), 1);
        assert!(matches!(delete_link(d.path(), "b"), Err(Error::NotFound)));
        // The slug is free again once its link is gone.
        add_link(d.path(), new_link("b", "https://b2.example/"), "t5").unwrap();
        assert_eq!(slugs(d.path()), ["a", "c", "b"]);
    }

    #[test]
    fn an_empty_data_folder_has_no_links_and_no_clicks() {
        let d = TestDir::new();
        let nowhere = d.path().join("nowhere");
        assert!(load_links(&nowhere).unwrap().is_empty());
        assert!(load_clicks(&nowhere).unwrap().is_empty());
        assert!(matches!(delete_link(&nowhere, "x"), Err(Error::NotFound)));
        assert!(!nowhere.exists());
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let d = TestDir::new();
        fs::write(
            links_file(d.path()),
            "ok\thttps://a.example/\tt1\n\nbroken line\nx\ty\tz\textra\n",
        )
        .unwrap();
        fs::write(clicks_file(d.path()), "t1\tok\t\t\t\t\t\t\ncut\tshort\n").unwrap();
        assert_eq!(slugs(d.path()), ["ok"]);
        assert_eq!(load_clicks(d.path()).unwrap().len(), 1);
    }

    #[test]
    fn a_links_file_that_isnt_utf8_is_an_invalid_data_error() {
        let d = TestDir::new();
        fs::write(links_file(d.path()), b"\xff\xfe\n").unwrap();
        let err = load_links(d.path()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
