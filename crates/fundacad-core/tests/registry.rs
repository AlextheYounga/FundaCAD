//! The app and the engine agree on the built-in feature types and the document version, so both judge a file the
//! same way when deciding what this build does not know.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use fundacad_core::schema::{Feature, DOCUMENT_VERSION};

fn source(rel: &str) -> io::Result<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel);
    fs::read_to_string(path)
}

fn ts_core_feature_types() -> io::Result<BTreeSet<String>> {
    let text = source("src/types.ts")?;
    let Some(start) = text.find("const CORE_FEATURE_TYPES = {") else {
        return Err(io::Error::other("CORE_FEATURE_TYPES is missing from src/types.ts"));
    };
    let body = &text[start..];
    let Some(open) = body.find('{') else { return Err(io::Error::other("feature map has no opening brace")) };
    let Some(close) = body.find('}') else { return Err(io::Error::other("feature map has no closing brace")) };
    let body = &body[open + 1..close];
    Ok(body
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|entry| {
            let key = entry.split(':').next().unwrap_or_default().trim();
            key.trim_matches('"').to_owned()
        })
        .collect())
}

#[test]
fn the_app_and_the_engine_build_the_same_feature_types() -> io::Result<()> {
    let ts = ts_core_feature_types()?;
    let rust: BTreeSet<String> = Feature::KNOWN.iter().map(|s| (*s).to_owned()).collect();
    assert!(ts.len() > 30, "read {} types from src/types.ts", ts.len());
    assert_eq!(
        ts.difference(&rust).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "in src/types.ts CORE_FEATURE_TYPES but not in Feature::KNOWN"
    );
    assert_eq!(
        rust.difference(&ts).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "in Feature::KNOWN but not in src/types.ts CORE_FEATURE_TYPES"
    );
    Ok(())
}

#[test]
fn the_app_and_the_engine_write_the_same_document_version() -> io::Result<()> {
    let text = source("src/document/migrate.ts")?;
    let line = text
        .lines()
        .find(|l| l.starts_with("export const FORMAT_VERSION = "))
        .ok_or_else(|| io::Error::other("FORMAT_VERSION is missing from src/document/migrate.ts"))?;
    let ts: u32 = line["export const FORMAT_VERSION = ".len()..]
        .trim_end_matches(';')
        .trim()
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("FORMAT_VERSION is not a number: {e}")))?;
    assert_eq!(ts, DOCUMENT_VERSION);
    Ok(())
}
