// Map PGC cell playback times onto physical `.vob` files via IFO sector ranges.

use std::path::PathBuf;

use super::title_pgc::TitleCell;

const DVD_SECTOR_BYTES: u64 = 2048;

/// Per on-disk `.vob` seconds from IFO cell sector overlap (libdvdread model).
pub(super) fn map_cells_by_sector(cells: &[TitleCell], paths: &[PathBuf]) -> Option<Vec<f64>> {
    let bounds = file_sector_bounds(paths)?;
    let mut durs = vec![0.0; paths.len()];
    for cell in cells {
        add_cell_to_files(&mut durs, &bounds, cell);
    }
    Some(durs)
}

fn file_sector_bounds(paths: &[PathBuf]) -> Option<Vec<u64>> {
    let mut bounds = vec![0_u64];
    for path in paths {
        let last = bounds
            .last()?
            .checked_add(path.metadata().ok()?.len() / DVD_SECTOR_BYTES)?;
        bounds.push(last);
    }
    (bounds.len() > 1).then_some(bounds)
}

fn add_cell_to_files(durs: &mut [f64], bounds: &[u64], cell: &TitleCell) {
    let dur = cell.dur_sec;
    if !(dur.is_finite() && dur > 0.0) {
        return;
    }
    let first = u64::from(cell.first_sector);
    let last = u64::from(cell.last_sector);
    if last < first {
        if let Some(i) = file_for_sector(bounds, first) {
            durs[i] += dur;
        }
        return;
    }
    let span = last - first + 1;
    if span == 0 {
        return;
    }
    spread_overlap(durs, bounds, first, last, span, dur);
}

fn spread_overlap(durs: &mut [f64], bounds: &[u64], first: u64, last: u64, span: u64, dur: f64) {
    for (fi, slot) in durs.iter_mut().enumerate() {
        let lo = bounds[fi];
        let hi = bounds[fi + 1];
        if hi <= lo {
            continue;
        }
        let o_start = first.max(lo);
        let o_end = last.min(hi - 1);
        if o_start <= o_end {
            let overlap = o_end - o_start + 1;
            *slot += dur * overlap as f64 / span as f64;
        }
    }
}

fn file_for_sector(bounds: &[u64], sec: u64) -> Option<usize> {
    bounds.windows(2).position(|w| w[0] <= sec && sec < w[1])
}
/// The first on-disk `.vob` is a menu-preamble block: it holds whole cells only (no cell straddles
/// its end boundary — 1 GiB film splits cut mid-cell) and its sector span is far below the later
/// film chunks (preambles hold stills / short clips, never a full-capacity chunk).
pub(super) fn first_segment_is_preamble_block(cells: &[TitleCell], paths: &[PathBuf]) -> bool {
    let Some(bounds) = file_sector_bounds(paths) else {
        return false;
    };
    bounds.len() >= 3
        && no_cell_straddles_first_edge(cells, bounds[1])
        && first_file_far_below_rest(&bounds)
}

/// No cell crosses from file 1 into file 2: the first `.vob` is one logical cell block.
fn no_cell_straddles_first_edge(cells: &[TitleCell], edge: u64) -> bool {
    cells
        .iter()
        .all(|c| !(u64::from(c.first_sector) < edge && u64::from(c.last_sector) >= edge))
}

/// First file's sector span is at most 80% of the largest later chunk.
fn first_file_far_below_rest(bounds: &[u64]) -> bool {
    let rest_max = (1..bounds.len() - 1)
        .map(|i| bounds[i + 1] - bounds[i])
        .max()
        .unwrap_or(0);
    rest_max > 0 && (bounds[1] - bounds[0]) * 5 <= rest_max * 4
}
