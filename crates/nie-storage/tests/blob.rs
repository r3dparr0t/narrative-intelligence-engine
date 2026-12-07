//! Blob store: content addressing, verified reads, atomic writes (SOURCE_CONTRACT R3).

use std::fs;

use nie_domain::{ContentHash, RawSource};
use nie_storage::{BlobError, BlobStore};
use tempfile::tempdir;

fn samples() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("bom+persian", [&[0xEF, 0xBB, 0xBF][..], "علی به خانه رفت".as_bytes()].concat()),
        ("crlf", b"a\r\nb\r\n".to_vec()),
        ("invalid utf-8", b"ab\xFFcd".to_vec()),
        ("nul", b"ab\0cd".to_vec()),
        ("empty", Vec::new()),
        ("zwnj", "می\u{200C}رود".as_bytes().to_vec()),
    ]
}

#[test]
fn blob_roundtrip_bytes_are_exact() {
    let dir = tempdir().unwrap();
    let store = BlobStore::open(dir.path().join("blobs")).unwrap();
    for (name, bytes) in samples() {
        let raw = RawSource::new(bytes.clone());
        store.put(&raw).unwrap();
        assert!(store.contains(raw.content_hash()), "{name}");
        let back = store.get(raw.content_hash()).unwrap();
        assert_eq!(back.bytes(), bytes.as_slice(), "{name}: bytes must come back exactly");
        assert_eq!(back.content_hash(), raw.content_hash(), "{name}");
    }
}

#[test]
fn blob_put_is_idempotent_and_content_addressed() {
    let dir = tempdir().unwrap();
    let store = BlobStore::open(dir.path().join("blobs")).unwrap();
    let raw = RawSource::new(b"same bytes".to_vec());
    store.put(&raw).unwrap();
    let path = store.path_of(raw.content_hash());
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    store.put(&raw).unwrap();
    store.put(&RawSource::new(b"same bytes".to_vec())).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified, "an existing blob is not rewritten");

    // The path is derived from the hash: a two-hex-digit fan-out directory, then the full hex.
    let hex = raw.content_hash().to_hex();
    assert_eq!(path, dir.path().join("blobs").join(&hex[..2]).join(&hex));
    let files: Vec<_> = walk(dir.path().join("blobs").as_path());
    assert_eq!(files.len(), 1);

    // Different bytes, different blob.
    let other = RawSource::new(b"other bytes".to_vec());
    store.put(&other).unwrap();
    assert_eq!(walk(dir.path().join("blobs").as_path()).len(), 2);
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            out.extend(walk(&entry.path()));
        } else {
            out.push(entry.path());
        }
    }
    out
}

#[test]
fn blob_get_detects_corruption() {
    let dir = tempdir().unwrap();
    let store = BlobStore::open(dir.path().join("blobs")).unwrap();
    let raw = RawSource::new(b"precious evidence".to_vec());
    store.put(&raw).unwrap();
    // Flip one byte on disk.
    let path = store.path_of(raw.content_hash());
    let mut bytes = fs::read(&path).unwrap();
    bytes[0] ^= 0x01;
    fs::write(&path, bytes).unwrap();

    match store.get(raw.content_hash()) {
        Err(BlobError::Corrupt { expected, actual }) => {
            assert_eq!(expected, *raw.content_hash());
            assert_ne!(actual, expected);
        }
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

#[test]
fn blob_get_reports_a_missing_blob() {
    let dir = tempdir().unwrap();
    let store = BlobStore::open(dir.path().join("blobs")).unwrap();
    let hash = ContentHash::of_raw_bytes(b"never stored");
    assert!(!store.contains(&hash));
    assert!(matches!(store.get(&hash), Err(BlobError::Missing(h)) if h == hash));
}

#[test]
fn blob_writes_leave_no_temporary_files_even_when_racing() {
    let dir = tempdir().unwrap();
    let store = BlobStore::open(dir.path().join("blobs")).unwrap();
    let raw = RawSource::new(vec![7u8; 200_000]);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| store.put(&raw).unwrap());
        }
    });
    let files = walk(&dir.path().join("blobs"));
    assert_eq!(files.len(), 1, "racing writers of the same bytes produce one blob: {files:?}");
    assert_eq!(store.get(raw.content_hash()).unwrap().bytes(), raw.bytes());
}

#[test]
fn a_large_blob_round_trips() {
    let dir = tempdir().unwrap();
    let store = BlobStore::open(dir.path().join("blobs")).unwrap();
    let data: Vec<u8> = (0..5 * 1024 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8).collect();
    let raw = RawSource::new(data);
    store.put(&raw).unwrap();
    assert_eq!(store.get(raw.content_hash()).unwrap().bytes(), raw.bytes());
}

#[test]
fn opening_twice_keeps_existing_blobs() {
    let dir = tempdir().unwrap();
    let raw = RawSource::new(b"kept".to_vec());
    BlobStore::open(dir.path().join("blobs")).unwrap().put(&raw).unwrap();
    let again = BlobStore::open(dir.path().join("blobs")).unwrap();
    assert_eq!(again.get(raw.content_hash()).unwrap().bytes(), b"kept");
}
