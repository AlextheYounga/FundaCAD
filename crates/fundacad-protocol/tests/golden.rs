//! Byte equality against the Python engine's `wire.py`, on the fixtures `tests/golden/gen_golden.py` wrote from the
//! Python encoders on the legacy branch.

use fundacad_protocol::body::{Edge, FullBody, JobResult, MeshResult, WireBody};
use fundacad_protocol::stream::{send_reply, stream_reply, CancelToken, ReplyOptions, SendRequest, StreamRequest};
use fundacad_protocol::{envelope, frame, pyjson, stdio, Limits, Message};
use serde_json::{Map, Value};
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden")
}

fn required<T: Default>(value: Option<T>, context: &str) -> T {
    assert!(value.is_some(), "missing or invalid {context}");
    value.unwrap_or_default()
}

fn f32_value(value: f64) -> f32 {
    // The fixture contains f32 protocol values encoded as JSON numbers.
    #[expect(clippy::cast_possible_truncation)]
    {
        value as f32
    }
}

fn load_json(name: &str) -> Value {
    let text = fs::read_to_string(golden_dir().join(name));
    assert!(text.is_ok(), "could not read {name}: {:?}", text.as_ref().err());
    let parsed = text.ok().and_then(|text| serde_json::from_str(&text).ok());
    required(parsed, "golden JSON")
}

fn f32s(v: &Value) -> Vec<f32> {
    required(v.as_array().cloned(), "f32 array").iter().map(|x| f32_value(required(x.as_f64(), "f32 value"))).collect()
}

fn u32s(v: &Value) -> Vec<u32> {
    required(v.as_array().cloned(), "u32 array")
        .iter()
        .map(|x| required(x.as_u64().and_then(|n| u32::try_from(n).ok()), "u32 value"))
        .collect()
}

fn body_from_json(m: &Map<String, Value>) -> WireBody {
    if pyjson::truthy(m.get("unchanged")) {
        return WireBody::Stub(m.clone());
    }
    let edges = m
        .get("edges")
        .and_then(Value::as_array)
        .map(|es| {
            es.iter()
                .map(|e| Edge {
                    points: required(e.get("points").and_then(Value::as_array).cloned(), "edge points")
                        .iter()
                        .map(|p| {
                            let p = f32s(p);
                            [
                                p.first().copied().unwrap_or_default(),
                                p.get(1).copied().unwrap_or_default(),
                                p.get(2).copied().unwrap_or_default(),
                            ]
                        })
                        .collect(),
                    smooth: pyjson::truthy(e.get("smooth")),
                    curvature: e
                        .get("curvature")
                        .and_then(Value::as_array)
                        .and_then(|k| Some([f32_value(k.first()?.as_f64()?), f32_value(k.get(1)?.as_f64()?)])),
                })
                .collect()
        })
        .unwrap_or_default();
    WireBody::Full(FullBody {
        fields: m.clone(),
        positions: f32s(&m["positions"]),
        normals: m.get("normals").map(f32s),
        indices: u32s(&m["indices"]),
        face_ids: u32s(&m["faceIds"]),
        edges,
    })
}

fn result_from_json(v: &Value) -> JobResult {
    let m = required(v.as_object().cloned(), "result object");
    match m.get("bodies").and_then(Value::as_array) {
        Some(bodies) => {
            let bodies =
                bodies.iter().map(|body| body_from_json(&required(body.as_object().cloned(), "body object"))).collect();
            JobResult::Mesh(MeshResult { fields: m, bodies })
        }
        None => JobResult::Json(m),
    }
}

