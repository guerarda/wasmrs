#![no_main]

use libfuzzer_sys::fuzz_target;
use wasmparser::{Validator, WasmFeatures};

fuzz_target!(|data: &[u8]| {
    let ours = match wasmrs::parse_module(data) {
        Ok(module) => wasmrs::validate_module(&module).is_ok(),
        Err(_) => false,
    };

    let features = WasmFeatures::WASM2 & !WasmFeatures::SIMD;
    let oracle = Validator::new_with_features(features)
        .validate_all(data)
        .is_ok();

    assert_eq!(ours, oracle, "validation mismatch")
});
