//! Managing games on a drive, on made-up GameCube discs and fake Wii files in a temporary folder.

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
};

use common::{GAME_ID, TITLE, gamecube_disc, keep_going, write_disc};
use drawer_core::{
    Error,
    convert::{self, ConvertOptions, OutputFormat},
    image::Platform,
    manage::{self, CopyOptions, CopyStatus, Layout, RemoveMode},
};

/// Writes disc `disc_number` of the test game as `name` in `dir`.
fn write_disc_number(dir: &Path, name: &str, disc_number: u8) -> PathBuf {
    let mut bytes = gamecube_disc(7);
    bytes[6] = disc_number - 1;
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

/// Writes the test disc with game ID `id` and disc revision `revision` as `name` in `dir`.
fn write_disc_as(dir: &Path, name: &str, id: &str, revision: u8) -> PathBuf {
    let mut bytes = gamecube_disc(7);
    bytes[0..6].copy_from_slice(id.as_bytes());
    bytes[7] = revision;
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn usb(dir: &Path, name: &str) -> PathBuf {
    let usb = dir.join(name);
    fs::create_dir(&usb).unwrap();
    usb
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn game_folder(usb: &Path) -> PathBuf {
    usb.join("games").join(format!("{TITLE} [{GAME_ID}]"))
}

#[test]
fn gamecube_games_are_added_listed_and_removed_in_the_nintendont_layout() {
    let dir = tempfile::tempdir().unwrap();
    let usb = usb(dir.path(), "usb");
    let disc1 = write_disc(dir.path(), "disc1.iso");
    let disc2 = write_disc_number(dir.path(), "disc2.iso", 2);

    let (info, target) = manage::check_add_gamecube(&disc1, &usb).unwrap();
    assert_eq!(info.platform, Platform::GameCube);
    assert_eq!(target, game_folder(&usb).join("game.iso"));
    let added = manage::add_gamecube(&disc1, &usb, &mut keep_going).unwrap();
    assert_eq!(added.file, game_folder(&usb).join("game.iso"));
    assert_eq!(fs::read(&added.file).unwrap(), fs::read(&disc1).unwrap());
    assert!(!usb.join(".wii-disc-drawer").exists(), "work folder left behind");
    assert!(matches!(
        manage::add_gamecube(&disc1, &usb, &mut keep_going),
        Err(Error::AlreadyOnDrive { .. })
    ));

    // The second disc goes next to the first.
    let added2 = manage::add_gamecube(&disc2, &usb, &mut keep_going).unwrap();
    assert_eq!(added2.file, game_folder(&usb).join("disc2.iso"));
    assert_eq!(names(&game_folder(&usb)), ["disc2.iso", "game.iso"]);

    let listed = manage::list_gamecube(&usb).unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|g| g.info.as_ref().unwrap().id == GAME_ID));

    // Disc 3 does not exist for Nintendont.
    let disc3 = write_disc_number(dir.path(), "disc3.iso", 3);
    assert!(matches!(
        manage::add_gamecube(&disc3, &usb, &mut keep_going),
        Err(Error::UnsupportedDisc { disc: 3, .. })
    ));

    // By ID, title or part of the title: both discs, and the folder goes as a whole.
    for query in [GAME_ID, "drawer test disc", "Test"] {
        let found = manage::find_games(&usb, query).unwrap();
        assert_eq!(found.len(), 2, "{query}");
    }
    assert!(matches!(manage::find_games(&usb, "Zelda"), Err(Error::NotOnDrive(_))));
    let found = manage::find_games(&usb, GAME_ID).unwrap();
    assert_eq!(manage::removal_targets(&found).unwrap(), vec![game_folder(&usb)]);
    let removed = manage::remove(&found, RemoveMode::Permanent).unwrap();
    assert_eq!(removed.len(), 1);
    assert!(!game_folder(&usb).exists());
    assert!(manage::scan(&usb).unwrap().is_empty());
}

#[test]
fn wii_games_that_cannot_be_read_are_found_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let usb = usb(dir.path(), "usb");
    let wbfs = usb.join("wbfs");
    let folder = wbfs.join("Super Mario Galaxy [RMGP01]");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("RMGP01.wbfs"), b"not a disc").unwrap();
    fs::write(folder.join("RMGP01.wbf1"), b"not a disc").unwrap();
    fs::write(folder.join("cover.png"), b"png").unwrap();
    fs::write(wbfs.join("SB4P01.wbfs"), b"not a disc").unwrap();

    let found = manage::find_games(&usb, "rmgp01").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].files.len(), 2, "the second part belongs to the game");
    // The folder holds a cover too, so only the game's files go.
    assert_eq!(
        manage::removal_targets(&found).unwrap(),
        vec![folder.join("RMGP01.wbf1"), folder.join("RMGP01.wbfs")]
    );
    assert_eq!(manage::find_games(&usb, "super mario").unwrap().len(), 1);
    let by_path = manage::find_games(&usb, wbfs.join("SB4P01.wbfs").to_str().unwrap()).unwrap();
    assert_eq!(by_path[0].id.as_deref(), Some("SB4P01"));

    manage::remove(&found, RemoveMode::Permanent).unwrap();
    assert_eq!(names(&folder), ["cover.png"]);

    // Tidy leaves games it cannot read alone.
    let plan = manage::plan_tidy(&usb).unwrap();
    assert!(plan.fixes.is_empty());
    assert_eq!(plan.skipped.len(), 1);
    assert!(plan.skipped[0].reason.starts_with("cannot read it"));
}

