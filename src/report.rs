//! Click counts per short link and per `utm_campaign`, optionally within a range of dates.

use crate::store::{Click, Link};
use crate::time::valid_date;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;

/// Clicks on one short link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkClicks {
    pub slug: String,
    pub url: String,
    pub clicks: u64,
}

/// Clicks on links whose destination carries one `utm_campaign`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CampaignClicks {
    pub utm_campaign: String,
    pub clicks: u64,
}

/// The campaign name reported for clicks whose destination has no `utm_campaign`.
pub const NO_CAMPAIGN: &str = "(none)";

/// Clicks per link, most clicked first, including links nobody has clicked yet. Ties keep the
/// order the links were created in.
pub fn clicks_by_link(links: &[Link], clicks: &[Click]) -> Vec<LinkClicks> {
    let counts: HashMap<&str, u64> = count_by(clicks, |c| c.slug.as_str()).into_iter().collect();
    let mut out: Vec<LinkClicks> = links
        .iter()
        .map(|l| LinkClicks {
            slug: l.slug.clone(),
            url: l.url.clone(),
            clicks: counts.get(l.slug.as_str()).copied().unwrap_or(0),
        })
        .collect();
    out.sort_by_key(|c| Reverse(c.clicks));
    out
}

/// Clicks per `utm_campaign`, most clicked first. Ties keep the order each campaign was first
/// clicked in.
pub fn clicks_by_campaign(clicks: &[Click]) -> Vec<CampaignClicks> {
    let mut out: Vec<CampaignClicks> = count_by(clicks, |c| match c.utm.utm_campaign.as_str() {
        "" => NO_CAMPAIGN,
        name => name,
    })
    .into_iter()
    .map(|(name, clicks)| CampaignClicks {
        utm_campaign: name.to_string(),
        clicks,
    })
    .collect();
    out.sort_by_key(|c| Reverse(c.clicks));
    out
}

/// Counts clicks per `key`, in the order each key first appears.
fn count_by<'a>(clicks: &'a [Click], key: impl Fn(&'a Click) -> &'a str) -> Vec<(&'a str, u64)> {
    let mut index: HashMap<&str, usize> = HashMap::new();
    let mut counts: Vec<(&str, u64)> = Vec::new();
    for c in clicks {
        let k = key(c);
        let i = *index.entry(k).or_insert_with(|| {
            counts.push((k, 0));
            counts.len() - 1
        });
        counts[i].1 += 1;
    }
    counts
}

/// An inclusive range of UTC dates, each `YYYY-MM-DD` or "" for no bound.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DateRange {
    pub from: String,
    pub to: String,
}

/// Why a date range was refused, with the message to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadDateRange(pub String);

impl fmt::Display for BadDateRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BadDateRange {}

impl DateRange {
    /// Checks that `from` and `to` are "" or strict `YYYY-MM-DD` dates and that `from` is not
    /// after `to`.
    pub fn new(from: &str, to: &str) -> Result<Self, BadDateRange> {
        for (name, value) in [("from", from), ("to", to)] {
            if !value.is_empty() && !valid_date(value) {
                return Err(BadDateRange(format!(
                    "{name} must be a date like 2026-12-26, not '{value}'"
                )));
            }
        }
        if !from.is_empty() && !to.is_empty() && from > to {
            return Err(BadDateRange(format!("from ({from}) is after to ({to})")));
        }
        Ok(DateRange {
            from: from.to_string(),
            to: to.to_string(),
        })
    }

    /// True when the UTC date of `at`, an RFC 3339 time, is within the range.
    pub fn contains(&self, at: &str) -> bool {
        let day = at.get(..10).unwrap_or(at);
        (self.from.is_empty() || day >= self.from.as_str())
            && (self.to.is_empty() || day <= self.to.as_str())
    }
}

