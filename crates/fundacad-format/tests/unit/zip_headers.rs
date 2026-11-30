//! A streaming reader walks the local file headers and this reader walks the central directory, so an archive where
//! the two disagree on a name shows each of them a different document. Such an archive is refused.

use fundacad_format::container::*;
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

const LOCAL: &[u8; 4] = b"PK\x03\x04";
const LOCAL_NAME_AT: usize = 30;
const CENTRAL: &[u8; 4] = b"PK\x01\x02";
const CENTRAL_NAME_AT: usize = 46;
const DAMAGED: &str = "This document is damaged and cannot be opened.";

fn scratch(tag: &str) -> PathBuf {
    let mut b = [0u8; 8];
    assert!(getrandom::getrandom(&mut b).is_ok(), "obtain test randomness");
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let d = env::temp_dir().join(format!("fundacad_zip_headers_{tag}_{hex}"));
    assert!(fs::create_dir_all(&d).is_ok(), "create test directory");
    d
}

fn zip4_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/containers/zip4.funda")
}

fn blob_bytes() -> Vec<u8> {
    b"zip 4 wrote this blob ".repeat(64)
}

fn doc_json(hash: &str) -> String {
    format!(r#"{{"version":5,"features":[{{"type":"import","geom":"{hash}"}}]}}"#)
}

const DECOY_DOC: &[u8] = br#"{"version":5,"features":[]}"#;

/// One blob and one mesh whose entry `mesh/abcd.bin` is as long as `document.json`.
fn written(dir: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let data = blob_bytes();
    let blob = dir.join("a.bin");
    assert!(fs::write(&blob, &data).is_ok(), "write test fixture");
    let mesh = dir.join("m.bin");
    assert!(fs::write(&mesh, DECOY_DOC).is_ok(), "write test fixture");
    let blobs = BTreeMap::from([(hash_bytes(&data), blob)]);
    let meshes = BTreeMap::from([("abcd".to_string(), mesh)]);
    let dest = dir.join("part.funda");
    write_zip_container(
        &dest,
        &WriteRequest {
            document_json: &doc_json(&hash_bytes(&data)),
            blob_paths: &blobs,
            mesh_paths: &meshes,
            carried: &[],
            app: "test",
        },
    )?;
    Ok(dest)
}

struct ZipName<'a> {
    signature: &'a [u8; 4],
    offset: usize,
    from: &'a str,
    to: &'a str,
}

fn rename(bytes: &mut [u8], name: ZipName<'_>) {
    let ZipName { signature, offset: name_at, from, to } = name;
    assert_eq!(from.len(), to.len(), "a rename in place keeps every offset");
    let at = (0..bytes.len() - name_at - from.len())
        .find(|&p| &bytes[p..p + 4] == signature && &bytes[p + name_at..p + name_at + from.len()] == from.as_bytes())
        .unwrap_or_else(|| panic!("no record names {from}"));
    bytes[at + name_at..at + name_at + to.len()].copy_from_slice(to.as_bytes());
}

#[test]
fn a_local_header_naming_another_file_than_the_central_directory_is_refused() -> Result<(), Box<dyn Error>> {
    let dir = scratch("renamed");
    let path = written(&dir)?;
    let mut bytes = fs::read(&path).unwrap();
    rename(&mut bytes, ZipName { signature: LOCAL, offset: LOCAL_NAME_AT, from: "document.json", to: "decoyent.json" });
    assert!(fs::write(&path, &bytes).is_ok(), "write test fixture");

    let opened = read_container(&path, &dir.join("blobs"));
    assert_eq!(opened.map(|(doc, _)| doc), Err(DAMAGED.to_string()));
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// Two central directory entries named `document.json`: a streaming reader takes the first, a lookup by name may take
/// the second.
#[test]
fn a_second_entry_under_the_document_name_is_refused() -> Result<(), Box<dyn Error>> {
    let dir = scratch("twice");
    let path = written(&dir)?;
    let mut bytes = fs::read(&path).unwrap();
    rename(&mut bytes, ZipName { signature: LOCAL, offset: LOCAL_NAME_AT, from: "mesh/abcd.bin", to: "document.json" });
    rename(
        &mut bytes,
        ZipName { signature: CENTRAL, offset: CENTRAL_NAME_AT, from: "mesh/abcd.bin", to: "document.json" },
    );
    assert!(fs::write(&path, &bytes).is_ok(), "write test fixture");

    let opened = read_container(&path, &dir.join("blobs"));
    assert_eq!(opened.map(|(doc, _)| doc), Err(DAMAGED.to_string()));
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// Every container saved before the move to zip 9 was written by zip 4, and the header checks must still open it.
#[test]
fn a_container_zip_4_wrote_still_opens() {
    let dir = scratch("zip4");
    let (doc, manifest) = read_container(&zip4_fixture(), &dir.join("blobs")).unwrap();
    let h = hash_bytes(&blob_bytes());
    assert_eq!(doc, doc_json(&h));
    assert_eq!(manifest.blobs.len(), 1);
    assert_eq!(fs::read(dir.join("blobs").join(format!("{h}.bbrep"))).unwrap(), blob_bytes());
    assert!(!dir.join("meshes").exists(), "an open extracts no mesh");
    let _ = fs::remove_dir_all(&dir);
}
