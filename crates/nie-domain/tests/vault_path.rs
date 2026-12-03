//! VaultPath: relative, UTF-8, `/`-separated; the persisted location of a document.

use nie_domain::{VaultPath, VaultPathError};

#[test]
fn vault_path_accepts_relative_paths_including_persian_names() {
    for ok in ["a.md", "stories/old.md", "داستانک‌ها/روزهای زمینی/۱.md", "dir with space/x.md"] {
        let path = VaultPath::new(ok).unwrap();
        assert_eq!(path.as_str(), ok);
    }
    assert_eq!(VaultPath::new("stories/old.md").unwrap().file_name(), "old.md");
    assert_eq!(VaultPath::new("old.md").unwrap().file_name(), "old.md");
}

#[test]
fn vault_path_rejects_absolute_empty_and_dot_segments() {
    assert_eq!(VaultPath::new("").unwrap_err(), VaultPathError::Empty);
    assert!(matches!(VaultPath::new("/etc/x.md"), Err(VaultPathError::Absolute(_))));
    assert!(matches!(VaultPath::new("a//b.md"), Err(VaultPathError::EmptySegment(_))));
    assert!(matches!(VaultPath::new("a/"), Err(VaultPathError::EmptySegment(_))));
    assert!(matches!(VaultPath::new("a/../b.md"), Err(VaultPathError::DotSegment(_))));
    assert!(matches!(VaultPath::new("./a.md"), Err(VaultPathError::DotSegment(_))));
    assert_eq!(VaultPath::new("a\0b.md").unwrap_err(), VaultPathError::Nul);
}

#[test]
fn vault_path_does_not_normalize_unicode() {
    // Yeh/Kaf variants and ZWNJ are different paths: the filesystem decides, not NIE.
    let arabic = VaultPath::new("كتاب.md").unwrap();
    let persian = VaultPath::new("کتاب.md").unwrap();
    assert_ne!(arabic, persian);
    assert_ne!(VaultPath::new("می\u{200C}رود.md").unwrap(), VaultPath::new("میرود.md").unwrap());
}
