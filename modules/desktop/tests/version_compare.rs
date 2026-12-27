//! ADR-152: a part beside its versions in Git (integration test: requires OCCT
//! and git).
use opencad_desktop::git_versions::{git, list_document_versions};
use opencad_desktop::set_document_parameter_with_history;
use opencad_desktop::version_compare::compare_document_version;
use opencad_file::{read_ocad, write_expanded_dir, write_ocad_zip};
use std::path::{Path, PathBuf};

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../examples/{name}"))
}

fn commit(root: &Path, subject: &str) -> String {
    git(root, &["add", "-A"]).unwrap();
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    let commit = ["-c", "commit.gpgsign=false", "commit", "-qm", subject];
    git(root, &[&identity[..], &commit[..]].concat()).unwrap();
    let head = git(root, &["rev-parse", "HEAD"]).unwrap();
    String::from_utf8(head).unwrap().trim().into()
}

/// The 40 x 30 x 10 mm stock, committed twice: 10 mm and then 12 mm high.
/// Paths hold spaces and other letters on purpose.
fn repository(packed: bool) -> (tempfile::TempDir, String, [String; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]).unwrap();
    let folder = root.join("my designs").join("部品");
    std::fs::create_dir_all(&folder).unwrap();
    let doc = read_ocad(example("native_hole_stock.ocad.d")).unwrap();
    let path = if packed {
        let path = folder.join("stock.ocad");
        write_ocad_zip(&path, &doc).unwrap();
        path
    } else {
        let path = folder.join("stock.ocad.d");
        write_expanded_dir(&path, &doc).unwrap();
        path
    };
    let path = path.to_str().unwrap().to_string();
    let first = commit(root, "First size");
    set_height(&path, "12 mm");
    let second = commit(root, "Higher: 12 mm");
    (dir, path, [first, second])
}

fn set_height(path: &str, height: &str) {
    set_document_parameter_with_history(path, "param:stock_height", height, None).unwrap();
}

fn near(found: f64, expected: f64) {
    assert!((found - expected).abs() < 1e-3, "{found} vs {expected}");
}

#[test]
fn saved_versions_are_listed_and_compared_with_the_file_on_disk() {
    for packed in [false, true] {
        let (dir, path, [first, second]) = repository(packed);
        std::fs::write(dir.path().join("note.txt"), "unrelated").unwrap();
        commit(dir.path(), "Unrelated");

        let state = list_document_versions(&path).unwrap();
        assert_eq!(state.unavailable, None);
        let listed: Vec<_> = state
            .versions
            .iter()
            .map(|v| (v.revision.as_str(), v.subject.as_str()))
            .collect();
        assert_eq!(
            listed,
            [
                (second.as_str(), "Higher: 12 mm"),
                (first.as_str(), "First size")
            ]
        );

        // The file on disk, not the last commit, is compared.
        set_height(&path, "7 mm");
        let before = read_ocad(&path).unwrap();
        let since_first = compare_document_version(&path, &first).unwrap();
        near(since_first.unchanged_mm3, 40. * 30. * 7.);
        near(since_first.added_mm3, 0.);
        near(since_first.removed_mm3, 40. * 30. * 3.);
        assert_eq!(since_first.changes, ["stock_height: 10 mm → 7 mm"]);
        if packed {
            continue;
        }
        let since_second = compare_document_version(&path, &second).unwrap();
        near(since_second.removed_mm3, 40. * 30. * 5.);
        assert_eq!(read_ocad(&path).unwrap(), before);

        set_height(&path, "15 mm");
        let grown = compare_document_version(&path, &second).unwrap();
        near(grown.added_mm3, 40. * 30. * 3.);
        near(grown.removed_mm3, 0.);
        let names: Vec<_> = grown.views.iter().map(|v| v.view.as_str()).collect();
        assert_eq!(names, ["iso", "front", "top", "right"]);
        // From above, the added layer hides the rest; from the front it does not.
        let front = &grown.views[1];
        assert!(front
            .changes_png_base64
            .as_ref()
            .is_some_and(|c| *c != front.png_base64));
    }
}

#[test]
fn an_unchanged_part_has_no_changes_to_show() {
    let (_dir, path, [_, second]) = repository(false);
    let same = compare_document_version(&path, &second).unwrap();
    near(same.added_mm3 + same.removed_mm3, 0.);
    assert!(same.changes.is_empty() && same.other_changes == 0);
    assert!(same.views.iter().all(|v| v.changes_png_base64.is_none()));
}

#[test]
fn documents_without_versions_say_why() {
    let dir = tempfile::tempdir().unwrap();
    let doc = read_ocad(example("native_hole_stock.ocad.d")).unwrap();
    let path = dir.path().join("stock.ocad.d");
    write_expanded_dir(&path, &doc).unwrap();
    let path = path.to_str().unwrap();
    let reason = || {
        let state = list_document_versions(path).unwrap();
        assert!(state.versions.is_empty());
        state.unavailable.unwrap()
    };
    assert!(reason().contains("not in a Git repository"));
    git(dir.path(), &["init", "-q"]).unwrap();
    assert!(reason().contains("Nothing is committed"));
    std::fs::write(dir.path().join(".gitignore"), "stock.ocad.d").unwrap();
    commit(dir.path(), "Other file");
    assert!(reason().contains("not committed"));
}

#[test]
fn only_commit_ids_that_hold_the_part_are_accepted() {
    let (dir, path, [first, _]) = repository(false);
    for revision in ["HEAD", "--output=x", "main~1", "abc", "", &"0".repeat(40)] {
        assert!(compare_document_version(&path, revision).is_err());
    }
    assert!(compare_document_version(&path, &first[..7]).is_ok());

    let doc = read_ocad(&path).unwrap();
    let later = dir.path().join("later.ocad.d");
    write_expanded_dir(&later, &doc).unwrap();
    let error = compare_document_version(later.to_str().unwrap(), &first).unwrap_err();
    assert!(error.to_string().contains("later.ocad.d"), "{error}");

    let assembly = example("assembly_two_brackets.ocad.d");
    let error = compare_document_version(assembly.to_str().unwrap(), &first).unwrap_err();
    assert!(error.to_string().contains("only parts"), "{error}");
}