/// The clicks whose UTC date is within `range`, both ends included.
pub fn clicks_in(clicks: Vec<Click>, range: &DateRange) -> Vec<Click> {
    clicks
        .into_iter()
        .filter(|c| range.contains(&c.at))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{add_link, load_clicks, record_click, NewLink};
    use crate::testdir::TestDir;
    use crate::utm::Utm;

    fn link_to(slug: &str, url: &str) -> Link {
        Link {
            slug: slug.to_string(),
            url: url.to_string(),
            created_at: "t0".to_string(),
        }
    }

    fn click_at(at: &str, slug: &str) -> Click {
        Click {
            at: at.to_string(),
            slug: slug.to_string(),
            referrer: String::new(),
            utm: Utm::default(),
        }
    }

    fn campaign(name: &str, clicks: u64) -> CampaignClicks {
        CampaignClicks {
            utm_campaign: name.to_string(),
            clicks,
        }
    }

    fn link_clicks(slug: &str, url: &str, clicks: u64) -> LinkClicks {
        LinkClicks {
            slug: slug.to_string(),
            url: url.to_string(),
            clicks,
        }
    }

    #[test]
    fn the_campaign_report_groups_clicks_by_the_destinations_utm_campaign() {
        let d = TestDir::new();
        let add = |slug: &str, url: &str| {
            let new = NewLink {
                slug: slug.to_string(),
                url: url.to_string(),
            };
            add_link(d.path(), new, "t0").unwrap()
        };
        let spring_a = add(
            "spring-a",
            "https://a.example/?utm_campaign=spring&utm_source=email",
        );
        let spring_b = add(
            "spring-b",
            "https://b.example/?utm_source=ads&utm_campaign=spring",
        );
        let fall = add("fall", "https://a.example/?utm_campaign=fall");
        let plain = add("plain", "https://a.example/");
        for (l, at) in [
            (&fall, "t1"),
            (&spring_a, "t2"),
            (&spring_b, "t3"),
            (&plain, "t4"),
            (&spring_a, "t5"),
        ] {
            record_click(d.path(), l, "", at).unwrap();
        }
        assert_eq!(
            clicks_by_campaign(&load_clicks(d.path()).unwrap()),
            [
                campaign("spring", 3),
                campaign("fall", 1),
                campaign(NO_CAMPAIGN, 1)
            ]
        );
    }

    #[test]
    fn the_link_report_counts_every_link_including_ones_with_no_clicks() {
        let links = [
            link_to("a", "https://a.example/"),
            link_to("b", "https://b.example/"),
            link_to("c", "https://c.example/"),
        ];
        let clicks = [
            click_at("t1", "c"),
            click_at("t2", "a"),
            click_at("t3", "c"),
            click_at("t4", "gone"),
        ];
        assert_eq!(
            clicks_by_link(&links, &clicks),
            [
                link_clicks("c", "https://c.example/", 2),
                link_clicks("a", "https://a.example/", 1),
                link_clicks("b", "https://b.example/", 0),
            ]
        );
    }

    #[test]
    fn ties_keep_creation_order_and_first_click_order() {
        let links = [
            link_to("z", "https://z.example/"),
            link_to("y", "https://y.example/"),
        ];
        let mut later = click_at("t2", "y");
        later.utm.utm_campaign = "later".to_string();
        let mut first = click_at("t1", "z");
        first.utm.utm_campaign = "first".to_string();
        let clicks = [first, later];
        let by_link: Vec<_> = clicks_by_link(&links, &clicks)
            .into_iter()
            .map(|l| l.slug)
            .collect();
        assert_eq!(by_link, ["z", "y"]);
        assert_eq!(
            clicks_by_campaign(&clicks),
            [campaign("first", 1), campaign("later", 1)]
        );
    }

    #[test]
    fn no_clicks_means_an_empty_campaign_report() {
        assert!(clicks_by_campaign(&[]).is_empty());
    }

    fn slugs_in(clicks: &[Click], range: DateRange) -> Vec<String> {
        clicks_in(clicks.to_vec(), &range)
            .into_iter()
            .map(|c| c.slug)
            .collect()
    }

    fn range_error(from: &str, to: &str) -> String {
        DateRange::new(from, to)
            .err()
            .map(|e| e.0)
            .unwrap_or_default()
    }

    #[test]
    fn a_date_range_keeps_clicks_on_both_end_days_and_drops_the_days_outside() {
        let clicks = [
            click_at("2026-11-30T23:59:59Z", "a"),
            click_at("2026-12-01T00:00:00Z", "b"),
            click_at("2026-12-15T12:00:00Z", "c"),
            click_at("2026-12-31T23:59:59Z", "d"),
            click_at("2027-01-01T00:00:00Z", "e"),
        ];
        let range = |from, to| DateRange::new(from, to).unwrap();
        assert_eq!(
            slugs_in(&clicks, range("2026-12-01", "2026-12-31")),
            ["b", "c", "d"]
        );
        assert_eq!(slugs_in(&clicks, range("2026-12-15", "")), ["c", "d", "e"]);
        assert_eq!(slugs_in(&clicks, range("", "2026-12-01")), ["a", "b"]);
        assert_eq!(slugs_in(&clicks, range("2026-12-15", "2026-12-15")), ["c"]);
        assert_eq!(slugs_in(&clicks, DateRange::default()).len(), 5);
    }

    #[test]
    fn a_date_range_must_be_real_yyyy_mm_dd_dates_in_order() {
        assert_eq!(range_error("2026-12-01", "2026-12-31"), "");
        assert!(range_error("2026-12-1", "").contains("from"));
        assert!(range_error("", "2026-02-30").contains("to"));
        assert!(range_error("2026-12-26T00:00:00Z", "").contains("from"));
        assert!(range_error("2026-12-31", "2026-12-01").contains("after"));
    }
}