fn run_case(case: &Value) -> Vec<Message> {
    let id = case["id"].clone();
    let text = |s: String| vec![Message::Text(s)];
    let mut limits = Limits::default();
    if let Some(l) = case.get("limits") {
        if let Some(n) = l.get("max_frame").and_then(Value::as_u64) {
            limits.max_frame = required(usize::try_from(n).ok(), "max frame size");
        }
        if let Some(n) = l.get("chunk_target").and_then(Value::as_u64) {
            limits.chunk_target = required(usize::try_from(n).ok(), "chunk target");
        }
    }
    match required(case["kind"].as_str(), "case kind") {
        "reply_for" => text(envelope::reply_for(&id, &required(case["result"].as_object().cloned(), "reply result"))),
        "err" => {
            let fid = case.get("feature_id").filter(|v| !v.is_null());
            text(envelope::err(&id, required(case["message"].as_str(), "error message"), fid))
        }
        "building" => {
            let f = &case["frame"];
            text(envelope::building(
                &id,
                required(f[0].as_i64(), "building feature"),
                required(f[1].as_i64(), "meshed count"),
                required(f[2].as_i64(), "mesh total"),
            ))
        }
        "importing" => {
            let f = &case["frame"];
            text(envelope::importing(
                &id,
                required(f[0].as_i64(), "import phase"),
                required(f[1].as_str(), "import label"),
                required(f[2].as_i64(), "import percentage"),
            ))
        }
        "send_reply" => {
            let opts = ReplyOptions {
                binary: required(case["binary"].as_bool(), "binary option"),
                chunked: required(case["chunked"].as_bool(), "chunked option"),
            };
            let result = result_from_json(&case["result"]);
            let token = CancelToken::new();
            let cancel_after = case.get("cancel_after").and_then(Value::as_u64);
            let reply = match (&result, case.get("sid").and_then(Value::as_str)) {
                // The sid is random in both encoders, the fixture pins it.
                (JobResult::Mesh(m), Some(sid)) if opts.binary && opts.chunked => {
                    let n = m.bodies.len();
                    match stream_reply(StreamRequest {
                        id: id.clone(),
                        result: m.clone(),
                        sid: sid.to_string(),
                        cancel: Some(token.clone()),
                        limits,
                    }) {
                        Ok(r) => r,
                        Err(over) => return text(frame::too_large_error(&id, over.size, n, &limits)),
                    }
                }
                _ => send_reply(SendRequest { id, result, options: opts, cancel: Some(token.clone()), limits }),
            };
            let mut out = Vec::new();
            for m in reply {
                out.push(m);
                if cancel_after.is_some_and(|n| out.len() as u64 >= n) {
                    token.cancel();
                }
            }
            out
        }
        other => {
            assert!(other.is_empty(), "unknown case kind {other}");
            Vec::new()
        }
    }
}

fn describe_first_difference(want: &[u8], got: &[u8]) -> String {
    let at = want.iter().zip(got).position(|(a, b)| a != b).unwrap_or(want.len().min(got.len()));
    let lo = at.saturating_sub(40);
    format!(
        "differs at byte {at} (want {} bytes, got {})\nwant: {:?}\n got: {:?}",
        want.len(),
        got.len(),
        String::from_utf8_lossy(&want[lo..(at + 60).min(want.len())]),
        String::from_utf8_lossy(&got[lo..(at + 60).min(got.len())]),
    )
}

#[test]
fn replies_match_wire_py_byte_for_byte() {
    let inputs = load_json("inputs.json");
    let cases = inputs["cases"].as_array().unwrap();
    assert!(cases.len() >= 15);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let want = fs::read(golden_dir().join(format!("{name}.bin"))).unwrap();
        let mut got = Vec::new();
        for m in run_case(case) {
            stdio::write_message(&mut got, &m).unwrap();
        }
        assert!(want == got, "case {name}: {}", describe_first_difference(&want, &got));

        // The Python-written framing reads back through the Rust reader too.
        let mut cur = Cursor::new(&want);
        let mut n = 0;
        while let Some(m) = stdio::read_message(&mut cur).unwrap() {
            assert!(stdio::message_id(&m).is_some() || case["id"].is_null(), "case {name}: no id");
            n += 1;
        }
        assert!(n >= 1);
    }
}

#[test]
fn float_repr_matches_python() {
    let vectors = load_json("vectors.json");
    for v in vectors["floats"].as_array().unwrap() {
        let bits = u64::from_str_radix(v["bits"].as_str().unwrap(), 16).unwrap();
        let mut s = String::new();
        pyjson::write_float(&mut s, f64::from_bits(bits));
        assert_eq!(s, v["repr"].as_str().unwrap(), "bits {bits:016x}");
    }
}

#[test]
fn size_text_matches_sysmem_describe() {
    let vectors = load_json("vectors.json");
    for v in vectors["sizes"].as_array().unwrap() {
        let n = usize::try_from(v["n"].as_u64().unwrap()).unwrap();
        assert_eq!(frame::describe_size(n), v["text"].as_str().unwrap(), "{n} bytes");
    }
}
