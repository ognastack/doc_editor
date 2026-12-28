//! What the dashboard shows, worked out from the vault index once and kept until the index
//! changes or the minute turns (its "2 hours ago" and its days move with the clock), rather
//! than on every frame.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use doc_kernel::{RecentNote, VaultIndex};

use crate::state::AppState;

/// How many recent notes the dashboard lists.
pub const RECENT_NOTES: usize = 6;
/// How many tags it shows.
pub const TAGS: usize = 14;
/// How many days its activity chart covers, today included.
pub const ACTIVITY_DAYS: usize = 14;

/// The dashboard's figures.
#[derive(Debug, Clone, PartialEq)]
pub struct DashboardData {
    pub notes: usize,
    pub words: usize,
    /// Links between notes that resolve.
    pub links: usize,
    /// The most used tags, most used first, with how many notes have each.
    pub tags: Vec<(String, usize)>,
    /// How many tags the vault has in all.
    pub tag_count: usize,
    /// The notes changed last, newest first.
    pub recent: Vec<RecentNote>,
    /// When the note changed last did, in words ("2 hours ago").
    pub last_edited_ago: Option<String>,
    /// How many notes were last changed on each of the last [`ACTIVITY_DAYS`] days, the
    /// oldest day first and today last.
    pub activity: Vec<usize>,
    /// The first day the chart covers.
    pub first_day: Option<NaiveDate>,
}

/// What the figures were worked out for: the index's generation, and the minute.
type Key = (u64, i64);

/// The figures last worked out, with what they were worked out for.
#[derive(Default)]
pub struct DashboardCache(RefCell<Option<(Key, Rc<DashboardData>)>>);

impl AppState {
    /// The dashboard's figures, worked out again only when the index changed or the minute
    /// turned since they were last.
    pub fn dashboard_data(&self) -> Rc<DashboardData> {
        let now = self.activity_now();
        let key = (self.kernel.index.generation(), now.timestamp() / 60);
        let mut cache = self.dashboard_cache.0.borrow_mut();
        if let Some((k, data)) = &*cache
            && *k == key
        {
            return data.clone();
        }
        // Days are local, or UTC under a fixed clock (tests and scenes).
        let data = Rc::new(match self.clock_override {
            Some(_) => work_out(&self.kernel.index, now, &Utc),
            None => work_out(&self.kernel.index, now, &chrono::Local),
        });
        *cache = Some((key, data.clone()));
        data
    }
}

/// The figures for `index` at `now`, counting days in time zone `tz`.
pub fn work_out<Tz: TimeZone>(index: &VaultIndex, now: DateTime<Utc>, tz: &Tz) -> DashboardData {
    let all_tags = index.all_tags();
    let recent = index.recent_notes(RECENT_NOTES);
    let now_sys = SystemTime::from(now);
    let last_edited_ago = recent
        .first()
        .and_then(|n| n.modified)
        .map(|t| relative_time(t, now_sys));
    let today = now.with_timezone(tz).date_naive();
    let first_day = today.checked_sub_days(chrono::Days::new(ACTIVITY_DAYS as u64 - 1));
    let mut activity = vec![0; ACTIVITY_DAYS];
    if let Some(first) = first_day {
        for t in index.modified_times() {
            let day = DateTime::<Utc>::from(t).with_timezone(tz).date_naive();
            let offset = (day - first).num_days();
            if (0..ACTIVITY_DAYS as i64).contains(&offset) {
                activity[offset as usize] += 1;
            }
        }
    }
    DashboardData {
        notes: index.note_count(),
        words: index.total_words(),
        links: index.link_count(),
        tag_count: all_tags.len(),
        tags: all_tags.into_iter().take(TAGS).collect(),
        recent,
        last_edited_ago,
        activity,
        first_day,
    }
}

/// How long before `now` `then` was, in words: "Just now", "5 minutes ago", "3 hours ago",
/// "Yesterday", "4 days ago", or past a month the date ("Dec 3, 2026"). A time after `now`
/// (a clock moved back) is "Just now".
pub fn relative_time(then: SystemTime, now: SystemTime) -> String {
    let ago = now.duration_since(then).unwrap_or(Duration::ZERO).as_secs();
    let plural = |n: u64, one: &str| {
        if n == 1 {
            format!("1 {one} ago")
        } else {
            format!("{n} {one}s ago")
        }
    };
    match ago {
        0..60 => "Just now".to_owned(),
        60..3_600 => plural(ago / 60, "minute"),
        3_600..86_400 => plural(ago / 3_600, "hour"),
        86_400..172_800 => "Yesterday".to_owned(),
        172_800..2_592_000 => plural(ago / 86_400, "day"),
        _ => {
            let d = DateTime::<Utc>::from(then).date_naive();
            format!("{} {}, {}", month_name(d.month()), d.day(), d.year())
        }
    }
}