#[test]
fn tidy_puts_gamecube_discs_where_nintendont_looks() {
    let dir = tempfile::tempdir().unwrap();
    let usb = usb(dir.path(), "usb");
    let games = usb.join("games");
    let other = games.join("Other Name");
    fs::create_dir_all(&other).unwrap();
    // Disc 1 loose in games, disc 2 in a folder without an ID and with a wrong file name.
    write_disc(&games, "my game.iso");
    write_disc_number(&other, "second.iso", 2);
    fs::write(other.join("notes.txt"), b"mine").unwrap();
    // A GameCube game in the Wii folder.
    let wbfs = usb.join("wbfs");
    fs::create_dir_all(&wbfs).unwrap();
    let mut other_game = gamecube_disc(9);
    other_game[0..6].copy_from_slice(b"GOTP01");
    fs::write(wbfs.join("GOTP01.iso"), other_game).unwrap();

    let plan = manage::plan_tidy(&usb).unwrap();
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    assert_eq!(plan.fixes.len(), 2, "{:#?}", plan.fixes);
    // Nothing changed yet.
    assert!(games.join("my game.iso").is_file());

    for fix in &plan.fixes {
        let applied = manage::apply(fix).unwrap();
        assert!(applied.left_behind.is_empty());
    }
    let folder = game_folder(&usb);
    assert_eq!(names(&folder), ["disc2.iso", "game.iso", "notes.txt"]);
    assert!(!other.exists());
    assert_eq!(names(&games.join(format!("{TITLE} [GOTP01]"))), ["game.iso"]);
    assert!(names(&wbfs).is_empty());

    // Tidy again: nothing left to do.
    let again = manage::plan_tidy(&usb).unwrap();
    assert!(again.fixes.is_empty(), "{:#?}", again.fixes);
}

#[test]
fn rename_takes_a_given_title_or_the_discs_own() {
    let dir = tempfile::tempdir().unwrap();
    let usb = usb(dir.path(), "usb");
    let disc = write_disc(dir.path(), "disc.iso");
    manage::add_gamecube(&disc, &usb, &mut keep_going).unwrap();
    assert!(manage::plan_rename(&usb, GAME_ID, None).unwrap().is_none(), "already named so");

    let fix = manage::plan_rename(&usb, GAME_ID, Some("My: Title?")).unwrap().unwrap();
    manage::apply(&fix).unwrap();
    assert_eq!(names(&usb.join("games")), [format!("My Title [{GAME_ID}]")]);

    // Only the case changes: works on a volume that ignores case too.
    let fix = manage::plan_rename(&usb, "my title", Some("drawer test disc")).unwrap().unwrap();
    manage::apply(&fix).unwrap();
    assert_eq!(names(&usb.join("games")), [format!("drawer test disc [{GAME_ID}]")]);

    let fix = manage::plan_rename(&usb, GAME_ID, None).unwrap().unwrap();
    manage::apply(&fix).unwrap();
    assert_eq!(names(&usb.join("games")), [format!("{TITLE} [{GAME_ID}]")]);
    assert_eq!(names(&game_folder(&usb)), ["game.iso"]);
}

