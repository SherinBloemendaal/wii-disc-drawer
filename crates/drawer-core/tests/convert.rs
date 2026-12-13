//! Converting and checking a real (made-up) disc image end to end.

mod common;

use std::fs;

use common::{DISC_SIZE, GAME_ID, TITLE, keep_going, write_disc};
use drawer_core::{
    Error,
    convert::{self, ConvertOptions, OutputFormat},
    image::{self, Platform},
    region::Region,
    verify::{self, Match, VerifyOptions},
};

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn reads_what_the_disc_is() {
    let dir = tempfile::tempdir().unwrap();
    let iso = write_disc(dir.path(), "test.iso");
    let info = image::inspect(&iso).unwrap();
    assert_eq!(info.id, GAME_ID);
    assert_eq!(info.title, TITLE);
    assert_eq!(info.platform, Platform::GameCube);
    assert_eq!(info.region, Some(Region::Pal));
    assert_eq!(info.disc_size, DISC_SIZE as u64);
    assert_eq!(info.file_size, DISC_SIZE as u64);
    assert!(!info.has_update_partition);
}

#[test]
fn iso_to_every_format_and_back_is_identical() {
    let dir = tempfile::tempdir().unwrap();
    let iso = write_disc(dir.path(), "test.iso");
    let original = fs::read(&iso).unwrap();
    for format in [OutputFormat::Rvz, OutputFormat::Wia, OutputFormat::Ciso, OutputFormat::Gcz] {
        let packed = dir.path().join(format!("test.{}", format.extension()));
        let report =
            convert::convert(&iso, &packed, &ConvertOptions::new(format), &mut keep_going).unwrap();
        assert_eq!(report.files, vec![packed.clone()], "{format}");
        assert_eq!(report.written.sha1, report.source.sha1, "{format}");
        assert_eq!(report.matched, Match::Exact, "{format}");

        let back = dir.path().join(format!("back-from-{}.iso", format.extension()));
        convert::convert(&packed, &back, &ConvertOptions::new(OutputFormat::Iso), &mut keep_going)
            .unwrap();
        assert!(fs::read(&back).unwrap() == original, "{format} round trip differs");
    }
    // No staging folders are left behind.
    assert!(names(dir.path()).iter().all(|n| !n.starts_with('.')));
}

#[test]
fn verify_reports_digests_and_stored_digests() {
    let dir = tempfile::tempdir().unwrap();
    let iso = write_disc(dir.path(), "test.iso");
    let rvz = dir.path().join("test.rvz");
    convert::convert(&iso, &rvz, &ConvertOptions::new(OutputFormat::Rvz), &mut keep_going).unwrap();

    let plain = verify::verify(&iso, &VerifyOptions::default(), None, &mut keep_going).unwrap();
    assert!(plain.is_ok());
    assert!(plain.partitions.is_empty(), "GameCube discs have no hash trees");
    assert!(plain.stored.is_none());
    assert!(plain.missing_blocks.is_none());

    let packed = verify::verify(
        &rvz,
        &VerifyOptions { md5: true, ..Default::default() },
        None,
        &mut keep_going,
    )
    .unwrap();
    assert!(packed.is_ok());
    assert_eq!(packed.digests.sha1, plain.digests.sha1);
    assert!(packed.digests.md5.is_some());
}

#[test]
fn never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let iso = write_disc(dir.path(), "test.iso");
    let out = dir.path().join("out.rvz");
    fs::write(&out, b"keep me").unwrap();
    let err =
        convert::convert(&iso, &out, &ConvertOptions::new(OutputFormat::Rvz), &mut keep_going)
            .unwrap_err();
    assert!(matches!(err, Error::Exists(_)), "{err}");
    assert_eq!(fs::read(&out).unwrap(), b"keep me");
    assert_eq!(names(dir.path()), vec!["out.rvz", "test.iso"]);
}

#[test]
fn stopping_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let iso = write_disc(dir.path(), "test.iso");
    let out = dir.path().join("out.iso");
    let mut calls = 0;
    let err = convert::convert(&iso, &out, &ConvertOptions::new(OutputFormat::Iso), &mut |_, _| {
        calls += 1;
        calls < 2
    })
    .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert_eq!(names(dir.path()), vec!["test.iso"]);
}

#[test]
fn unreadable_input_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.iso");
    fs::write(&bad, vec![0u8; 0x10000]).unwrap();
    assert!(image::inspect(&bad).is_err());
    let out = dir.path().join("out.rvz");
    assert!(
        convert::convert(&bad, &out, &ConvertOptions::new(OutputFormat::Rvz), &mut keep_going)
            .is_err()
    );
    assert_eq!(names(dir.path()), vec!["bad.iso"]);
}

#[test]
fn content_compare_accepts_equal_discs_and_rejects_changed_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let iso = write_disc(dir.path(), "test.iso");
    let rvz = dir.path().join("test.rvz");
    convert::convert(&iso, &rvz, &ConvertOptions::new(OutputFormat::Rvz), &mut keep_going).unwrap();
    assert_eq!(verify::compare_content(&iso, &rvz, &mut keep_going).unwrap(), vec![]);

    // A GameCube disc has no hashed partitions, so any changed byte fails.
    let changed = dir.path().join("changed.iso");
    let mut bytes = fs::read(&iso).unwrap();
    let at = bytes.len() - 1000;
    bytes[at] ^= 0xFF;
    fs::write(&changed, &bytes).unwrap();
    assert!(matches!(
        verify::compare_content(&iso, &changed, &mut keep_going),
        Err(Error::VerifyFailed(_))
    ));
}
