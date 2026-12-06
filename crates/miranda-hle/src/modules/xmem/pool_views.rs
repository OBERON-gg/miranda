//! What the memory line says of the largest pool section's pages and the
//! views that show them (`VICTORY_MEMORY_POOLS=1`; counts only, nothing
//! here changes what the layer does).
//!
//! Why: commit of a section comes back only when the whole section is closed,
//! and "N MB not shown by a view now" (a difference of byte counts) cannot
//! say whether any page is shown by no view at all: a page shown twice hides
//! a page shown never. These counts are per page: how many pages 0, 1 and 2
//! or more views show now (views in the books alone count as views; the
//! section's own whole-section view of ours, which only writes and reads
//! pages, is not one), the largest single view of the title's now and ever,
//! how unmaps are sized, and, over 64 equal parts of the section, how much of
//! each is committed and how much is shown.

use std::sync::atomic::{AtomicU64, Ordering};

use super::PAGE;

/// Parts the section is cut into for the compact strings.
pub(super) const BUCKETS: usize = 64;

/// The sizes unmaps are counted by, in pages: the first page of each size
/// and its name.
const SIZES: [(usize, &str); 6] = [
    (1, "1 page"),
    (2, "2-3 pages"),
    (4, "4-15 pages"),
    (16, "16-63 pages"),
    (64, "64-1023 pages (4 MB up)"),
    (1024, "1024 pages and over (64 MB up)"),
];

/// Which of [`SIZES`] a view of `pages` pages is.
pub(super) fn size_class(pages: usize) -> usize {
    SIZES
        .iter()
        .rposition(|&(from, _)| pages >= from)
        .unwrap_or(0)
}

/// How many views were unmapped (or left, made real) at each size, and their
/// bytes, since the section was made.
#[derive(Default)]
pub(super) struct UnmapSizes {
    counts: [AtomicU64; SIZES.len()],
    bytes: [AtomicU64; SIZES.len()],
}

impl UnmapSizes {
    pub(super) fn add(&self, len: usize) {
        let class = size_class(len / PAGE);
        self.counts[class].fetch_add(1, Ordering::Relaxed);
        self.bytes[class].fetch_add(len as u64, Ordering::Relaxed);
    }

