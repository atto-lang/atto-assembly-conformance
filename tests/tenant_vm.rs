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

/// The programs as one guest module from each backend.
fn objects(programs: &[&[u8]]) -> [(&'static str, Vec<u8>); 2] {
    [("cranelift", atto_assembly_cranelift::compile_tenant_module(programs).unwrap()),
     ("llvm", clang().compile_tenant_module(programs).unwrap())]
}
fn clang() -> atto_assembly_llvm::Clang { atto_assembly_llvm::Clang::new("clang").unwrap() }

/// Compile the programs with each backend, link each module with the runtime and a host, and run it.
fn run(programs: &[&[u8]], source: &str) {
    for (backend, guest) in objects(programs) { run_guest(backend, &guest, source); }
}
fn run_guest(backend: &str, guest: &[u8], source: &str) {
    let runtime = PathBuf::from(env::var_os("ATTO_LLVM_SOURCE").expect("ATTO_LLVM_SOURCE")).join("src/main/cpp");
    let tests = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("guest.o"), guest).unwrap();
    let host = dir.path().join("host");
    let built = Command::new("c++")
        .args(["-std=c++17", "-O2", "-UNDEBUG", "-pthread", "-I"]).arg(&runtime)
        .arg(tests.join(source)).arg(runtime.join("oreslang/runtime/TenantVm.cpp"))
        .arg(dir.path().join("guest.o")).arg("-o").arg(&host)
        .status().unwrap();
    assert!(built.success());
    let run = Command::new(&host).output().unwrap();
    let text = String::from_utf8_lossy(&run.stdout);
    println!("{backend}: {text}");
    assert!(run.status.success() && text.starts_with("PASS"), "{backend}: {} {text}", run.status);
}

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn hostile_tenant_cannot_reach_its_neighbours() {
    // The host places each turn's input at offset 0.
    let counter = program(&[FOUR, FOUR, LOAD, ZERO, LOAD, &[2], STORE, FOUR, LOAD]);
    let peek = program(&[ZERO, LOAD, LOAD]);
    let poke = program(&[ZERO, LOAD, &[1, 0x41, 0x41, 0x41, 0x41], STORE, ZERO]);
    run(&[&counter, &peek, &poke], "tenant_vm_host.cpp");
}

/// One v4 function with two i32 locals and the host effect.
fn v4(log2: u8, body: &[&[u8]]) -> Vec<u8> {
    let mut b = vec![b'A', b'T', b'A', b'B', 4, log2, 1, 0, 2, 1, 1, 1, 1];
    for part in body { b.extend_from_slice(part); }
    b.push(255);
    b
}
fn int(n: i32) -> Vec<u8> { [&[1][..], &n.to_le_bytes()].concat() }
const ADD: &[u8] = &[2];
const SUB: &[u8] = &[3];
const EQ: &[u8] = &[17];
const IF: &[u8] = &[0x23];
const ELSE: &[u8] = &[0x24];
const END: &[u8] = &[0x25];
const LOOP: &[u8] = &[0x27];
const BREAK_IF: &[u8] = &[0x28];
const SEND: &[u8] = &[0x41];
const STOP: &[u8] = &[0x42];
fn get(n: u8) -> [u8; 2] { [0x20, n] }
fn set(n: u8) -> [u8; 2] { [0x21, n] }
fn spawn(kind: u8) -> [u8; 2] { [0x40, kind] }

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v4_loops_and_actors_run_in_the_tenant_vm() {
    let (leaf_kind, child_kind) = (0, 1);
    let one = int(1);
    let leaf = v4(8, &[FOUR, FOUR, LOAD, ZERO, LOAD, ADD, STORE, FOUR, LOAD]);
    let child = v4(8, &[
        ZERO, LOAD, &int(42), EQ, IF,
            ZERO, &spawn(leaf_kind), &set(0),
        ELSE, END, &get(0),
    ]);
    // for i in 0..4 { total += spawn(slot i); total += send(slot i, input) }
    let fan_out = v4(8, &[
        LOOP,
            &get(0), FOUR, EQ, BREAK_IF,
            &get(1), &get(0), &spawn(child_kind), ADD,
            &get(0), ZERO, LOAD, SEND, ADD, &set(1),
            &get(0), &one, ADD, &set(0),
        END, &get(1),
    ]);
    // Needs far more steps than v3's limit of 4096.
    let sum = v4(20, &[
        ZERO, LOAD, &set(0),
        LOOP,
            &get(0), ZERO, EQ, BREAK_IF,
            &get(1), &get(0), ADD, &set(1),
            &get(0), &one, SUB, &set(0),
        END, &get(1),
    ]);
    // Input 0 spawns into slot 0, 1 sends to slot 0, and n stops slot n - 2.
    let driver = v4(8, &[
        ZERO, LOAD, ZERO, EQ, IF,
            ZERO, &spawn(leaf_kind), &set(0),
        ELSE,
            ZERO, LOAD, &one, EQ, IF,
                ZERO, &int(7), SEND, &set(0),
            ELSE,
                ZERO, LOAD, &int(2), SUB, STOP, &set(0),
            END,
        END, &get(0),
    ]);
    let peek = v4(16, &[ZERO, LOAD, LOAD]);
    let poke = v4(16, &[ZERO, LOAD, &one, STORE, ZERO]);
    let spin = v4(8, &[LOOP, ZERO, BREAK_IF, END, ZERO]);
    run(&[&leaf, &child, &fan_out, &sum, &driver, &peek, &poke, &spin], "tenant_vm_v4_host.cpp");
}