#[test]
fn duplicates_are_found_and_left_alone_by_tidy() {
    let dir = tempfile::tempdir().unwrap();
    let usb = usb(dir.path(), "usb");
    let disc = write_disc(dir.path(), "disc.iso");
    manage::add_gamecube(&disc, &usb, &mut keep_going).unwrap();
    // The same disc again as CISO, loose in games.
    let ciso = usb.join("games").join("copy.ciso");
    convert::convert(&disc, &ciso, &ConvertOptions::new(OutputFormat::Ciso), &mut keep_going)
        .unwrap();

    let dups = manage::duplicates(&usb).unwrap();
    assert_eq!(dups.len(), 1);
    assert_eq!(dups[0].id, GAME_ID);
    let mut formats: Vec<&str> = dups[0].copies.iter().map(|c| c.format.as_str()).collect();
    formats.sort();
    assert_eq!(formats, ["ciso", "iso"]);

    let plan = manage::plan_tidy(&usb).unwrap();
    assert!(plan.fixes.is_empty());
    assert_eq!(plan.skipped.len(), 1);
    assert_eq!(plan.skipped[0].path, ciso);

    // Removing by path takes only that copy.
    let one = manage::find_games(&usb, ciso.to_str().unwrap()).unwrap();
    assert_eq!(one.len(), 1);
    manage::remove(&one, RemoveMode::Permanent).unwrap();
    assert!(manage::duplicates(&usb).unwrap().is_empty());
    assert!(game_folder(&usb).join("game.iso").is_file());
}

#[test]
fn copy_skips_what_is_there_and_converts_what_loaders_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let old = usb(dir.path(), "old");
    let new = usb(dir.path(), "new");
    let disc = write_disc(dir.path(), "disc.iso");
    manage::add_gamecube(&disc, &old, &mut keep_going).unwrap();

    // Drive to drive: copied as it is.
    let options = CopyOptions::default();
    let plan =
        manage::plan_copy(std::slice::from_ref(&old), &new, &options, &mut keep_going).unwrap();
    assert_eq!(plan.len(), 1);
    assert!(matches!(plan[0].status, CopyStatus::ToCopy));
    let files = manage::copy_game(&plan[0].source, &new, &mut keep_going).unwrap();
    assert_eq!(files, vec![game_folder(&new).join("game.iso")]);
    assert_eq!(fs::read(&files[0]).unwrap(), fs::read(&disc).unwrap());
    assert!(!new.join(".wii-disc-drawer").exists(), "work folder left behind");
    let again =
        manage::plan_copy(std::slice::from_ref(&old), &new, &options, &mut keep_going).unwrap();
    assert!(matches!(again[0].status, CopyStatus::AlreadyThere { .. }));
    assert!(matches!(
        manage::copy_game(&again[0].source, &new, &mut keep_going),
        Err(Error::AlreadyOnDrive { .. })
    ));
    assert!(matches!(
        manage::plan_copy(std::slice::from_ref(&new), &new, &options, &mut keep_going),
        Err(Error::SameDrive(_))
    ));

    // A title chosen by hand comes along.
    let fix = manage::plan_rename(&old, GAME_ID, Some("My Title")).unwrap().unwrap();
    manage::apply(&fix).unwrap();
    let fourth = usb(dir.path(), "fourth");
    let plan =
        manage::plan_copy(std::slice::from_ref(&old), &fourth, &options, &mut keep_going).unwrap();
    let files = manage::copy_game(&plan[0].source, &fourth, &mut keep_going).unwrap();
    assert_eq!(files, vec![fourth.join("games").join(format!("My Title [{GAME_ID}]/game.iso"))]);

    // From a folder with an RVZ: converted to ISO, on a third drive.
    let folder = dir.path().join("images");
    fs::create_dir(&folder).unwrap();
    let rvz = folder.join("game.rvz");
    convert::convert(&disc, &rvz, &ConvertOptions::new(OutputFormat::Rvz), &mut keep_going)
        .unwrap();
    let third = usb(dir.path(), "third");
    let plan = manage::plan_copy(std::slice::from_ref(&folder), &third, &options, &mut keep_going)
        .unwrap();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].source.layout, Layout::Flat);
    assert!(matches!(plan[0].status, CopyStatus::ToCopy));
    let files = manage::copy_game(&plan[0].source, &third, &mut keep_going).unwrap();
    assert_eq!(fs::read(&files[0]).unwrap(), fs::read(&disc).unwrap());

    // The RVZ has another size than the ISO now on the drive; the digests tell it is the same.
    let plan = manage::plan_copy(std::slice::from_ref(&folder), &third, &options, &mut keep_going)
        .unwrap();
    assert!(matches!(plan[0].status, CopyStatus::OtherCopyThere { .. }));
    let compare = CopyOptions { compare_digests: true, ..CopyOptions::default() };
    let plan = manage::plan_copy(std::slice::from_ref(&folder), &third, &compare, &mut keep_going)
        .unwrap();
    assert!(matches!(plan[0].status, CopyStatus::AlreadyThere { .. }));
}

