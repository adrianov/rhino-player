// Per-`.vob` segment lengths from `VTS_xx_0.IFO` PGC cell playback times.

use std::path::{Path, PathBuf};

#[path = "title_pgc.rs"]
mod title_pgc;
#[path = "title_vob_sector_durs.rs"]
mod title_vob_sector_durs;

use title_pgc::{TitleCell, title_cells};

/// Whole-title PGC playback length for one VTS title track (`TTN`, 1-based).
#[must_use]
pub fn title_ttn_playback_sec(ifo_path: &Path, ttn: usize) -> Option<f64> {
    title_pgc::title_ttn_playback_sec(ifo_path, ttn)
}

/// Minimum IFO segment length to treat a `.vob` as the title entry (skips 1 s menu stubs).
pub const MIN_SUBSTANTIAL_SEC: f64 = 5.0;

/// Whole-title seconds from IFO for one title set (`VTS_xx_*` only).
#[must_use]
pub fn title_set_playback_sec(chapter_vob: &Path) -> Option<f64> {
    let cells = title_cells(chapter_vob)?;
    let total: f64 = cells.iter().map(|c| c.dur_sec).sum();
    (total > 0.0).then_some(total)
}

/// Per on-disk chapter `.vob` durations for the disc feature queue (`timeline_chapter_paths`).
pub fn title_vob_durations(chapter_vob: &Path) -> Option<Vec<f64>> {
    first_block_probe(chapter_vob).map(|probe| probe.durs)
}

/// Layout evidence for the feature queue's opening block: per-`.vob` durations plus whether the
/// leading content is a menu / preamble block rather than the film's first chunk. Consumers:
/// `movie_entry_global_sec` — a fresh disc open may skip a preamble but must never skip the
/// opening chunk of a normally split film.
pub(super) struct FirstBlockProbe {
    /// Per on-disk `.vob` durations for the whole feature queue.
    pub(super) durs: Vec<f64>,
    /// First `.vob` holds whole cells only and is far smaller than the later film chunks.
    pub(super) preamble_block: bool,
    /// First PGC cell is a duration outlier vs the rest (menu loop vs chapter pacing).
    pub(super) first_cell_outlier: bool,
}

/// Durations for the whole feature queue plus preamble evidence from the first title-set block.
pub(super) fn first_block_probe(chapter_vob: &Path) -> Option<FirstBlockProbe> {
    let paths = crate::dvd_entity::timeline_chapter_paths(chapter_vob)?;
    let mut probe = FirstBlockProbe {
        durs: Vec::with_capacity(paths.len()),
        preamble_block: false,
        first_cell_outlier: false,
    };
    let mut i = 0;
    while i < paths.len() {
        let end = title_block_end(&paths, i)?;
        append_block(&paths[i..end], i == 0, &mut probe)?;
        i = end;
    }
    Some(probe)
}

/// Sector-mapped durations of one title-set block appended to the queue, with preamble evidence
/// captured when the block opens the queue.
fn append_block(block: &[PathBuf], first: bool, probe: &mut FirstBlockProbe) -> Option<()> {
    let cells = title_cells(&block[0])?;
    let block_durs = title_vob_sector_durs::map_cells_by_sector(&cells, block)?;
    if block_durs.len() != block.len() {
        return None;
    }
    if first {
        note_first_block(probe, &cells, block);
    }
    probe.durs.extend(block_durs);
    Some(())
}

/// End of the run of same-title-set `.vob` files starting at [start] (at least `start + 1`).
fn title_block_end(paths: &[PathBuf], start: usize) -> Option<usize> {
    let tid = crate::dvd_entity::vob_title_id(&paths[start])?;
    let mut end = start + 1;
    while end < paths.len() && crate::dvd_entity::vob_title_id(&paths[end]) == Some(tid) {
        end += 1;
    }
    Some(end)
}

/// Preamble evidence comes from the queue's first block only.
fn note_first_block(probe: &mut FirstBlockProbe, cells: &[TitleCell], block: &[PathBuf]) {
    probe.preamble_block = title_vob_sector_durs::first_segment_is_preamble_block(cells, block);
    probe.first_cell_outlier = cell_outlier_opener(cells);
}

