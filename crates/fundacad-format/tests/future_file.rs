//! tests/fixtures/future/v99.funda through the readers and writers, as JSON and
//! as a .fundab holding a section of a kind this version does not read.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;
use std::process;

use fundacad_format::container::{open_document_full, write_document, WriteRequest};
use fundacad_format::fnda;
use fundacad_format::json_doc::read_json_document;
use serde_json::Value;
use std::env;
use std::fs;

const HASH: &str = "3d5f6f61f61669768c1d1bcc6e0bb057";

fn scratch(tag: &str) -> PathBuf {
    let d = env::temp_dir().join(format!("fundacad_future_{tag}_{}", process::id()));
    let _ = fs::remove_dir_all(&d);
    assert!(fs::create_dir_all(&d).is_ok(), "create test directory");
    d
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/future/v99.funda")
}

fn input() -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&fs::read_to_string(fixture())?)?)
}

fn without_geometry(mut v: Value) -> Value {
    if let Some(object) = v.as_object_mut() {
        object.remove("geometry");
    }
    v
}

#[test]
fn the_json_file_keeps_its_geometry_through_a_save() -> Result<(), Box<dyn Error>> {
    let dir = scratch("json");
    let blobs = dir.join("blobs");
    let doc = read_json_document(&fixture(), &blobs).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&doc)?, without_geometry(input()?));
    let blob = blobs.join(format!("{HASH}.bbrep"));
    assert!(blob.exists(), "the blob only w1 names is published");

    let saved = dir.join("saved.funda");
    write_document(
        &saved,
        &WriteRequest {
            document_json: &doc,
            blob_paths: &BTreeMap::from([(HASH.to_string(), blob)]),
            mesh_paths: &BTreeMap::new(),
            carried: &[],
            app: "t",
        },
    )?;
    assert_eq!(serde_json::from_str::<Value>(&fs::read_to_string(&saved)?)?, input()?);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn the_binary_sibling_keeps_its_geometry_and_its_unknown_section() -> Result<(), Box<dyn Error>> {
    let dir = scratch("binary");
    let blobs = dir.join("blobs");
    let doc = read_json_document(&fixture(), &blobs).unwrap();
    let blob = blobs.join(format!("{HASH}.bbrep"));
    let index: Vec<u8> = (0..2048u32).map(|i| (i % 241) as u8).collect();
    let info = fnda::json_to_cbor("{}").unwrap();
    let cbor = fnda::json_to_cbor(&doc).unwrap();
    let geometry = BTreeMap::from([(HASH.to_string(), blob.clone())]);
    let meshes = BTreeMap::new();
    let mut sections =
        fnda::document_sections(&info, &cbor, &fnda::SectionFiles { blobs: &geometry, meshes: &meshes, carried: &[] });
    sections.push(fnda::SectionSpec {
        kind: 9,
        name: "futureIndex".into(),
        source: fnda::Source::Bytes(&index),
        layout: fnda::SMALL_LAYOUT,
    });
    let sibling = dir.join("v99.fundab");
    fnda::write(&mut fs::File::create(&sibling)?, &sections)?;

    let (blobs_b, carry) = (dir.join("blobs_b"), dir.join("sections"));
    let opened = open_document_full(&sibling, &blobs_b, Some(&carry)).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&opened.document)?, without_geometry(input()?));
    let carried: Vec<_> = opened.carried.iter().map(|c| (c.clone(), carry.join(format!("{}.bin", c.hash)))).collect();
    let saved = dir.join("saved.fundab");
    write_document(
        &saved,
        &WriteRequest {
            document_json: &opened.document,
            blob_paths: &geometry,
            mesh_paths: &BTreeMap::new(),
            carried: &carried,
            app: "t",
        },
    )?;

    let (blobs_c, carry_c) = (dir.join("blobs_c"), dir.join("sections_c"));
    let again = open_document_full(&saved, &blobs_c, Some(&carry_c)).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&again.document)?, without_geometry(input()?));
    assert_eq!(again.carried, opened.carried);
    assert_eq!(fs::read(blobs_c.join(format!("{HASH}.bbrep"))).unwrap(), fs::read(&blob).unwrap());
    assert_eq!(fs::read(carry_c.join(format!("{}.bin", again.carried[0].hash))).unwrap(), index);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