/// Copy, tidy, rename and remove with a real Wii disc image of your own. It is only read; every
/// write goes to a temporary folder. Run it with:
///
/// ```sh
/// DRAWER_TEST_WII_IMAGE=/path/to/game.wbfs cargo test -p drawer-core --test manage -- --ignored
/// ```
#[test]
#[ignore = "needs DRAWER_TEST_WII_IMAGE"]
fn wii_games_are_copied_tidied_renamed_and_removed() {
    use drawer_core::drive::{self, AddOptions};

    let src = PathBuf::from(std::env::var_os("DRAWER_TEST_WII_IMAGE").expect("set it"));
    let dir = tempfile::tempdir().unwrap();
    let old = usb(dir.path(), "old");
    let new = usb(dir.path(), "new");
    let options =
        AddOptions { console: None, allow_other_region: true, remove_update_partition: false };
    let added = drive::add(&src, &old, &options, &mut keep_going).unwrap();
    let id = added.info.id.clone();

    // Copied part by part, byte for byte, and found again by size.
    let plan = manage::plan_copy(
        std::slice::from_ref(&old),
        &new,
        &CopyOptions::default(),
        &mut keep_going,
    )
    .unwrap();
    assert!(matches!(plan[0].status, CopyStatus::ToCopy));
    let files = manage::copy_game(&plan[0].source, &new, &mut keep_going).unwrap();
    assert_eq!(files.len(), added.files.len());
    for (a, b) in added.files.iter().zip(&files) {
        assert_eq!(a.file_name(), b.file_name());
        assert_eq!(fs::metadata(a).unwrap().len(), fs::metadata(b).unwrap().len());
    }
    let again = manage::plan_copy(
        std::slice::from_ref(&old),
        &new,
        &CopyOptions::default(),
        &mut keep_going,
    )
    .unwrap();
    assert!(matches!(again[0].status, CopyStatus::AlreadyThere { .. }));

    // Flat and with another name: tidy puts it back in its folder.
    assert!(manage::plan_tidy(&new).unwrap().fixes.is_empty());
    let wbfs = new.join("wbfs");
    let folder = files[0].parent().unwrap().to_path_buf();
    for (i, f) in files.iter().enumerate() {
        let name = if i == 0 { "game.wbfs".to_string() } else { format!("game.wbf{i}") };
        fs::rename(f, wbfs.join(name)).unwrap();
    }
    fs::remove_dir(&folder).unwrap();
    let plan = manage::plan_tidy(&new).unwrap();
    assert_eq!(plan.fixes.len(), 1, "{:?}", plan.skipped);
    manage::apply(&plan.fixes[0]).unwrap();
    assert!(folder.join(format!("{id}.wbfs")).is_file());
    assert!(manage::plan_tidy(&new).unwrap().fixes.is_empty());

    let fix = manage::plan_rename(&new, &id, Some("Renamed")).unwrap().unwrap();
    manage::apply(&fix).unwrap();
    assert!(wbfs.join(format!("Renamed [{id}]")).join(format!("{id}.wbfs")).is_file());

    let found = manage::find_games(&new, &id).unwrap();
    manage::remove(&found, RemoveMode::Permanent).unwrap();
    assert!(manage::scan(&new).unwrap().is_empty());
}