/// One v5 function with two i32 locals and the host effect. Mode 0 lets turns of one actor overlap.
fn v5(log2: u8, mode: u8, body: &[&[u8]]) -> Vec<u8> {
    let mut b = vec![b'A', b'T', b'A', b'B', 5, log2, mode, 1, 0, 2, 1, 1, 1, 1];
    for part in body { b.extend_from_slice(part); }
    b.push(255);
    b
}
const INPUT: &[u8] = &[0x43];
const ALOAD: &[u8] = &[0x50];
const ASTORE: &[u8] = &[0x51];
const AADD: &[u8] = &[0x52, 0];
const SWAP: &[u8] = &[0x52, 4];
const CAS: &[u8] = &[0x53];
const DIV: &[u8] = &[8];
const GE: &[u8] = &[25];

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v5_turns_of_one_actor_overlap_safely() {
    let one = int(1);
    let (eight, twelve) = (int(8), int(12));
    let arrive = [ZERO, &one, AADD, &set(1)].concat();
    let until = |n: i32| [LOOP, ZERO, ALOAD, &int(n), GE, BREAK_IF, END].concat();
    // Four turns wait for each other, then each replies with its own input.
    let meet = [&arrive[..], &until(4), INPUT].concat();
    // Input n adds n three ways: atomic add, compare-exchange, and a plain add under a lock.
    // Input 0 reads the sum of the three.
    let count = [
        INPUT, &set(0),
        INPUT, ZERO, EQ, IF,
            ZERO, ALOAD, FOUR, ALOAD, ADD, &twelve, LOAD, ADD, &set(1),
        ELSE,
            LOOP,
                &get(0), ZERO, EQ, BREAK_IF,
                ZERO, &one, AADD, &set(1),
                LOOP,
                    FOUR, ALOAD, &set(1),
                    FOUR, &get(1), &get(1), &one, ADD, CAS, &get(1), EQ, BREAK_IF,
                END,
                LOOP, &eight, &one, SWAP, ZERO, EQ, BREAK_IF, END,
                &twelve, &twelve, LOAD, &one, ADD, STORE,
                &eight, ZERO, ASTORE,
                &get(0), &one, SUB, &set(0),
            END,
            ZERO, &set(1),
        END, &get(1),
    ].concat();
    // One turn keeps changing an offset between legal and wild while others read through it.
    let race = [
        &int(20000)[..], &set(0),
        LOOP,
            &get(0), ZERO, EQ, BREAK_IF,
            INPUT, ZERO, EQ, IF,
                ZERO, &int(-16), STORE, ZERO, FOUR, STORE,
            ELSE,
                ZERO, LOAD, LOAD, &set(1),
            END,
            &get(0), &one, SUB, &set(0),
        END, ZERO,
    ].concat();
    // Parallel turns fight over actor slot 0.
    let leaf = [INPUT].concat();
    let slots = [
        INPUT, &set(0),
        LOOP,
            &get(0), ZERO, EQ, BREAK_IF,
            ZERO, &spawn(4), ZERO, &one, SEND, ADD, ZERO, STOP, ADD, &set(1),
            &get(0), &one, SUB, &set(0),
        END, ZERO,
    ].concat();
    // Input 0 waits for a second turn and replies 5. Input 1 is that turn, and traps.
    let trap = [
        &arrive[..], INPUT, ZERO, EQ, IF, &until(2), &int(5), &set(0),
        ELSE, &one, ZERO, DIV, &set(0), END, &get(0),
    ].concat();
    let at_input = |tail: &[&[u8]]| v5(12, 0, &[&[INPUT][..], tail].concat());
    let programs = [
        v5(8, 0, &[&meet]), v5(8, 1, &[&meet]), v5(8, 0, &[&count]), v5(8, 0, &[&race]),
        v5(8, 0, &[&leaf]), v5(8, 0, &[&slots]), v5(8, 0, &[&trap]),
        at_input(&[ALOAD]), at_input(&[&one, ASTORE, ZERO]), at_input(&[&one, AADD]), at_input(&[ZERO, ZERO, CAS]),
    ];
    let programs: Vec<&[u8]> = programs.iter().map(|p| &p[..]).collect();
    run(&programs, "tenant_vm_v5_host.cpp");
}

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn a_library_runs_only_under_the_key_of_its_programs() {
    let mine = v5(8, 0, &[INPUT, &int(1), ADD]);
    let other = v5(8, 0, &[INPUT, &int(2), ADD]);
    let clang = clang();
    let cranelift = |p: &[u8]| atto_assembly_cranelift::tenant_artifact_key(&[p]).unwrap();
    let llvm = |p: &[u8]| clang.tenant_artifact_key(&[p]);
    assert_ne!(cranelift(&mine), llvm(&mine), "each compiler has its own keys");
    let [(_, by_cranelift), (_, by_llvm)] = objects(&[&mine]);
    run_loaded("cranelift", &by_cranelift, [cranelift(&mine), cranelift(&other)]);
    run_loaded("llvm", &by_llvm, [llvm(&mine), llvm(&other)]);
}

