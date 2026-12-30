//! Includes the Rust code generated from the Lean blocks of `src/proved.rs`, but only if `proved.txt` lists it:
//! generating code accepts a proof that is missing, so what was checked is recorded there, one line for each
//! block with the hash of its Lean source and the hash of the generated code.

use std::fs;

use sha2::{Digest, Sha256};

fn main() {
    println!("cargo::rerun-if-changed=proved.txt");
    let lean = leanfran_build::Builder::new();
    lean.compile().unwrap_or_else(|e| panic!("{e}"));
    let proved = fs::read_to_string("proved.txt").expect("read proved.txt");
    let (blocks, _) = lean.scan().unwrap_or_else(|e| panic!("{e}"));
    for key in lean.block_keys(&blocks).unwrap_or_else(|e| panic!("{e}")) {
        let code = fs::read(lean.cache_dir().join(format!("{key}.rs"))).expect("read the generated code");
        let hash: String = Sha256::digest(code).iter().map(|byte| format!("{byte:02x}")).collect();
        assert!(proved.lines().any(|line| line == format!("{key} {hash}")), "the Lean block {key} is not proved (see src/proved.rs)");
    }
}
