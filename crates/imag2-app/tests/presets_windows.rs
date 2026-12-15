#![cfg(windows)]

use imag2_app::{ErrorKind, PresetLibrary, Workflow, save_workflow};
use std::{fs, path::Path};

// Junction creation needs no symbolic-link privilege on Windows. Keep this
// separate from the portable tests so root/reparse protection is tested locally.
#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .status()
        .unwrap();
    assert!(status.success(), "could not create test junction");
}

#[cfg(windows)]
#[test]
fn windows_junction_entries_roots_and_root_ancestors_are_not_followed() {
    let directory = tempfile::tempdir().unwrap();
    let outside = directory.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let source = outside.join("external.json");
    save_workflow(&source, &Workflow::example()).unwrap();
    let original = fs::read(&source).unwrap();
    let root = directory.path().join("library");
    fs::create_dir(&root).unwrap();
    junction(&root.join("linked.json"), &outside);
    let library = PresetLibrary::new(&root);
    assert_eq!(
        library.list().unwrap()[0].diagnostic.as_ref().unwrap().kind,
        ErrorKind::SourceProtected
    );
    assert_eq!(
        library.load("linked").unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(
        library.rename("linked", "renamed").unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(
        library
            .create("linked", &Workflow::example())
            .unwrap_err()
            .kind(),
        ErrorKind::OutputConflict
    );

    let alias = directory.path().join("root-alias");
    junction(&alias, &outside);
    for unsafe_root in [alias.clone(), alias.join("nested")] {
        let library = PresetLibrary::new(unsafe_root);
        assert_eq!(
            library.list().unwrap_err().kind(),
            ErrorKind::SourceProtected
        );
        assert_eq!(
            library
                .create("escape", &Workflow::example())
                .unwrap_err()
                .kind(),
            ErrorKind::SourceProtected
        );
    }
    assert_eq!(fs::read(&source).unwrap(), original);
    assert!(!outside.join("escape.json").exists());
    assert!(!outside.join("nested").exists());
}

#[cfg(windows)]
#[test]
fn failed_source_removal_after_rename_keeps_both_copies_and_reports_the_destination() {
    use std::os::windows::fs::OpenOptionsExt;
    let directory = tempfile::tempdir().unwrap();
    let library = PresetLibrary::new(directory.path());
    let source = library.create("original", &Workflow::example()).unwrap();
    let before = fs::read(&source.path).unwrap();
    // Permit readers but deny delete sharing while rename copies the document.
    let blocker = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&source.path)
        .unwrap();
    let error = library.rename("original", "new-name").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    let destination = directory.path().join("new-name.json");
    assert!(
        error
            .to_string()
            .contains(&source.path.display().to_string())
    );
    assert!(
        error
            .to_string()
            .contains(&destination.display().to_string())
    );
    assert_eq!(fs::read(&source.path).unwrap(), before);
    assert_eq!(fs::read(&destination).unwrap(), before);
    drop(blocker);
}
