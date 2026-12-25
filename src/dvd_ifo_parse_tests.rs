use super::time::dvdtime_to_sec;
use super::*;
use std::path::{Path, PathBuf};

#[test]
fn vts_and_vob_part_from_stem() {
    let p = Path::new("/d/VIDEO_TS/VTS_02_3.VOB");
    assert_eq!(vts_id_from_path(p), Some(2));
    assert_eq!(crate::dvd_entity::vob_part_id(p), Some(3));
}

#[test]
fn dvdtime_pal_25fps() {
    assert!((dvdtime_to_sec(&[0, 0, 10, 0x41]) - 10.04).abs() < 0.01);
}

/// Sample VOB path comes from untracked local configuration: set `RHINO_DVD_17M_VOB` to the
/// `17_Mgnoveniy_DVD1` `VTS_02_1.VOB` when running sample tests locally. Skips silently
/// otherwise.
#[test]
fn chapter_marks_from_mounted_dvd_sample() {
    let Some(vob) = std::env::var_os("RHINO_DVD_17M_VOB").map(PathBuf::from) else {
        return;
    };
    if !vob.is_file() {
        return;
    }
    let main = main_title_from_disc(vob.parent().unwrap().parent().unwrap())
        .expect("VIDEO_TS.IFO main title");
    assert_eq!(main.0, 2, "expected VTS_02 main feature");
    let marks = chapter_marks_from_vob(&vob).expect("VTS_02_0.IFO PTT marks");
    assert!(marks.title_sec > 60.0);
}

/// Sample disc root comes from untracked local configuration: set `RHINO_DVD_FRITT_DIR` to a
/// Fritt Vilt (2006) DVD9 rip root when running sample tests locally. Skips silently otherwise.
#[test]
fn fritt_main_title_skips_menu_preamble() {
    let Some(disc) = std::env::var_os("RHINO_DVD_FRITT_DIR").map(PathBuf::from) else {
        return;
    };
    if !disc.join("VIDEO_TS").is_dir() {
        return;
    }
    let main = main_title_from_disc(&disc).expect("main title");
    assert_eq!(main, (1, 1), "largest title set VTS_01 TTN 1");
    let entry = movie_entry_global_sec(&disc).expect("menu preamble");
    assert!(
        entry > 1000.0 && entry < 1100.0,
        "menu block ~17m before movie, got {entry:.1}s"
    );
}
/// Sample disc root comes from untracked local configuration: set `RHINO_DVD_SEDMOY_DIR` to the
/// Sedmoy Sputnik (1967) DVD5 rip root when running sample tests locally. Skips silently
/// otherwise.
///
/// Regression: the film is a 4×1 GiB split whose opening chunk is a 29% share of the title —
/// the old `first_substantial_share` treated it as a menu preamble and fresh opens started at
/// ~24:44 (the first chunk's length). The IFO cells cut mid-file, so it must open at 0.
#[test]
fn sedmoy_fresh_open_starts_at_zero() {
    let Some(disc) = std::env::var_os("RHINO_DVD_SEDMOY_DIR").map(PathBuf::from) else {
        return;
    };
    if !disc.join("VIDEO_TS").is_dir() {
        return;
    }
    let main = main_title_from_disc(&disc).expect("main title");
    assert_eq!(main, (1, 1), "feature VTS_01 TTN 1, 19 chapters");
    assert_eq!(
        movie_entry_global_sec(&disc),
        None,
        "mid-cell 1 GiB split is not a menu preamble"
    );
    assert_feature_chain_durs(&disc);
}

/// Pins the sector-mapped per-VOB durations behind the refactor: four 1 GiB chunks summing to the
/// unified title length already persisted in the DB (5064.72 s).
fn assert_feature_chain_durs(disc: &Path) {
    let first_vob = disc.join("VIDEO_TS").join("VTS_01_1.VOB");
    let durs = title_vob_durations(&first_vob).expect("feature queue durations");
    assert_eq!(durs.len(), 4, "one 1 GiB chunk per feature VOB");
    let total: f64 = durs.iter().sum();
    assert!(
        (total - 5064.72).abs() < 1.0,
        "feature chain ≈ 84.4 min (DB duration), got {total:.2}s"
    );
}