/// Load the guest as a library, first under the wrong key and then under its own.
fn run_loaded(backend: &str, guest: &[u8], keys: [[u8; 32]; 2]) {
    let hex = |key: [u8; 32]| key.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let runtime = PathBuf::from(env::var_os("ATTO_LLVM_SOURCE").expect("ATTO_LLVM_SOURCE")).join("src/main/cpp");
    let tests = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let dir = tempfile::tempdir().unwrap();
    let (object, library, host) = (dir.path().join("guest.o"), dir.path().join("guest.so"), dir.path().join("host"));
    fs::write(&object, guest).unwrap();
    assert!(Command::new("cc").arg("-shared").arg(&object).arg("-o").arg(&library).status().unwrap().success());
    let built = Command::new("c++")
        .args(["-std=c++17", "-O2", "-UNDEBUG", "-pthread", "-I"]).arg(&runtime)
        .arg(tests.join("tenant_vm_key_host.cpp"))
        .args(["TenantVm.cpp", "TenantVmGuestLoader.cpp"].map(|f| runtime.join("oreslang/runtime").join(f)))
        .arg("-ldl").arg("-o").arg(&host)
        .status().unwrap();
    assert!(built.success());
    let run = Command::new(&host).arg(&library).args(keys.map(hex)).output().unwrap();
    let text = String::from_utf8_lossy(&run.stdout);
    println!("{backend}: {text}");
    assert!(run.status.success() && text.starts_with("PASS"), "{backend}: {} {text}", run.status);
}