    fn text(&self) -> String {
        SIZES
            .iter()
            .enumerate()
            .map(|(i, &(_, name))| {
                format!(
                    "{name} {} ({} MB)",
                    self.counts[i].load(Ordering::Relaxed),
                    self.bytes[i].load(Ordering::Relaxed) >> 20
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The largest view of the title's noted for a section, and when (seconds
/// since the first section was made).
#[derive(Default)]
pub(super) struct Biggest {
    bytes: AtomicU64,
    secs: AtomicU64,
}

impl Biggest {
    pub(super) fn note(&self, len: usize) {
        let len = len as u64;
        if len > self.bytes.load(Ordering::Relaxed) {
            self.secs.store(since_start(), Ordering::Relaxed);
            self.bytes.fetch_max(len, Ordering::Relaxed);
        }
    }
}

fn start() -> std::time::Instant {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *START.get_or_init(std::time::Instant::now)
}

/// Starts the clock of [`Biggest`]: called when a section is made.
pub(super) fn start_clock() {
    let _ = start();
}

fn since_start() -> u64 {
    start().elapsed().as_secs()
}

/// How many views show each of `pages` pages, up to 255: `short` is the page
/// of the section each page of the views noted page by page shows (one entry
/// for each view of it), `long` the first page and the pages of each longer
/// view.
pub(super) fn views_per_page(
    pages: usize,
    short: impl IntoIterator<Item = usize>,
    long: impl IntoIterator<Item = (usize, usize)>,
) -> Vec<u8> {
    let mut count = vec![0u8; pages];
    for page in short {
        if let Some(c) = count.get_mut(page) {
            *c = c.saturating_add(1);
        }
    }
    // A difference array for the long ones: a view of 100,000 pages is two writes.
    let mut edges = vec![0i32; pages + 1];
    let mut any = false;
    for (first, n) in long {
        let (from, to) = (first.min(pages), first.saturating_add(n).min(pages));
        if from < to {
            edges[from] += 1;
            edges[to] -= 1;
            any = true;
        }
    }
    if any {
        let mut running = 0i32;
        for (c, edge) in count.iter_mut().zip(&edges) {
            running += edge;
            *c = c.saturating_add(running.clamp(0, 255) as u8);
        }
    }
    count
}

/// Pages shown by no view, by one and by two or more.
pub(super) fn shown_by(count: &[u8]) -> [usize; 3] {
    let mut out = [0; 3];
    for &c in count {
        out[usize::from(c).min(2)] += 1;
    }
    out
}

/// One character for `part` of `whole` pages: `0` none, `9` all, `1`..`8`
/// for what is between (rounded up, so any page at all shows).
pub(super) fn level(part: usize, whole: usize) -> char {
    if part == 0 || whole == 0 {
        '0'
    } else if part >= whole {
        '9'
    } else {
        char::from(b'0' + ((part * 8).div_ceil(whole)).clamp(1, 8) as u8)
    }
}

/// Two strings of [`BUCKETS`] characters ([`level`]): how much of each
/// 64th of the section is committed, and how much is shown by some view.
pub(super) fn bucket_strings(count: &[u8], committed: impl Fn(usize) -> bool) -> (String, String) {
    let pages = count.len();
    let (mut c, mut v) = (String::new(), String::new());
    for b in 0..BUCKETS {
        let (from, to) = (b * pages / BUCKETS, (b + 1) * pages / BUCKETS);
        let whole = to - from;
        let done = (from..to).filter(|&p| committed(p)).count();
        let shown = count[from..to].iter().filter(|&&n| n > 0).count();
        c.push(level(done, whole));
        v.push(level(shown, whole));
    }
    (c, v)
}

/// What the line says, from the figures [`super::pool_views_line`] gathers.
pub(super) struct Facts<'a> {
    pub(super) size_mb: u64,
    pub(super) lazy: bool,
    /// Pages noted by views of up to 64 pages, and the views of more pages noted now.
    pub(super) views: [usize; 2],
    pub(super) by: [usize; 3],
    /// The longest view now, in bytes, if any is long.
    pub(super) biggest_now: Option<u64>,
    pub(super) biggest: &'a Biggest,
    pub(super) unmaps: &'a UnmapSizes,
    pub(super) committed: &'a str,
    pub(super) shown: &'a str,
}

pub(super) fn text(f: &Facts) -> String {
    let mb = |pages: usize| (pages * PAGE) >> 20;
    let ever = f.biggest.bytes.load(Ordering::Relaxed);
    format!(
        "memory pools, the largest pool section by page ({} MB{}; the section's own whole-section view of ours is not counted, views in the books alone are): {} pages are noted by views of up to 64 pages, and {} views of more pages; \
         pages shown by 0 views {} ({} MB), by 1 view {} ({} MB), by 2 or more {} ({} MB); \
         the longest view now {}, the longest ever {} MB (made at {} s); \
         views unmapped or made real, by size (count, MB): {}; \
         per 64th of the section, 0 none to 9 all, committed (the books' bits): {}; shown by some view: {}",
        f.size_mb,
        if f.lazy {
            ", committed on first touch"
        } else {
            ""
        },
        f.views[0],
        f.views[1],
        f.by[0],
        mb(f.by[0]),
        f.by[1],
        mb(f.by[1]),
        f.by[2],
        mb(f.by[2]),
        f.biggest_now
            .map_or("none over 64 pages".to_owned(), |b| format!(
                "{} MB",
                b >> 20
            )),
        ever >> 20,
        f.biggest.secs.load(Ordering::Relaxed),
        f.unmaps.text(),
        f.committed,
        f.shown,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_are_sized_into_classes() {
        let class = |pages: usize| SIZES[size_class(pages)].1;
        assert_eq!(class(1), "1 page");
        assert_eq!(class(2), "2-3 pages");
        assert_eq!(class(3), "2-3 pages");
        assert_eq!(class(4), "4-15 pages");
        assert_eq!(class(15), "4-15 pages");
        assert_eq!(class(16), "16-63 pages");
        assert_eq!(class(63), "16-63 pages");
        assert_eq!(class(64), "64-1023 pages (4 MB up)");
        assert_eq!(class(1023), "64-1023 pages (4 MB up)");
        assert_eq!(class(1024), "1024 pages and over (64 MB up)");
        assert_eq!(class(100_000), "1024 pages and over (64 MB up)");
        assert_eq!(size_class(0), 0, "nothing is counted as the smallest");
    }

    #[test]
    fn unmaps_are_counted_by_size() {
        let u = UnmapSizes::default();
        u.add(PAGE);
        u.add(PAGE);
        u.add(5 * PAGE);
        u.add(2048 * PAGE);
        let text = u.text();
        assert!(text.contains("1 page 2 (0 MB)"), "{text}");
        assert!(text.contains("4-15 pages 1 (0 MB)"), "{text}");
        assert!(
            text.contains("1024 pages and over (64 MB up) 1 (128 MB)"),
            "{text}"
        );
        assert!(text.contains("16-63 pages 0 (0 MB)"), "{text}");
    }

    #[test]
    fn pages_are_counted_by_the_views_that_show_them() {
        // 10 pages: page 3 shown by two short views, page 4 by one; a long
        // view over pages 2..6; a long one over 5..20 (cut at the end).
        let count = views_per_page(10, [3, 3, 4], [(2, 4), (5, 15)]);
        assert_eq!(count, [0, 0, 1, 3, 2, 2, 1, 1, 1, 1]);
        assert_eq!(shown_by(&count), [2, 5, 3]);
        // Nothing noted: nothing shown.
        assert_eq!(shown_by(&views_per_page(4, [], [])), [4, 0, 0]);
        // A page outside the section is none's; a long view past the end counts nothing.
        assert_eq!(views_per_page(3, [7], [(5, 2), (usize::MAX, 4)]), [0, 0, 0]);
        // Many views of one page saturate, not wrap.
        let many = views_per_page(1, std::iter::repeat_n(0, 300), []);
        assert_eq!(many, [255]);
        let longs = views_per_page(1, [], std::iter::repeat_n((0, 1), 300));
        assert_eq!(longs, [255]);
    }

    #[test]
    fn a_part_of_a_section_is_a_digit() {
        assert_eq!(level(0, 100), '0');
        assert_eq!(level(1, 100), '1', "any page at all shows");
        assert_eq!(level(50, 100), '4');
        assert_eq!(level(99, 100), '8');
        assert_eq!(level(100, 100), '9');
        assert_eq!(level(0, 0), '0');
    }

    #[test]
    fn the_section_is_cut_into_64_parts() {
        // 128 pages: the first half committed, every fourth page shown.
        let mut count = vec![0u8; 128];
        for page in (0..128).step_by(4) {
            count[page] = 1;
        }
        let (committed, shown) = bucket_strings(&count, |p| p < 64);
        assert_eq!(committed.len(), BUCKETS);
        assert_eq!(&committed[..32], "9".repeat(32));
        assert_eq!(&committed[32..], "0".repeat(32));
        // Each part has two pages; one of them shown in every other part.
        assert_eq!(shown, "40".repeat(BUCKETS / 2));
        // A section smaller than the parts: some are empty, and none panics.
        let (c, s) = bucket_strings(&[1, 0, 0], |p| p == 0);
        assert_eq!((c.len(), s.len()), (BUCKETS, BUCKETS));
        assert!(c.contains('9') && s.contains('9'));
    }

    #[test]
    fn the_line_says_it_all() {
        let biggest = Biggest::default();
        biggest.note(100 << 20);
        biggest.note(10 << 20);
        assert_eq!(
            biggest.bytes.load(Ordering::Relaxed),
            100 << 20,
            "the largest stays"
        );
        let unmaps = UnmapSizes::default();
        unmaps.add(PAGE);
        let line = text(&Facts {
            size_mb: 6236,
            lazy: true,
            views: [40, 3],
            by: [10, 20, 1_000],
            biggest_now: Some(6236 << 20),
            biggest: &biggest,
            unmaps: &unmaps,
            committed: "99",
            shown: "98",
        });
        for part in [
            "(6236 MB, committed on first touch;",
            "40 pages are noted by views of up to 64 pages, and 3 views of more pages",
            "pages shown by 0 views 10 (0 MB), by 1 view 20 (1 MB), by 2 or more 1000 (62 MB)",
            "the longest view now 6236 MB, the longest ever 100 MB (made at ",
            "1 page 1 (0 MB)",
            "committed (the books' bits): 99; shown by some view: 98",
        ] {
            assert!(line.contains(part), "{part}: {line}");
        }
    }
}