/// Menu loops run several times longer than a normal chapter cell: true when the opening cell is
/// at least twice the median of the remaining cells. Uniform pacing (a film's chapter cells)
/// stays false, so `first_mark_share` cannot skip the opening chapter.
fn cell_outlier_opener(cells: &[TitleCell]) -> bool {
    if cells.len() < 2 {
        return false;
    }
    let mut rest: Vec<f64> = cells[1..].iter().map(|c| c.dur_sec).collect();
    rest.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = median_of_sorted(&rest);
    median > 0.0 && cells[0].dur_sec >= 2.0 * median
}

/// Median of an already-sorted non-empty slice.
fn median_of_sorted(sorted: &[f64]) -> f64 {
    match sorted.len() % 2 {
        1 => sorted[sorted.len() / 2],
        _ => (sorted[sorted.len() / 2 - 1] + sorted[sorted.len() / 2]) / 2.0,
    }
}

/// Whole-title seconds from IFO cell playback times (sum of all cells in the main PGC).
#[must_use]
pub fn title_playback_sec(chapter_vob: &Path) -> Option<f64> {
    let total: f64 = title_vob_durations(chapter_vob)?.into_iter().sum();
    (total > 0.0).then_some(total)
}

/// First chapter file with meaningful IFO content (skips short stubs on `VTS_xx_1.VOB`).
#[must_use]
pub fn first_substantial_vob(chapter_vob: &Path) -> Option<PathBuf> {
    let paths = crate::dvd_entity::title_chapter_paths(chapter_vob)?;
    let durs = title_vob_durations(chapter_vob)?;
    pick_substantial_chapter(&paths, &durs)
}

/// First chapter path: the on-disk-substantial opener unless a later one has real IFO length.
fn pick_substantial_chapter(paths: &[PathBuf], durs: &[f64]) -> Option<PathBuf> {
    substantial_opener(paths, durs)
        .or_else(|| first_over_min_duration(paths, durs))
        .or_else(|| paths.first().cloned())
}

/// Opener when its IFO segment is a stub but the file itself carries real content.
fn substantial_opener(paths: &[PathBuf], durs: &[f64]) -> Option<PathBuf> {
    let first = paths.first()?;
    (durs.first().copied().unwrap_or(0.0) <= MIN_SUBSTANTIAL_SEC
        && crate::dvd_entity::chapter_vob_substantial_on_disk(first))
    .then(|| first.clone())
}

fn first_over_min_duration(paths: &[PathBuf], durs: &[f64]) -> Option<PathBuf> {
    paths
        .iter()
        .zip(durs.iter())
        .find(|(_, d)| **d > MIN_SUBSTANTIAL_SEC)
        .map(|(p, _)| p.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn fritt_ifo_vob_durations_when_mounted() {
        let vob = Path::new("/Volumes/SanDisk/Torrents/Fritt.vilt.2006.DVD9/VIDEO_TS/VTS_01_1.VOB");
        if !vob.is_file() {
            return;
        }
        let paths = crate::dvd_entity::timeline_chapter_paths(vob).expect("paths");
        let durs = title_vob_durations(vob).expect("ifo durs");
        assert_eq!(durs.len(), paths.len());
        assert_fritt_totals(&durs);
        assert_bar_matches_ifo_total(vob, durs.iter().sum());
        assert_first_substantial(vob);
    }

    fn assert_fritt_totals(durs: &[f64]) {
        let total: f64 = durs.iter().sum();
        assert!(
            (total - 5842.0).abs() < 5.0,
            "IFO title length should be ~97 min, got {total:.1}s"
        );
        assert!(
            durs[0] > 1050.0 && durs[0] < 1080.0,
            "VTS_01_1 sector split should be ~1062s, got {:.1}s",
            durs[0]
        );
    }

    fn assert_bar_matches_ifo_total(vob: &Path, total: f64) {
        let tl = crate::dvd_vob_timeline::DvdVobTimeline::from_title_vobs_with(
            vob,
            &std::collections::HashMap::new(),
            0.0,
            crate::dvd_entity::TimelineBuildOpts::CACHE_ONLY,
        )
        .expect("timeline");
        assert!(
            (tl.total_sec - total).abs() < 1.0,
            "bar total should match IFO sector sum, got {:.1}s vs {total:.1}s",
            tl.total_sec
        );
    }

    fn assert_first_substantial(vob: &Path) {
        let first = first_substantial_vob(vob).expect("first");
        assert_eq!(
            first.file_name().and_then(|n| n.to_str()),
            Some("VTS_01_1.VOB")
        );
    }
}
