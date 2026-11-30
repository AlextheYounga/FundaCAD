//! Replays tests/vectors body_ids, face_colors, hole_standards, join_edits and handed_over, which the TypeScript
//! tests under tests/document and tests/features replay too, so the two sides cannot drift.

use std::path::Path;
use std::{error::Error, fs};

use fundacad_core::body_ids::{number, BodyIds, Event};
use fundacad_core::face_colors::{decode, decode_value, dominant, encode};
use fundacad_core::schema::FaceColorRuns;
use indexmap::IndexMap;
use serde_json::Value;

fn vectors(name: &str) -> Result<Value, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/vectors").join(name);
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

fn colors(v: &Value) -> Result<Vec<Option<String>>, serde_json::Error> {
    serde_json::from_value(v.clone())
}

fn recorded(v: &Value) -> Option<IndexMap<String, String>> {
    match v {
        Value::Object(_) => serde_json::from_value(v.clone()).ok(),
        _ => None,
    }
}

fn events(v: &Value) -> Option<Vec<Event>> {
    v.as_array()?
        .iter()
        .map(|event| {
            Some(Event {
                key: event.get(0)?.as_str()?.to_owned(),
                inherit: event.get(1)?.as_str().map(str::to_owned),
                id: event.get(2)?.as_str()?.to_owned(),
            })
        })
        .collect()
}

#[test]
fn body_ids() {
    let v = vectors("body_ids.json").unwrap();
    for pair in v["number"].as_array().expect("number") {
        assert_eq!(Some(number(pair[0].as_str().expect("id"))), pair[1].as_u64(), "{pair}");
    }
    for s in v["sessions"].as_array().expect("sessions") {
        let name = s["name"].as_str().expect("name");
        let mut ids = BodyIds::new(recorded(&s["recorded"]));
        for (step, want) in s["steps"].as_array().expect("steps").iter().zip(s["results"].as_array().expect("results"))
        {
            let arg = step[1].as_str();
            let got = match step[0].as_str().expect("op") {
                "start" => {
                    ids.start_feature(arg.expect("feature"));
                    continue;
                }
                "key" => {
                    let k = ids.key(None);
                    let id = ids.assign(&k, None);
                    (k, id)
                }
                "keyNode" => {
                    let k = ids.key(arg);
                    let id = ids.assign(&k, None);
                    (k, id)
                }
                "keyInherit" => {
                    let k = ids.key(None);
                    let id = ids.assign(&k, arg);
                    (k, id)
                }
                other => panic!("{name}: step {other}"),
            };
            assert_eq!(
                (got.0.as_str(), got.1.as_str()),
                (want[0].as_str().expect("k"), want[1].as_str().expect("id")),
                "{name}"
            );
        }
        assert_eq!(ids.events(), events(&s["events"]).unwrap().as_slice(), "{name}");
        let map: IndexMap<String, String> = serde_json::from_value(s["resultingMap"].clone()).expect("map");
        assert_eq!(ids.resulting_map(), map, "{name}");
    }
    for r in v["restore"].as_array().expect("restore") {
        let mut ids = BodyIds::new(recorded(&r["recorded"]));
        assert_eq!(Some(ids.restore(&events(&r["events"]).unwrap())), r["expect"].as_bool(), "{}", r["name"]);
    }
}

#[test]
fn face_colors() {
    let v = vectors("face_colors.json").unwrap();
    for c in v["encode"].as_array().expect("encode") {
        let list = colors(&c["colors"]).unwrap();
        let packed = encode(&list);
        assert_eq!(serde_json::to_value(&packed).expect("json"), c["packed"], "{}", c["name"]);
        if let Some(p) = &packed {
            assert_eq!(decode(Some(p), list.len()), list, "{}", c["name"]);
        }
    }
    for c in v["decode"].as_array().expect("decode") {
        let count = usize::try_from(c["count"].as_u64().expect("count")).expect("fits");
        let want = colors(&c["colors"]).unwrap();
        assert_eq!(decode_value(Some(&c["packed"]), count), want, "{}", c["packed"]);
        if let Ok(typed) = serde_json::from_value::<FaceColorRuns>(c["packed"].clone()) {
            assert_eq!(decode(Some(&typed), count), want, "{}", c["packed"]);
        }
    }
    for c in v["dominant"].as_array().expect("dominant") {
        assert_eq!(
            dominant(&colors(&c["colors"]).unwrap()),
            c["dominant"].as_str().map(str::to_owned),
            "{}",
            c["colors"]
        );
    }
}

#[test]
fn hole_standards() {
    use fundacad_core::hole_standards::{clearance, counterbore, countersink, insert, tap_drill, SIZES};
    let v = vectors("hole_standards.json").unwrap();
    let row = |table: &str, size: &str| -> Option<Vec<f64>> {
        match &v[table][size] {
            Value::Null => None,
            Value::Array(a) => Some(a.iter().map(|x| x.as_f64().expect("number")).collect()),
            x => Some(vec![x.as_f64().expect("number")]),
        }
    };
    for table in ["CLEARANCE", "TAP_DRILL", "COUNTERBORE", "COUNTERSINK", "INSERT"] {
        for size in v[table].as_object().expect(table).keys() {
            assert!(SIZES.contains(&size.as_str()), "{table} {size} is not a size the engine knows");
        }
    }
    for size in SIZES {
        assert_eq!(clearance(size).map(|r| r.to_vec()), row("CLEARANCE", size), "CLEARANCE {size}");
        assert_eq!(tap_drill(size).map(|r| vec![r]), row("TAP_DRILL", size), "TAP_DRILL {size}");
        assert_eq!(counterbore(size).map(|r| r.to_vec()), row("COUNTERBORE", size), "COUNTERBORE {size}");
        assert_eq!(countersink(size).map(|r| vec![r]), row("COUNTERSINK", size), "COUNTERSINK {size}");
        assert_eq!(insert(size).map(|r| r.to_vec()), row("INSERT", size), "INSERT {size}");
    }
}

#[test]
fn join_edits() {
    use fundacad_core::body_ids::{forget_feature, join_went_stale};
    let v = vectors("join_edits.json").unwrap();
    for c in v["stale"].as_array().expect("stale") {
        let before = (!c["before"].is_null()).then_some(&c["before"]);
        assert_eq!(join_went_stale(before, &c["after"]), c["stale"] == true, "{}", c["name"]);
    }
    let f = &v["forget"];
    let mut map = f["map"].as_object().expect("map").clone();
    assert!(forget_feature(&mut map, f["feature"].as_str().expect("feature")));
    assert_eq!(Value::Object(map.clone()), f["left"]);
    assert!(!forget_feature(&mut map, f["feature"].as_str().expect("feature")));
}

#[test]
fn handed_over() {
    use fundacad_core::body_ids::ensure_map;
    let v = vectors("handed_over.json").unwrap();
    for c in v["cases"].as_array().expect("cases") {
        let mut doc = c["document"].as_object().expect("document").clone();
        assert_eq!(ensure_map(&mut doc), c["filled"] == true, "{}", c["name"]);
        assert_eq!(doc["bodyIds"], c["bodyIds"], "{}", c["name"]);
    }
}
