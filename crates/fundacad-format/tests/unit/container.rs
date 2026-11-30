use fundacad_format::container::*;
use fundacad_format::fnda as fundacad_format_fnda;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;

fn tmpdir(tag: &str) -> PathBuf {
    let d = env::temp_dir().join(format!("fundacad_container_{tag}_{}", random_hex()));
    assert!(fs::create_dir_all(&d).is_ok(), "create test directory");
    d
}

fn random_hex() -> String {
    let mut b = [0u8; 16];
    assert!(getrandom::getrandom(&mut b).is_ok(), "obtain test randomness");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn blob(dir: &Path, name: &str, data: &[u8]) -> PathBuf {
    let p = dir.join(name);
    assert!(fs::write(&p, data).is_ok(), "write test fixture");
    p
}

/// The blob store is addressed by content hash, so if Rust and the Python engine ever disagree every reference
/// dangles. The Python engine's `test_blobstore.py` pins the same vectors.
#[test]
fn hash_matches_python() {
    assert_eq!(hash_bytes(b""), "cae66941d9efbd404e4d88758ea67670");
    assert_eq!(hash_bytes(b"fundacad"), "5648909c8c0ccf6096c0e672255e68a0");
    assert_eq!(hash_bytes(&[0x00u8, 0xff].repeat(8)), "2a7271a37f134cb3bfb8ff7e507e0da7");
    assert_eq!(hash_bytes(b"x").len(), 32, "blake2b-128 as hex");
}

#[test]
fn roundtrip_preserves_bytes_exactly() {
    let dir = tmpdir("rt");
    // One incompressible blob and one that deflates ~1000x, so both sides of
    // the compression path are covered.
    let a: Vec<u8> = (0..200_000u32)
        .map(|i| u8::try_from((i.wrapping_mul(2654435761) >> 24) & u32::from(u8::MAX)).unwrap_or_default())
        .collect();
    let b = vec![0u8; 500_000];
    let (ha, hb) = (hash_bytes(&a), hash_bytes(&b));

    let mut blobs = BTreeMap::new();
    blobs.insert(ha.clone(), blob(&dir, "a.bin", &a));
    blobs.insert(hb.clone(), blob(&dir, "b.bin", &b));
    let mut meshes = BTreeMap::new();
    meshes.insert("deadbeef-t0".to_string(), blob(&dir, "m.bin", b"MESHDATA".repeat(1000).as_slice()));

    let doc = format!(r#"{{"version":5,"features":[{{"type":"import","geom":"{ha}"}}]}}"#);
    let dest = dir.join("part.funda");
    write_zip_container(
        &dest,
        &WriteRequest { document_json: &doc, blob_paths: &blobs, mesh_paths: &meshes, carried: &[], app: "test" },
    )
    .unwrap();

    assert!(looks_like_container(&dest), "written file is a zip");

    // The manifest must be first AND stored, or a minimal reader needs a
    // decompressor just to learn the format version.
    {
        let mut z = zip::ZipArchive::new(File::open(&dest).unwrap()).unwrap();
        assert_eq!(z.by_index(0).unwrap().name().unwrap(), "manifest.json");
        assert_eq!(z.by_name("manifest.json").unwrap().compression(), zip::CompressionMethod::Stored);
        assert!(
            z.by_name(&format!("geom/{hb}.bbrep")).unwrap().compressed_size() < 500_000,
            "the compressible blob should actually have shrunk"
        );
    }

    let out = dir.join("blobs");
    let (got_doc, manifest) = read_container(&dest, &out).unwrap();

    assert_eq!(got_doc, doc, "document survives byte-for-byte");
    assert_eq!(manifest.container, CONTAINER_VERSION);
    assert_eq!(fs::read(out.join(format!("{ha}.bbrep"))).unwrap(), a);
    assert_eq!(fs::read(out.join(format!("{hb}.bbrep"))).unwrap(), b);
    let mut beside: Vec<_> =
        fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    beside.sort();
    assert_eq!(beside, ["a.bin", "b.bin", "blobs", "m.bin", "part.funda"], "an open writes only the blob store");

    let out2 = dir.join("blobs2");
    let (got2, _) = read_container(&dest, &out2).unwrap();
    assert_eq!(got2, doc);

    // Re-reading is idempotent, not a duplicate-write, and leaves no litter.
    read_container(&dest, &out).unwrap();
    let names: Vec<_> =
        fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    assert_eq!(names.len(), 2, "re-read did not duplicate: {names:?}");
    assert!(!names.iter().any(|n| n.contains(".tmp-")), "temp files left: {names:?}");

    let _ = fs::remove_dir_all(&dir);
}

/// The case that must never pass silently: a valid zip and manifest with wrong bytes, which nothing else in the
/// stack would notice before showing the wrong shape.
#[test]
fn tampered_geometry_is_refused_and_nothing_is_published() {
    let dir = tmpdir("tamper");
    let data = vec![7u8; 50_000];
    let h = hash_bytes(&data);
    let mut blobs = BTreeMap::new();
    blobs.insert(h.clone(), blob(&dir, "d.bin", &data));
    let good = dir.join("ok.funda");
    write_zip_container(
        &good,
        &WriteRequest {
            document_json: r#"{"version":5}"#,
            blob_paths: &blobs,
            mesh_paths: &BTreeMap::new(),
            carried: &[],
            app: "t",
        },
    )
    .unwrap();

    let tampered = dir.join("bad.funda");
    {
        let mut zin = zip::ZipArchive::new(File::open(&good).unwrap()).unwrap();
        let mut zout = zip::ZipWriter::new(File::create(&tampered).unwrap());
        let opts = SimpleFileOptions::default();
        for i in 0..zin.len() {
            let mut e = zin.by_index(i).unwrap();
            let name = e.name().unwrap().to_string();
            let mut payload = Vec::new();
            e.read_to_end(&mut payload).unwrap();
            if name.starts_with("geom/") {
                payload = vec![9u8; payload.len()]; // same size, different bytes
            }
            zout.start_file(&name, opts).unwrap();
            zout.write_all(&payload).unwrap();
        }
        zout.finish().unwrap();
    }

    let out = dir.join("blobs");
    let err = read_container(&tampered, &out).unwrap_err();
    assert!(err.contains("does not match"), "unexpected message: {err}");
    assert!(!out.join(format!("{h}.bbrep")).exists(), "a mismatching blob must never be published");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn truncated_file_is_refused_not_crashed_on() {
    let dir = tmpdir("trunc");
    let data = vec![3u8; 50_000];
    let mut blobs = BTreeMap::new();
    blobs.insert(hash_bytes(&data), blob(&dir, "d.bin", &data));
    let good = dir.join("ok.funda");
    write_zip_container(
        &good,
        &WriteRequest {
            document_json: r#"{"version":5}"#,
            blob_paths: &blobs,
            mesh_paths: &BTreeMap::new(),
            carried: &[],
            app: "t",
        },
    )
    .unwrap();

    let whole = fs::read(&good).unwrap();
    let trunc = dir.join("trunc.funda");
    assert!(fs::write(&trunc, &whole[..whole.len() / 2]).is_ok(), "write test fixture");

    assert!(read_container(&trunc, &dir.join("blobs")).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_write_leaves_the_previous_file_intact() {
    let dir = tmpdir("atomic");
    let dest = dir.join("part.funda");
    assert!(fs::write(&dest, b"PREVIOUS GOOD FILE").is_ok(), "write test fixture");

    let mut blobs = BTreeMap::new();
    blobs.insert("deadbeef".to_string(), PathBuf::from("/nonexistent/x"));
    assert!(write_zip_container(
        &dest,
        &WriteRequest {
            document_json: r#"{"version":5}"#,
            blob_paths: &blobs,
            mesh_paths: &BTreeMap::new(),
            carried: &[],
            app: "t"
        }
    )
    .is_err());

    assert_eq!(fs::read(&dest).unwrap(), b"PREVIOUS GOOD FILE");
    let litter: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(litter.is_empty(), "temp files left behind: {litter:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_newer_container_version_says_so_plainly() {
    let dir = tmpdir("newer");
    let p = dir.join("newer.funda");
    {
        let mut z = zip::ZipWriter::new(File::create(&p).unwrap());
        z.start_file("manifest.json", SimpleFileOptions::default()).unwrap();
        let m = format!(r#"{{"container":{},"hashAlg":"{}","blobs":[],"meshes":[]}}"#, CONTAINER_VERSION + 1, HASH_ALG);
        z.write_all(m.as_bytes()).unwrap();
        z.finish().unwrap();
    }
    let err = read_manifest(&p).unwrap_err();
    assert!(err.contains("Update FundaCAD"), "unexpected message: {err}");
    let _ = fs::remove_dir_all(&dir);
}

fn pretty_doc(hash: &str) -> String {
    format!("{{\n  \"version\": 9,\n  \"features\": [\n    {{\n      \"id\": \"im\",\n      \"type\": \"import\",\n      \"geom\": \"{hash}\"\n    }}\n  ]\n}}")
}

#[test]
fn extension_picks_the_format() {
    let dir = tmpdir("ext");
    let data: Vec<u8> = (0..70_000u32)
        .map(|i| u8::try_from((i.wrapping_mul(2654435761) >> 20) & u32::from(u8::MAX)).unwrap_or_default())
        .collect();
    let h = hash_bytes(&data);
    let blobs = BTreeMap::from([(h.clone(), blob(&dir, "g.bin", &data))]);
    let doc = pretty_doc(&h);

    let json = dir.join("part.funda");
    let bin = dir.join("part.FundaB");
    let meshes = BTreeMap::new();
    let request = WriteRequest { document_json: &doc, blob_paths: &blobs, mesh_paths: &meshes, carried: &[], app: "t" };
    write_document(&json, &request).unwrap();
    write_document(&bin, &request).unwrap();

    assert!(!looks_like_container(&json));
    assert!(fundacad_format_fnda::looks_like_fnda(&bin));
    let text = fs::read_to_string(&json).unwrap();
    assert!(text.starts_with(&doc[..doc.len() - 2]), "the frontend's text is kept as written");
    assert!(text.find("\"features\"").unwrap() < text.find("\"geometry\"").unwrap());
    assert!(fs::metadata(&bin).unwrap().len() < fs::metadata(&json).unwrap().len());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_legacy_plain_json_document_is_not_mistaken_for_a_container() {
    let dir = tmpdir("legacy");
    let p = dir.join("legacy.funda");
    assert!(fs::write(&p, br#"{"version": 4, "features": []}"#).is_ok(), "write test fixture");
    assert!(!looks_like_container(&p));
    assert!(read_manifest(&p).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_document_held_as_bytes_publishes_its_geometry_like_one_opened_by_path() {
    let dir = tmpdir("bytes");
    let data: Vec<u8> = (0..50_000u32)
        .map(|i| u8::try_from((i.wrapping_mul(2654435761) >> 24) & u32::from(u8::MAX)).unwrap_or_default())
        .collect();
    let h = hash_bytes(&data);
    let blobs = BTreeMap::from([(h.clone(), blob(&dir, "g.bin", &data))]);
    let doc = format!(r#"{{"version":9,"features":[{{"id":"im","type":"import","geom":"{h}"}}]}}"#);
    let meshes = BTreeMap::new();

    for (name, binary) in [("part.funda", false), ("part.fundab", true)] {
        let dest = dir.join(name);
        let request =
            WriteRequest { document_json: &doc, blob_paths: &blobs, mesh_paths: &meshes, carried: &[], app: "test" };
        write_document(&dest, &request).unwrap();
        let store = dir.join(format!("store-{name}"));
        let opened = open_document_bytes(&fs::read(&dest).unwrap(), &store, None).unwrap();
        let got: serde_json::Value = serde_json::from_str(&opened.document).unwrap();
        let want: serde_json::Value = serde_json::from_str(&doc).unwrap();
        assert_eq!(got, want, "{name}: the document without its geometry map");
        assert_eq!(opened.was_container, binary, "{name}");
        assert_eq!(fs::read(store.join(format!("{h}.bbrep"))).unwrap(), data, "{name}: geometry published");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_section_this_version_does_not_read_survives_a_save_as_fundab_only() {
    let dir = tmpdir("carried");
    let payload: Vec<u8> = (0..3000u32).map(|i| (i % 253) as u8).collect();
    let doc = r#"{"version":11,"features":[]}"#;
    let info = fundacad_format_fnda::json_to_cbor("{}").unwrap();
    let cbor = fundacad_format_fnda::json_to_cbor(doc).unwrap();
    let (b, m) = (BTreeMap::new(), BTreeMap::new());
    let mut sections = fundacad_format_fnda::document_sections(
        &info,
        &cbor,
        &fundacad_format_fnda::SectionFiles { blobs: &b, meshes: &m, carried: &[] },
    );
    sections.push(fundacad_format_fnda::SectionSpec {
        kind: 9,
        name: "futureIndex".into(),
        source: fundacad_format_fnda::Source::Bytes(&payload),
        layout: fundacad_format_fnda::SMALL_LAYOUT,
    });
    let src = dir.join("future.fundab");
    fundacad_format_fnda::write(&mut File::create(&src).unwrap(), &sections).unwrap();

    let carry = dir.join("sections");
    let opened = open_document_full(&src, &dir.join("blobs"), Some(&carry)).unwrap();
    assert_eq!(opened.carried.len(), 1);
    let carried: Vec<_> = opened.carried.iter().map(|c| (c.clone(), carry.join(format!("{}.bin", c.hash)))).collect();

    let bin = dir.join("again.fundab");
    let json = dir.join("again.funda");
    let request =
        WriteRequest { document_json: &opened.document, blob_paths: &b, mesh_paths: &m, carried: &carried, app: "t" };
    write_document(&bin, &request).unwrap();
    write_document(&json, &request).unwrap();
    let again = open_document_full(&bin, &dir.join("blobs"), Some(&dir.join("sections2"))).unwrap();
    assert_eq!(again.carried, opened.carried);
    assert_eq!(fs::read(dir.join("sections2").join(format!("{}.bin", again.carried[0].hash))).unwrap(), payload);
    assert!(open_document_full(&json, &dir.join("blobs"), Some(&carry)).unwrap().carried.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

/// A manifest hash becomes a file name in the blob store, so a row whose hash is not a digest refuses the open.
#[test]
fn a_manifest_hash_that_is_not_a_digest_refuses_the_open() {
    let dir = tmpdir("hash_row");
    let outside = blob(&dir, "outside.bbrep", b"kept as it was");
    let data = b"payload".repeat(10);
    let src = dir.join("legacy.funda");
    {
        let mut z = zip::ZipWriter::new(File::create(&src).unwrap());
        let opts = SimpleFileOptions::default();
        let manifest = Manifest {
            container: 1,
            hash_alg: HASH_ALG.to_string(),
            app: String::new(),
            blobs: vec![BlobRow { entry: "b0".into(), hash: "../outside".into(), bytes: data.len() as u64 }],
            meshes: vec![],
        };
        z.start_file("manifest.json", opts).unwrap();
        z.write_all(serde_json::to_string(&manifest).unwrap().as_bytes()).unwrap();
        z.start_file("document.json", opts).unwrap();
        z.write_all(br#"{"version":5}"#).unwrap();
        z.start_file("b0", opts).unwrap();
        z.write_all(&data).unwrap();
        z.finish().unwrap();
    }

    let store = dir.join("blobs");
    let err = read_container(&src, &store).unwrap_err();
    assert!(err.contains("damaged"), "{err}");
    assert_eq!(fs::read(&outside).unwrap(), b"kept as it was");
    let mut names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "blobs")
        .collect();
    names.sort();
    assert_eq!(names, ["legacy.funda", "outside.bbrep"], "nothing new beside the store");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn manifest_rows_that_give_one_entry_two_hashes_are_refused_before_anything_is_written() {
    let dir = tmpdir("shared_entry");
    let data = b"payload".repeat(10);
    let real = hash_bytes(&data);
    let src = dir.join("shared.funda");
    {
        let mut z = zip::ZipWriter::new(File::create(&src).unwrap());
        let opts = SimpleFileOptions::default();
        let row = |hash: String| BlobRow { entry: "b0".into(), hash, bytes: data.len() as u64 };
        let manifest = Manifest {
            container: 1,
            hash_alg: HASH_ALG.to_string(),
            app: String::new(),
            blobs: vec![row(real.clone()), row(hash_bytes(b"other bytes"))],
            meshes: vec![],
        };
        z.start_file("manifest.json", opts).unwrap();
        z.write_all(serde_json::to_string(&manifest).unwrap().as_bytes()).unwrap();
        z.start_file("document.json", opts).unwrap();
        z.write_all(br#"{"version":5}"#).unwrap();
        z.start_file("b0", opts).unwrap();
        z.write_all(&data).unwrap();
        z.finish().unwrap();
    }

    let store = dir.join("blobs");
    let err = read_container(&src, &store).unwrap_err();
    assert!(err.contains("damaged"), "{err}");
    assert!(!store.join(format!("{real}.bbrep")).exists(), "no geometry is published from a refused open");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mesh_keys_that_name_a_windows_device_are_refused_on_every_os() {
    for key in ["CON", "prn", "Aux", "NUL", "nul.anything", "COM1", "com9", "LPT1", "lpt9.bin", "COM0"] {
        assert!(!is_safe_key(key), "{key} names a device");
    }
    for key in ["CONSOLE", "COM10", "LPT", "prnt", "a1b2c3", "mesh-1_body.part", "nulx.bin"] {
        assert!(is_safe_key(key), "{key} is an ordinary name");
    }
}