/// A day as the chart's axis shows it: "Dec 15".
pub fn short_day(day: NaiveDate) -> String {
    format!("{} {}", month_name(day.month()), day.day())
}

fn month_name(month: u32) -> &'static str {
    const NAMES: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    NAMES[(month.clamp(1, 12) - 1) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::MemoryStore;
    use std::path::Path;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn times_read_in_words() {
        let now = at(1_800_000_000);
        let ago = |s: u64| relative_time(at(1_800_000_000 - s), now);
        assert_eq!(ago(0), "Just now");
        assert_eq!(ago(59), "Just now");
        assert_eq!(ago(60), "1 minute ago");
        assert_eq!(ago(5 * 60 + 30), "5 minutes ago");
        assert_eq!(ago(3_600), "1 hour ago");
        assert_eq!(ago(3 * 3_600), "3 hours ago");
        assert_eq!(ago(30 * 3_600), "Yesterday");
        assert_eq!(ago(4 * 86_400), "4 days ago");
        assert_eq!(ago(40 * 86_400), "Dec 6, 2026");
        assert_eq!(
            relative_time(at(1_800_000_100), now),
            "Just now",
            "the future"
        );
        assert_eq!(
            short_day(NaiveDate::from_ymd_opt(2026, 1, 9).unwrap()),
            "Jan 9"
        );
    }

    #[test]
    fn the_figures_count_the_vault_and_its_last_two_weeks() {
        let store = MemoryStore::with_notes(
            "Test",
            [
                ("a.md", "one two #x [[b]]"),
                ("b.md", "three #x #y"),
                ("c.md", "four [[a]] [[nowhere]]"),
                ("d.md", "five"),
            ],
        )
        .unwrap();
        let mut index = VaultIndex::build_from_store(&store).unwrap();
        // Noon on 2026-12-26 UTC.
        let now = Utc.with_ymd_and_hms(2026, 12, 26, 12, 0, 0).unwrap();
        let hours = |h: u64| Some(SystemTime::from(now) - Duration::from_secs(h * 3_600));
        index.set_note_modified(Path::new("a.md"), hours(2));
        index.set_note_modified(Path::new("b.md"), hours(3));
        index.set_note_modified(Path::new("c.md"), hours(26));
        index.set_note_modified(Path::new("d.md"), hours(24 * 20));
        let d = work_out(&index, now, &Utc);
        assert_eq!(d.notes, 4);
        assert_eq!(d.links, 2, "a→b and c→a; the missing one isn't counted");
        assert_eq!(d.tag_count, 2);
        assert_eq!(d.tags[0], ("x".to_owned(), 2));
        assert_eq!(d.recent[0].title, "a");
        assert_eq!(d.last_edited_ago.as_deref(), Some("2 hours ago"));
        assert_eq!(d.activity.len(), ACTIVITY_DAYS);
        assert_eq!(d.activity[ACTIVITY_DAYS - 1], 2, "a and b today");
        assert_eq!(d.activity[ACTIVITY_DAYS - 2], 1, "c yesterday");
        assert_eq!(
            d.activity.iter().sum::<usize>(),
            3,
            "d is older than the chart"
        );
        assert_eq!(d.first_day, NaiveDate::from_ymd_opt(2026, 12, 13));
    }

    #[test]
    fn the_figures_are_kept_until_the_index_or_the_minute_moves() {
        let mut s = AppState::with_config(
            crate::state::classic_config(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.set_fixed_clock(2026, 12, 26, 12, 0);
        let first = s.dashboard_data();
        assert!(
            Rc::ptr_eq(&first, &s.dashboard_data()),
            "the same, not again"
        );
        s.kernel.index.upsert_note("new.md".into(), "fresh words");
        let second = s.dashboard_data();
        assert!(!Rc::ptr_eq(&first, &second), "the index moved");
        assert_eq!(second.notes, first.notes + 1);
        s.set_fixed_clock(2026, 12, 26, 12, 1);
        assert!(
            !Rc::ptr_eq(&second, &s.dashboard_data()),
            "the minute turned"
        );
    }
}