#[test]
fn a_source_folder_is_compared_with_the_drive_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    let drive = usb(dir.path(), "drive");
    let made = usb(dir.path(), "made");
    for (name, id, revision) in
        [("same.iso", GAME_ID, 0), ("only.iso", "GDXP01", 0), ("rev.iso", "GDZP01", 0)]
    {
        manage::add_gamecube(&write_disc_as(&made, name, id, revision), &drive, &mut keep_going)
            .unwrap();
    }

    // The folder: the same game as an RVZ, a game the drive lacks, and another revision.
    let folder = usb(dir.path(), "folder");
    let nested = folder.join("Platform");
    fs::create_dir(&nested).unwrap();
    let iso = write_disc_as(&made, "src.iso", GAME_ID, 0);
    convert::convert(
        &iso,
        &nested.join("same.rvz"),
        &ConvertOptions::new(OutputFormat::Rvz),
        &mut keep_going,
    )
    .unwrap();
    write_disc_as(&folder, "new.iso", "GDYP01", 0);
    write_disc_as(&folder, "rev.iso", "GDZP01", 1);

    let status = |cmp: &manage::SourceComparison, id: &str| {
        cmp.items.iter().find(|i| i.source.id.as_deref() == Some(id)).unwrap().status.clone()
    };
    let options = CopyOptions { match_revision: true, ..CopyOptions::default() };
    let mut seen = Vec::new();
    let cmp =
        manage::compare_source(std::slice::from_ref(&folder), &drive, &options, &mut |d, t| {
            seen.push((d, t));
            true
        })
        .unwrap();
    assert_eq!(cmp.items.len(), 3);
    assert!(matches!(status(&cmp, GAME_ID), CopyStatus::AlreadyThere { .. }));
    assert!(matches!(status(&cmp, "GDYP01"), CopyStatus::ToCopy));
    assert!(matches!(status(&cmp, "GDZP01"), CopyStatus::OtherCopyThere { .. }));
    let only: Vec<_> = cmp.drive_only.iter().filter_map(|e| e.id.as_deref()).collect();
    assert_eq!(only, ["GDXP01"]);
    assert_eq!(seen.last(), Some(&(3, 3)));

    // Without matching by revision, another size is another copy.
    let cmp = manage::compare_source(
        std::slice::from_ref(&folder),
        &drive,
        &CopyOptions::default(),
        &mut keep_going,
    )
    .unwrap();
    assert!(matches!(status(&cmp, GAME_ID), CopyStatus::OtherCopyThere { .. }));

    // Stopping it stops it.
    assert!(matches!(
        manage::compare_source(std::slice::from_ref(&folder), &drive, &options, &mut |_, _| false),
        Err(Error::Cancelled)
    ));
}

#[test]
fn an_extracted_gamecube_game_on_the_drive_is_matched_by_its_revision() {
    let dir = tempfile::tempdir().unwrap();
    let drive = usb(dir.path(), "drive");
    // An extracted game as Nintendont reads it: its header in sys/boot.bin, revision 2.
    let sys = drive.join("games").join("Extracted [GDWP01]").join("sys");
    fs::create_dir_all(&sys).unwrap();
    let mut boot = vec![0u8; 0x440];
    boot[0..6].copy_from_slice(b"GDWP01");
    boot[7] = 2;
    boot[0x20..0x29].copy_from_slice(b"Extracted");
    fs::write(sys.join("boot.bin"), boot).unwrap();

    let folder = usb(dir.path(), "folder");
    let options = CopyOptions { match_revision: true, ..CopyOptions::default() };
    let compare = || {
        manage::compare_source(std::slice::from_ref(&folder), &drive, &options, &mut keep_going)
            .unwrap()
    };
    let same = write_disc_as(&folder, "same.iso", "GDWP01", 2);
    let cmp = compare();
    assert!(matches!(cmp.items[0].status, CopyStatus::AlreadyThere { .. }));
    assert!(cmp.drive_only.is_empty());

    fs::remove_file(same).unwrap();
    write_disc_as(&folder, "newer.iso", "GDWP01", 3);
    match &compare().items[0].status {
        CopyStatus::OtherCopyThere { reason, .. } => assert!(reason.contains("another revision")),
        other => panic!("expected another copy, got {other:?}"),
    }
}

#[test]
fn a_source_folder_on_the_drive_or_holding_it_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let drive = usb(dir.path(), "drive");
    let games = usb(&drive, "games");
    let compare = |source: PathBuf| {
        manage::compare_source(&[source], &drive, &CopyOptions::default(), &mut keep_going)
    };
    for source in [drive.clone(), games, dir.path().to_path_buf()] {
        assert!(matches!(compare(source), Err(Error::SameDrive(_))));
    }
    // Loose images in another folder on the drive are a fine source.
    assert!(compare(usb(&drive, "ISO")).is_ok());
}

#[test]
fn a_source_folder_is_listed_without_a_drive() {
    let dir = tempfile::tempdir().unwrap();
    let folder = usb(dir.path(), "folder");
    let nested = folder.join("Platform");
    fs::create_dir(&nested).unwrap();
    write_disc_as(&folder, "one.iso", GAME_ID, 0);
    write_disc_as(&nested, "two.iso", "GDYP01", 0);
    fs::write(folder.join("notes.txt"), "not a disc").unwrap();

    let games = manage::list_source(&[folder]).unwrap();
    let mut ids: Vec<&str> = games.iter().filter_map(|g| g.id.as_deref()).collect();
    ids.sort_unstable();
    assert_eq!(ids, [GAME_ID, "GDYP01"]);
}
