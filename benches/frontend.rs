//! Parse and validate throughput on real modules.
//!
//! Modules: `.wasm` in `benches/modules/`
//!
//! cargo bench --bench frontend
//! cargo bench --bench frontend -- --save-baseline before
//! cargo bench --bench frontend -- --baseline before

use std::fs;
use std::hint::black_box;
use std::path::Path;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};

const BENCHES_MODULES_PATH: &str = "benches/modules";

fn load_modules() -> Vec<(String, Vec<u8>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    let paths: Vec<_> = fs::read_dir(root.join(BENCHES_MODULES_PATH))
        .map(|entries| {
            entries
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "wasm"))
                .collect()
        })
        .unwrap_or_default();

    if paths.is_empty() {
        eprintln!("{BENCHES_MODULES_PATH} is empty");
    }

    let mut modules: Vec<_> = paths
        .into_iter()
        .map(|p| {
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            (name, fs::read(&p).unwrap())
        })
        .collect();
    modules.sort_by_key(|(_, bytes)| bytes.len());
    modules
}

fn frontend(c: &mut Criterion) {
    for (name, bytes) in load_modules() {
        // Make sure module is valid so we don't benchmark the early error
        let module =
            wasmrs::parse_module(&bytes).unwrap_or_else(|e| panic!("{name}: parse failed: {e}"));
        wasmrs::validate_module(&module)
            .unwrap_or_else(|e| panic!("{name}: validation failed: {e}"));

        let mut group = c.benchmark_group(&name);
        group.throughput(Throughput::Bytes(bytes.len() as u64));
        group.bench_function("parse", |b| {
            b.iter(|| wasmrs::parse_module(black_box(&bytes)))
        });
        group.bench_function("validate", |b| {
            b.iter(|| wasmrs::validate_module(black_box(&module)))
        });
        group.finish();
    }
}

criterion_group!(benches, frontend);
criterion_main!(benches);
