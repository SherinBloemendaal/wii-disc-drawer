//! Tests on a real Wii disc image of your own. They only read the image; everything is written
//! to a temporary folder. Run them with:
//!
//! ```sh
//! DRAWER_TEST_WII_IMAGE=/path/to/game.wbfs cargo test -p drawer-core --test wii -- --ignored
//! ```

mod common;

use std::{env, fs, path::PathBuf};

use common::keep_going;
use drawer_core::{
    Error,
    convert::{self, ConvertOptions, OutputFormat},
    drive::{self, AddOptions},
    image::{self, Platform},
    region::Region,
    verify::{self, Match, VerifyOptions},
};

fn image_path() -> PathBuf {
    PathBuf::from(env::var_os("DRAWER_TEST_WII_IMAGE").expect("set DRAWER_TEST_WII_IMAGE"))
}

#[test]
#[ignore = "needs DRAWER_TEST_WII_IMAGE"]
fn wii_image_converts_checks_and_goes_to_a_drive() {
    let src = image_path();
    let info = image::inspect(&src).unwrap();
    assert_eq!(info.platform, Platform::Wii);
    let game_region = info.region.expect("retail discs have a region");

    let dir = tempfile::tempdir().unwrap();

    // Many WBFS files were made by tools that left out or blanked unused sectors, which breaks
    // the hashes of some groups. Such a source is fine; it only changes what "the same" means.
    let report = verify::verify(&src, &VerifyOptions::default(), None, &mut keep_going).unwrap();
    assert_eq!(report.missing_blocks.as_ref().map(Vec::len).unwrap_or(0), 0);
    let source_intact = report.partitions.iter().all(|p| p.error.is_none());

    // To WBFS: the loader check runs inside convert and must pass.
    let wbfs = dir.path().join("game.wbfs");
    let to_wbfs =
        convert::convert(&src, &wbfs, &ConvertOptions::new(OutputFormat::Wbfs), &mut keep_going)
            .unwrap();
    assert_eq!(to_wbfs.matched, Match::Exact);
    assert_eq!(to_wbfs.written.sha1, to_wbfs.source.sha1);
    let disc = image::open(&wbfs).unwrap();
    assert!(verify::loader_check(&disc, &wbfs).unwrap().is_empty());

    // WBFS to RVZ and back to ISO keeps the same disc data.
    let rvz = dir.path().join("game.rvz");
    let to_rvz =
        convert::convert(&wbfs, &rvz, &ConvertOptions::new(OutputFormat::Rvz), &mut keep_going)
            .unwrap();
    match &to_rvz.matched {
        Match::Exact => assert_eq!(to_rvz.written.sha1, to_wbfs.source.sha1),
        Match::SameContent { regenerated } => {
            assert!(!source_intact, "an intact source must convert bit for bit");
            assert!(!regenerated.is_empty());
            // The RVZ stores no digests that would not match its own data.
            let rvz_report =
                verify::verify(&rvz, &VerifyOptions::default(), None, &mut keep_going).unwrap();
            assert_eq!(rvz_report.matches_stored, None);
        }
        Match::HashTrees => panic!("nothing was left out"),
    }
    let iso = dir.path().join("game.iso");
    let to_iso =
        convert::convert(&rvz, &iso, &ConvertOptions::new(OutputFormat::Iso), &mut keep_going)
            .unwrap();
    assert_eq!(to_iso.matched, Match::Exact);
    assert_eq!(to_iso.written.sha1, to_rvz.written.sha1);
    assert_eq!(fs::metadata(&iso).unwrap().len(), info.disc_size);

    // On a drive: the right layout, found again, never twice, and the region check.
    let usb = dir.path().join("usb");
    fs::create_dir(&usb).unwrap();
    let options = AddOptions {
        console: Some(game_region),
        allow_other_region: false,
        remove_update_partition: false,
    };
    let added = drive::add(&iso, &usb, &options, &mut keep_going).unwrap();
    let expected_dir = drawer_core::layout::wii_game_dir(&usb, &info.title, &info.id);
    assert_eq!(added.files[0], expected_dir.join(format!("{}.wbfs", info.id)));
    assert!(!usb.join(".wii-disc-drawer").exists(), "work folder left behind");
    let listed = drive::list(&usb).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].info.as_ref().unwrap().id, info.id);
    assert!(matches!(
        drive::add(&iso, &usb, &options, &mut keep_going),
        Err(Error::AlreadyOnDrive { .. })
    ));

    let other = Region::ALL.into_iter().find(|r| *r != game_region).unwrap();
    let other_options = AddOptions { console: Some(other), ..options };
    assert!(matches!(
        drive::check_add(&iso, dir.path(), &other_options),
        Err(Error::RegionMismatch { .. })
    ));
}
