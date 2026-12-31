//! Runs AttoAssembly in the TenantVm runtime. Set ATTO_LLVM_SOURCE to an atto-source.llvm checkout.
use std::{env, fs, path::PathBuf, process::Command};

fn program(body: &[&[u8]]) -> Vec<u8> {
    let mut b = b"ATAB\x03\x01\0\0\x01\0".to_vec();
    for part in body { b.extend_from_slice(part); }
    b.push(255);
    b
}
const ZERO: &[u8] = &[1, 0, 0, 0, 0];
const FOUR: &[u8] = &[1, 4, 0, 0, 0];
const LOAD: &[u8] = &[0x30];
const STORE: &[u8] = &[0x31];

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn hostile_tenant_cannot_reach_its_neighbours() {
    let runtime = PathBuf::from(env::var_os("ATTO_LLVM_SOURCE").expect("ATTO_LLVM_SOURCE")).join("src/main/cpp");
    // The host places each turn's input at offset 0.
    let counter = program(&[FOUR, FOUR, LOAD, ZERO, LOAD, &[2], STORE, FOUR, LOAD]);
    let peek = program(&[ZERO, LOAD, LOAD]);
    let poke = program(&[ZERO, LOAD, &[1, 0x41, 0x41, 0x41, 0x41], STORE, ZERO]);
    let dir = tempfile::tempdir().unwrap();
    let object = atto_assembly_cranelift::compile_tenant_module(&[&counter, &peek, &poke]).unwrap();
    fs::write(dir.path().join("guest.o"), object).unwrap();
    let host = dir.path().join("host");
    let built = Command::new("c++")
        .args(["-std=c++17", "-O2", "-UNDEBUG", "-pthread", "-I"]).arg(&runtime)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tenant_vm_host.cpp"))
        .arg(runtime.join("oreslang/runtime/TenantVm.cpp"))
        .arg(dir.path().join("guest.o")).arg("-o").arg(&host)
        .status().unwrap();
    assert!(built.success());
    let run = Command::new(&host).output().unwrap();
    let text = String::from_utf8_lossy(&run.stdout);
    println!("{text}");
    assert!(run.status.success() && text.starts_with("PASS"), "{} {text}", run.status);
}
