//! The same loops the TypeScript benchmarks run, through `serde_json::Value`.
//!
//! `Value` and not a derived struct on purpose: what `JSON.parse` answers is a
//! document whose shape nothing knew, so the comparable thing on this side is
//! the one that also builds a tree. A `#[derive(Deserialize)]` into a known
//! struct is a different program, and it is the one every "serde is faster"
//! comparison quietly uses.

use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let case = args.next().expect("a case name");
    let dir = args.next().expect("a corpus directory");
    let file = match case.as_str() {
        "parse_text" => "text.json",
        "parse_num" => "num.json",
        _ => "api.json",
    };
    let text = std::fs::read_to_string(format!("{dir}/{file}")).expect("the corpus");
    let n: usize = match case.as_str() {
        "parse_api" | "write_unknown" | "roundtrip" => 20000,
        _ => 300,
    };
    let warm = if n > 1000 { 200 } else { 10 };

    let mut sink: usize = 0;
    match case.as_str() {
        "write_unknown" => {
            let doc: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
            for _ in 0..warm {
                sink += serde_json::to_string(&doc).expect("a document").len();
            }
            let start = Instant::now();
            for _ in 0..n {
                sink += serde_json::to_string(&doc).expect("a document").len();
            }
            report(&case, start, sink, text.len());
        }
        "roundtrip" => {
            for _ in 0..warm {
                let v: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
                sink += serde_json::to_string(&v).expect("a document").len();
            }
            let start = Instant::now();
            for _ in 0..n {
                let v: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
                sink += serde_json::to_string(&v).expect("a document").len();
            }
            report(&case, start, sink, text.len());
        }
        _ => {
            for _ in 0..warm {
                let v: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
                sink += v.as_array().map_or(0, |a| a.len());
            }
            let start = Instant::now();
            for _ in 0..n {
                let v: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
                sink += v.as_array().map_or(0, |a| a.len());
            }
            report(&case, start, sink, text.len());
        }
    }
}

fn report(case: &str, start: Instant, sink: usize, len: usize) {
    println!("{case}:{}", start.elapsed().as_millis());
    println!("check:{sink}:{len}");
}
