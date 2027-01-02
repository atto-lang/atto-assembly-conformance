//! Runs AttoAssembly in the TenantVm runtime. Set ATTO_LLVM_SOURCE to an atto-source.llvm checkout.
use std::{env, fs, path::PathBuf, process::Command, sync::OnceLock};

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
    let text = host_output(guest, source, &[]);
    println!("{backend}: {text}");
    assert!(text.starts_with("PASS"), "{backend}: {text}");
}
/// The runtime, compiled once for all tests of this process. It is by far the slowest part of a host.
fn runtime_object() -> PathBuf {
    static BUILT: OnceLock<tempfile::TempDir> = OnceLock::new();
    BUILT.get_or_init(|| {
        let runtime = PathBuf::from(env::var_os("ATTO_LLVM_SOURCE").expect("ATTO_LLVM_SOURCE")).join("src/main/cpp");
        let dir = tempfile::tempdir().unwrap();
        let built = Command::new("c++").args(["-std=c++17", "-O2", "-UNDEBUG", "-pthread", "-c", "-I"]).arg(&runtime)
            .arg(runtime.join("oreslang/runtime/TenantVm.cpp")).arg("-o").arg(dir.path().join("runtime.o")).status().unwrap();
        assert!(built.success());
        dir
    }).path().join("runtime.o")
}
/// What a host linked with this guest prints. The host must succeed.
fn host_output(guest: &[u8], source: &str, args: &[String]) -> String {
    let runtime = PathBuf::from(env::var_os("ATTO_LLVM_SOURCE").expect("ATTO_LLVM_SOURCE")).join("src/main/cpp");
    let tests = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("guest.o"), guest).unwrap();
    let host = dir.path().join("host");
    let built = Command::new("c++")
        .args(["-std=c++17", "-O2", "-UNDEBUG", "-pthread", "-I"]).arg(&runtime)
        .arg(tests.join(source)).arg(runtime_object())
        .arg(dir.path().join("guest.o")).arg("-o").arg(&host)
        .status().unwrap();
    assert!(built.success());
    let run = Command::new(&host).args(args).output().unwrap();
    let text = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(run.status.success(), "{} {text}", run.status);
    text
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

#[path = "support/random_calls.rs"]
mod random_calls;

/// Random programs full of nested calls, each run as one actor over several turns. The expected
/// replies come from an evaluator that gives every call its own locals.
#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v6_calls_mean_what_a_real_call_means() {
    let inputs = [0, 1, -1, 7, i32::MIN, 12345];
    for seed in 1..=3 {
        let (programs, covered) = random_calls::programs(seed, 64);
        // Without these the comparison would prove little.
        assert!(covered.kept > 200 && covered.nested > 100, "{covered:?}");
        let mut expected = String::new();
        let mut traps = 0;
        for (kind, p) in programs.iter().enumerate() {
            let mut memory = [0u8; 256];
            for input in inputs {
                let reply = p.turn(input, &mut memory);
                traps += usize::from(reply.is_err());
                expected += &match reply {
                    Ok(v) => format!("{kind} ok {v}\n"),
                    Err(code) => format!("{kind} trap {code}\n"),
                };
            }
        }
        assert!((20..300).contains(&traps), "{traps}");
        let bytes: Vec<Vec<u8>> = programs.iter().map(|p| p.encode()).collect();
        let bytes: Vec<&[u8]> = bytes.iter().map(|b| &b[..]).collect();
        for (backend, guest) in objects(&bytes) {
            let out = host_output(&guest, "tenant_vm_calls_host.cpp", &inputs.map(|i| i.to_string()));
            for (got, want) in out.lines().zip(expected.lines()) {
                let kind: usize = want.split(' ').next().unwrap().parse().unwrap();
                assert_eq!(got, want, "{backend}, seed {seed}: {:#?}", programs[kind]);
            }
            assert_eq!(out.lines().count(), expected.lines().count());
        }
        println!("PASS: seed {seed}, 64 programs, {covered:?}, {traps} trapped turns");
    }
}

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v6_actors_can_name_only_themselves() {
    const ME: &[u8] = &[0x44];
    let (one, three) = (int(1), int(3));
    let v6 = |body: &[&[u8]]| { let mut b = v5(8, 0, body); b[4] = 6; b };
    // Input 0 reads the count. Input n counts one turn and sends itself n - 1, until that is 0.
    let countdown = v6(&[
        INPUT, ZERO, EQ, IF,
            ZERO, ALOAD, &set(0),
        ELSE,
            ZERO, &one, AADD, &set(1),
            &three, ME,
            INPUT, &one, EQ, IF, ELSE, &three, INPUT, &one, SUB, SEND, &set(1), END,
        END, &get(0),
    ]);
    // Stops itself, and replies with what the host said.
    let quits = v6(&[ZERO, ME, ZERO, STOP]);
    // A slot past the table, taken from the input.
    let wild = v6(&[INPUT, ME, ZERO]);
    run(&[&countdown, &quits, &wild], "tenant_vm_v6_host.cpp");
}

const I32: u8 = 1;
const I64: u8 = 2;
/// One v7 function with the actor effect. It has 256 bytes of memory.
fn v7(mode: u8, message: u8, kept: u16, locals: &[u8], result: u8, body: &[&[u8]]) -> Vec<u8> {
    let mut b = b"ATAB\x07\x08".to_vec();
    b.extend([mode, message]);
    b.extend(kept.to_le_bytes());
    b.extend([1, 0, locals.len() as u8]);
    b.extend(locals);
    b.extend([result, 1]);
    b.extend(body.concat());
    b.push(255);
    b
}
fn long(n: i64) -> Vec<u8> { [&[0x60][..], &n.to_le_bytes()].concat() }
const LOAD64: &[u8] = &[0x74];
const STORE64: &[u8] = &[0x75];
const EXTEND: &[u8] = &[0x72];
const NARROW: &[u8] = &[0x73];
const FAIL: &[u8] = &[0x7f];

#[path = "support/random_actors.rs"]
mod random_actors;

/// Runs each program as one actor over all inputs, with each backend, and compares the replies.
fn compare(programs: &[Vec<u8>], widths: &str, inputs: &[i64], expected: &str) {
    let bytes: Vec<&[u8]> = programs.iter().map(|b| &b[..]).collect();
    let args: Vec<String> = std::iter::once(widths.to_string()).chain(inputs.iter().map(|i| i.to_string())).collect();
    for (backend, guest) in objects(&bytes) {
        let out = host_output(&guest, "tenant_vm_actors_host.cpp", &args);
        for (n, (got, want)) in out.lines().zip(expected.lines()).enumerate() {
            assert_eq!(got, want, "{backend}, input {}: {:x?}", inputs[n % inputs.len()], programs[n / inputs.len()]);
        }
        assert_eq!(out.lines().count(), expected.lines().count());
    }
}
fn line(kind: usize, bytes: usize, reply: Result<i64, i32>) -> String {
    match reply { Ok(v) => format!("{kind} ok{bytes} {v}\n"), Err(_) => format!("{kind} restarted\n") }
}

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v7_arithmetic_is_exact_or_traps() {
    let edges = [0, 1, -1, 2, -2, 3, 62, 63, 64, i32::MAX.into(), i32::MIN.into(), 1 << 31, i32::MIN as i64 - 1, i64::MIN, i64::MIN + 1, i64::MAX];
    // The message names two of them. The table is built in memory, so that no compiler knows the operands.
    let table: Vec<u8> = (0..).zip(edges).flat_map(|(i, n)| [int(i * 8), long(n), STORE64.to_vec()].concat()).collect();
    let (sixteen, eight) = (int(16), int(8));
    let x = [INPUT, &sixteen, &[9], &eight, &[4], LOAD64].concat();
    let y = [INPUT, &sixteen, &[11], &eight, &[4], LOAD64].concat();
    let with = |result, tail: &[&[u8]]| v7(1, I32, 0, &[], result, &[&table[..], &tail.concat()]);
    let (mut programs, mut expected) = (Vec::new(), String::new());
    let inputs: Vec<i64> = (0..256).collect();
    let mut add = |program, bytes, reply: &dyn Fn(i64, i64) -> Result<i64, i32>| {
        for i in &inputs { expected += &line(programs.len(), bytes, reply(edges[*i as usize / 16], edges[*i as usize % 16])); }
        programs.push(program);
    };
    for op in 0x61..=0x71 {
        let compares = op >= 0x6c;
        add(with(if compares { I32 } else { I64 }, &[&x, &y, &[op]]), if compares { 4 } else { 8 }, &|x, y| random_actors::binary64(op, x, y));
    }
    add(with(I32, &[&x, NARROW]), 4, &|x, _| i32::try_from(x).map(i64::from).map_err(|_| -2));
    add(with(I64, &[&x, NARROW, EXTEND]), 8, &|x, _| i32::try_from(x).map(i64::from).map_err(|_| -2));
    compare(&programs, &"4".repeat(programs.len()), &inputs, &expected);
    println!("PASS: {} operations on {} pairs each", programs.len(), inputs.len());
}

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v7_wide_accesses_stay_inside() {
    let offsets = [0, 1, 247, 248, 249, 252, 255, 256, 257, 1 << 20, i32::MAX as i64, i32::MIN as i64, -1, -8];
    let peek = v7(1, I32, 256, &[], I64, &[INPUT, LOAD64]);
    let poke = v7(1, I32, 256, &[], I64, &[INPUT, &long(-1), STORE64, &int(240), LOAD64]);
    let bounds = |at: i64, v| if (0..=248).contains(&at) { Ok(v) } else { Err(-3) };
    let expected: String = offsets.map(|at| line(0, 8, bounds(at, 0))).into_iter()
        // The last seven bytes of the word at 240 change first, and then the store at 248 does not touch it.
        .chain(offsets.map(|at| line(1, 8, bounds(at, if at >= 247 { -1 << 56 } else { 0 })))).collect();
    compare(&[peek, poke], "44", &offsets, &expected);
}

/// Random typed programs full of calls, traps and kept state. The expected replies come from an evaluator
/// that gives every call its own locals, and keeps the state only if the turn replied.
#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v7_actors_mean_what_the_evaluator_says() {
    let inputs = [0, 1, -1, 7, i32::MIN.into(), 12345, i32::MAX.into(), 1, 64, 0, 3, 1000, -5, 2, 0, 77, i32::MAX.into(), -64, 9, 1, 500, 0, -2, 31];
    let (mut traps, mut changed, mut undone) = (0, 0, 0);
    for seed in 1..=4 {
        let programs = random_actors::programs(seed, 64);
        let mut expected = String::new();
        for (kind, p) in programs.iter().enumerate() {
            let mut state = random_actors::State::default();
            for input in inputs {
                let (reply, wrote) = p.turn(input, &mut state);
                traps += usize::from(reply.is_err());
                changed += usize::from(reply.is_ok() && wrote);
                undone += usize::from(reply.is_err() && wrote);
                expected += &line(kind, p.reply().bytes(), reply.map(|r| r[0]));
            }
        }
        let widths: String = programs.iter().map(|p| p.message.bytes().to_string()).collect();
        compare(&programs.iter().map(|p| p.encode()).collect::<Vec<_>>(), &widths, &inputs, &expected);
    }
    let text = format!("256 programs, {traps} trapped turns, {changed} that changed the state, and {undone} whose changes were undone");
    // Without these the comparison would prove little.
    assert!((600..3000).contains(&traps) && changed > 300 && undone > 100, "{text}");
    println!("PASS: {text}");
}

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v7_failed_turns_leave_no_trace() {
    const ME: &[u8] = &[0x44];
    let (slot, own) = (int(3), int(5));
    let add = |n: i32| [ZERO, ZERO, LOAD, &int(n), ADD, STORE].concat();
    let leaf = v7(1, I64, 8, &[], I64, &[ZERO, ZERO, LOAD64, INPUT, &[0x61], STORE64, ZERO, LOAD64]);
    // In the order of the commands in the host.
    let commands: [(i32, Vec<u8>); 11] = [
        (0, [&slot[..], &spawn(0), &set(0)].concat()),
        (1, [&slot[..], &spawn(0), &set(0), &slot, &long(5), SEND, &set(0), FAIL].concat()),
        (2, [&slot[..], &long(7), SEND, &set(0)].concat()),
        (3, [&slot[..], STOP, &set(0), FAIL].concat()),
        (4, [&slot[..], STOP, &set(0)].concat()),
        (5, [&add(1)[..], ZERO, LOAD, &set(0)].concat()),
        (6, [&add(100)[..], FAIL].concat()),
        (7, [&own[..], ME, &own, &int(5), SEND, &set(0)].concat()),
        (8, [&own[..], ME, &own, &int(5), SEND, &set(0), FAIL].concat()),
        (9, [&add(100)[..], LOOP, ZERO, BREAK_IF, END].concat()),
        (77, [&add(1000)[..], &slot, &spawn(0), &set(0)].concat()),
    ];
    let chosen: Vec<u8> = commands.iter().flat_map(|(n, body)| [INPUT, &int(*n), EQ, IF, body, ELSE, END].concat()).collect();
    let driver = v7(1, I32, 8, &[I32], I32, &[&chosen, &get(0)]);
    // Fails unless its four words agree. Then gives each of them the message, and replies with the old one.
    let word = |n: i32| [&int(n * 8)[..], LOAD64].concat();
    let agree: Vec<u8> = (1..4).flat_map(|n| [&word(0)[..], &word(n), &[0x6d], IF, FAIL, ELSE, END].concat()).collect();
    let fill: Vec<u8> = (0..4).flat_map(|n| [&int(n * 8)[..], INPUT, STORE64].concat()).collect();
    let torn = v7(1, I64, 32, &[I64], I64, &[&agree, &word(0), &set(0), &fill, &get(0)]);
    let parallel = v7(0, I32, 0, &[I32], I32, &[INPUT, &spawn(0), &set(0), INPUT, IF, FAIL, ELSE, END, &get(0)]);
    // Sends to the slot that the message names, which is empty, and replies with the number of its turns before.
    let sender = v7(1, I64, 8, &[I64], I64, &[
        INPUT, NARROW, INPUT, SEND, EXTEND, ZERO, LOAD64, &[0x61], &set(0), ZERO, &get(0), &long(1), &[0x61], STORE64, &get(0),
    ]);
    let programs: [&[u8]; 5] = [&leaf, &driver, &torn, &parallel, &sender];

    let check = |backend: &str, guest: &[u8], mode: &str| {
        let text = host_output(guest, "tenant_vm_v7_host.cpp", &[mode.to_string()]);
        println!("{backend}, {mode}: {text}");
        assert!(text.starts_with("PASS"), "{backend}, {mode}: {text}");
    };
    for (backend, guest) in objects(&programs) { check(backend, &guest, "plain"); }
    for (mode, overwrite) in [("fault", false), ("unsafe", true)] {
        check("cranelift", &atto_assembly_cranelift::compile_with_commit_fault(&programs, 77, overwrite).unwrap(), mode);
        check("llvm", &clang().compile_with_commit_fault(&programs, 77, overwrite).unwrap(), mode);
    }
    // A module that was built to fail never carries the key of a real one.
    let broken = atto_assembly_cranelift::compile_with_commit_fault(&programs, 77, false).unwrap();
    let key = atto_assembly_cranelift::tenant_artifact_key(&programs).unwrap();
    assert!(!broken.windows(32).any(|w| w == key));
    let broken = clang().compile_with_commit_fault(&programs, 77, false).unwrap();
    let key = clang().tenant_artifact_key(&programs);
    assert!(!broken.windows(32).any(|w| w == key));
}

/// A reference to an actor, in a message or in the arguments of a start step.
const ACTOR: u8 = 3;
/// The locals, the results and the body of a v8 function. It takes no parameters and has the actor effect.
type Part<'a> = (&'a [u8], &'a [u8], Vec<u8>);
/// A v8 module with 256 bytes of memory. `start` has the types of the arguments and the start step.
fn v8(mode: u8, kept: u16, message: &[u8], start: Option<(&[u8], Part)>, turn: Part) -> Vec<u8> {
    let mut b = b"ATAB\x08\x08".to_vec();
    b.push(mode);
    b.extend(kept.to_le_bytes());
    b.push(message.len() as u8);
    b.extend(message);
    b.push(start.is_some().into());
    let mut parts = vec![turn];
    if let Some((arguments, step)) = start {
        b.push(arguments.len() as u8);
        b.extend(arguments);
        parts.insert(0, step);
    }
    b.push(parts.len() as u8);
    for (locals, results, body) in parts {
        b.extend([0, locals.len() as u8]);
        b.extend([locals, &[results.len() as u8], results, &[1], &body, &[255]].concat());
    }
    b
}
fn input(n: u8) -> [u8; 2] { [0x43, n] }
/// Pop a slot, and put word `n` of the message there.
fn receive(n: u8) -> [u8; 2] { [0x46, n] }
fn send(types: &[u8]) -> Vec<u8> { [&[0x41, types.len() as u8], types].concat() }
fn start(kind: u8, types: &[u8]) -> Vec<u8> { [&[0x45, kind, types.len() as u8], types].concat() }
const FIRST: &[u8] = &[0x47];
const ADD64: &[u8] = &[0x61];
const EQ64: &[u8] = &[0x6c];
const LT64: &[u8] = &[0x6e];

#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v8_words_references_and_start_steps() {
    let add = |at: i32, what: &[u8]| [&int(at), &int(at)[..], LOAD64, what, ADD64, STORE64].concat();
    let when = |test: &[u8], then: &[u8]| [test, IF, then, ELSE, END].concat();
    let word = |at: i32| [&int(at)[..], LOAD64].concat();
    // Keeps the last number it got, how many and their sum. The smallest number asks for them.
    let log = v8(1, 24, &[I64], None, (&[], &[I64, I64, I64], [
        &[&input(0)[..], &long(i64::MIN), &[0x6d]].concat()[..], IF,
        ZERO, &input(0), STORE64, &add(8, &long(1)), &add(16, &input(0)), ELSE, END, &word(0), &word(8), &word(16),
    ].concat()));
    // Keeps a total, and how often its start step ran, in all and for the first time. Reports the total to the actor it was
    // started with. Fails on a negative number, after it changed everything.
    let (at_log, report) = (int(0), [ZERO, &word(0), &send(&[I64]), &set(0)].concat());
    let negative = when(&[&input(0)[..], &long(0), LT64].concat(), FAIL);
    let cell = v8(1, 24, &[I64], Some((&[I64, ACTOR], (&[I32], &[], [
        &at_log[..], &receive(1), &when(FIRST, &[&add(0, &input(0))[..], &add(16, &long(1))].concat()), &add(8, &long(1)), &report, &negative,
    ].concat()))), (&[I32], &[I64, I64, I64], [
        &add(0, &input(0))[..], &report, &negative, &word(0), &word(8), &word(16),
    ].concat()));
    // Slot 1 has the cell, and slot 2 the actor that the message names.
    let (own, given) = (int(1), int(2));
    let shape = [I64, I64, ACTOR];
    let begin = [&own[..], &input(1), &given, &start(1, &[I64, ACTOR]), &set(0)].concat();
    let command = |n: i64, then: &[u8]| when(&[&input(0)[..], &long(n), EQ64].concat(), then);
    let driver = v8(1, 0, &shape, None, (&[I32], &[I64], [
        &given[..], &receive(2),
        &command(0, &begin),
        &command(1, &[&own[..], &input(1), &send(&[I64]), &set(0)].concat()),
        &command(2, &[&given[..], &long(3), &long(0), &own, &send(&shape), &set(0)].concat()),
        &command(3, &[&own[..], &receive(2)].concat()),
        &command(4, &[&begin[..], &own, &input(1), &send(&[I64]), &set(0), FAIL].concat()),
        &get(0), EXTEND,
    ].concat()));
    let sixteen = [I64; 16];
    let reversed: Vec<u8> = (0..16).rev().flat_map(input).collect();
    let (reverse, parallel) = (v8(1, 0, &sixteen, None, (&[], &sixteen, reversed.clone())), v8(0, 0, &sixteen, None, (&[], &sixteen, reversed)));
    // Sends the driver the words it wants, with a number where it wants a reference.
    let forger = v8(1, 0, &[ACTOR, I64], None, (&[], &[I64], [
        &own[..], &receive(0), &own, &long(0), &long(1), &input(1), &send(&[I64, I64, I64]), EXTEND,
    ].concat()));
    let empty = v8(1, 0, &[], None, (&[], &[], vec![]));
    let opener = v8(1, 0, &[], None, (&[], &[I64], [&own[..], &long(1), &given, &start(1, &[I64, ACTOR]), EXTEND].concat()));
    let programs: [&[u8]; 8] = [&log, &cell, &driver, &reverse, &parallel, &forger, &empty, &opener];

    let check = |backend: &str, guest: &[u8], mode: &str| {
        let text = host_output(guest, "tenant_vm_v8_host.cpp", &[mode.to_string()]);
        println!("{backend}, {mode}: {text}");
        assert!(text.starts_with("PASS"), "{backend}, {mode}: {text}");
    };
    for (backend, guest) in objects(&programs) { check(backend, &guest, "plain"); }
    check("cranelift", &atto_assembly_cranelift::compile_with_commit_fault(&programs, 77, false).unwrap(), "fault");
    check("llvm", &clang().compile_with_commit_fault(&programs, 77, false).unwrap(), "fault");

    // An actor is started with what its start step takes, and only then.
    let spawns = |body: Vec<u8>| v8(1, 0, &[], None, (&[], &[I64], [body, EXTEND.to_vec()].concat()));
    for (body, good) in [
        ([&own[..], &spawn(1)].concat(), true),
        ([&own[..], &spawn(0)].concat(), false),
        ([&own[..], &long(1), &own, &start(0, &[I64, ACTOR])].concat(), true),
        ([&own[..], &long(1), &start(0, &[I64])].concat(), false),
        ([&own[..], &long(1), &long(1), &start(0, &[I64, I64])].concat(), false),
        ([&own[..], &start(1, &[])].concat(), false),
        ([&own[..], &spawn(3)].concat(), false),
        ([&own[..], &start(3, &[])].concat(), false),
    ] {
        let spawner = spawns(body.clone());
        let programs: [&[u8]; 3] = [&cell, &log, &spawner];
        assert_eq!(atto_assembly_cranelift::compile_tenant_module(&programs).is_ok(), good, "{body:x?}");
        assert_eq!(clang().compile_tenant_module(&programs).is_ok(), good, "{body:x?}");
    }
}

/// The same as for v7, with messages and replies of any number of words, functions with several results, up to 64 places, and
/// start steps. One that fails runs again before the next message, and so does every one after a restart.
#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v8_actors_mean_what_the_evaluator_says() {
    let inputs = [5, 1, -1, 7, i32::MIN.into(), 12345, 1, 64, 0, 3, 1000, -5, i64::MAX, 77, -64, 9, i64::MIN, 500, 0, -2, 31];
    let (mut replied, mut traps, mut undone, mut failed_starts, mut again) = (0, 0, 0, 0, 0);
    for seed in 1..=4 {
        let programs = random_actors::words_programs(seed, 64);
        let (mut expected, mut args) = (String::new(), Vec::new());
        for (kind, p) in programs.iter().enumerate() {
            let (words, arguments) = p.words.unwrap();
            args.push(format!("{words},{}", arguments.map_or(-1, i32::from)));
            let mut state = random_actors::State::default();
            for (n, input) in inputs.into_iter().enumerate() {
                let mut reply = Ok(vec![]);
                if p.starts(&state) {
                    match p.start(inputs[0], &mut state) { Ok(before) => again += usize::from(before), Err(why) => { failed_starts += 1; reply = Err(why); } }
                }
                if reply.is_ok() && (n > 0 || arguments.is_none()) {
                    let wrote;
                    (reply, wrote) = p.turn(input, &mut state);
                    traps += usize::from(reply.is_err());
                    undone += usize::from(reply.is_err() && wrote);
                }
                replied += usize::from(reply.is_ok());
                expected += &match reply {
                    Ok(words) => format!("{kind} ok{}\n", words.iter().map(|w| format!(" {w}")).collect::<String>()),
                    Err(_) => format!("{kind} restarted\n"),
                };
            }
        }
        args.push("--".into());
        args.extend(inputs.map(|i| i.to_string()));
        let bytes: Vec<Vec<u8>> = programs.iter().map(|p| p.encode()).collect();
        for (backend, guest) in objects(&bytes.iter().map(|b| &b[..]).collect::<Vec<_>>()) {
            let out = host_output(&guest, "tenant_vm_words_host.cpp", &args);
            for (n, (got, want)) in out.lines().zip(expected.lines()).enumerate() {
                assert_eq!(got, want, "{backend}, seed {seed}, turn {}: {:#?}", n % inputs.len(), programs[n / inputs.len()]);
            }
            assert_eq!(out.lines().count(), expected.lines().count());
        }
    }
    let text = format!("256 programs, {replied} turns that replied, {traps} that trapped, {undone} whose changes were undone, \
        {failed_starts} failed start steps, and {again} that ran again after a restart");
    // Without these the comparison would prove little.
    assert!(replied > 2000 && traps > 400 && undone > 100 && failed_starts > 200 && again > 100, "{text}");
    println!("PASS: {text}");
}

#[path = "support/random_memory.rs"]
mod random_memory;

/// Random programs that take memory, give it back, go to its end and past it, and move tails between messages, their state and
/// their replies.
#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v9_actors_mean_what_the_evaluator_says() {
    use random_memory::Gives;
    let inputs: [(i64, usize); 24] = [
        (1000, 600), (5, 64), (1, 0), (-1, 1), (7, 8), (i64::MIN, 9), (12345, 100), (1, 63), (64, 64), (0, 0), (3, 300), (1000, 17), (-5, 4096),
        (i64::MAX, 15), (77, 7), (-64, 16), (9, 5000), (500, 250), (0, 33), (-2, 127), (31, 128), (8, 20000), (255, 31), (100, 40),
    ];
    let (mut replied, mut restarted, mut refused, mut bytes_back) = (0, 0, 0, 0);
    for seed in 1..=6 {
        let programs = random_memory::programs(seed, 64);
        let (mut expected, mut args) = (Vec::new(), Vec::new());
        for (kind, p) in programs.iter().enumerate() {
            args.push(format!("{},{}", u8::from(p.message), p.start.map_or(-1, |most| i32::from(most.is_some()))));
            let mut state = random_memory::State::default();
            for (word, length) in inputs {
                let tail: Vec<u8> = (0..length).map(|n| (7 * n as u64).wrapping_add(word as u64) as u8).collect();
                expected.push(match p.send(word, &tail, &mut state) {
                    Gives::Reply(words, tail) => {
                        replied += 1;
                        bytes_back += tail.len();
                        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).chain(tail).collect();
                        format!("{kind} {}.", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
                    }
                    Gives::Refused => { refused += 1; format!("{kind} refused") }
                    Gives::Restarted => { restarted += 1; format!("{kind} restarted") }
                });
            }
        }
        args.push("--".into());
        args.extend(inputs.map(|(word, length)| format!("{word},{length}")));
        let bytes: Vec<Vec<u8>> = programs.iter().map(|p| p.encode()).collect();
        for (backend, guest) in objects(&bytes.iter().map(|b| &b[..]).collect::<Vec<_>>()) {
            let out = host_output(&guest, "tenant_vm_tails_host.cpp", &args);
            for (n, (got, want)) in out.lines().zip(&expected).enumerate() {
                assert_eq!(got, want, "{backend}, seed {seed}, turn {}: {:#?}", n % inputs.len(), programs[n / inputs.len()]);
            }
            assert_eq!(out.lines().count(), expected.len());
        }
    }
    let text = format!("384 programs, {replied} turns that replied with {bytes_back} bytes of tails, {restarted} that trapped, and {refused} messages refused");
    // Without these the comparison would prove little.
    assert!(replied > 3000 && restarted > 1000 && refused > 100 && bytes_back > 20_000, "{text}");
    println!("PASS: {text}");
}

/// Changes a few bytes of a program behind `from`, and gives the result if it is still valid and always ends.
fn damaged(program: &[u8], from: usize, random: &mut u64) -> Option<Vec<u8>> {
    use atto_assembly_validator::structured::{plan_tenant, Step};
    let mut below = |n: usize| { *random ^= *random << 13; *random ^= *random >> 7; *random ^= *random << 17; (*random >> 8) as usize % n };
    let mut b = program.to_vec();
    for _ in 0..1 + below(3) {
        let at = from + below(b.len() - from);
        match below(6) {
            0 => b[at] = below(256) as u8,
            1 => b[at] ^= 1 << below(8),
            // Most instructions of v9 are here.
            2 => b[at] = [0x20, 0x43, 0x48, 0x49, 0x4a, 0x4b, 0x54, 0x56, 0x57, 0x61, 0x62, 0x64, 0x68, 0x70, 0x72, 0x74, 0x75, 0x76, 0x77, 0x79][below(20)],
            3 => { b.remove(at); }
            4 => { let end = (at + below(20)).min(b.len()); b.drain(at..end); }
            _ => { let end = (at + below(20)).min(b.len()); let part = b[at..end].to_vec(); let to = from + below(b.len() - from); b.splice(to..to, part); }
        }
        if b.len() <= from { return None; }
    }
    let plan = plan_tenant(&b).ok()?;
    // A loop may never end, and what a message to another actor does depends on when it runs. Other tests have those.
    let plain = plan.bodies().flatten().all(|step| !step.uses_slots() && !matches!(step, Step::Loop));
    (plain && b != program).then_some(b)
}

/// Programs that no compiler wrote: valid ones with damage that the validator does not object to. Nothing says what they should
/// do, but both backends have to do the same, and the runtime has to go on.
#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn damaged_programs_do_the_same_on_both_backends() {
    let inputs: [(i64, usize); 12] = [(1000, 600), (5, 64), (1, 0), (-1, 1), (i64::MIN, 9), (64, 64), (0, 0), (-5, 4096), (i64::MAX, 15), (9, 5000), (500, 250), (255, 31)];
    let mut random = 0x9e37_79b9_7f4a_7c15;
    let (mut replied, mut restarted, mut changed) = (0, 0, 0);
    for seed in 101..=104 {
        let (mut programs, mut originals, mut args) = (Vec::new(), Vec::new(), Vec::new());
        for p in random_memory::programs(seed, 64) {
            let whole = p.encode();
            // Up to the number of functions. What comes before says what a message is, which the host has to know.
            let from = 13 + p.start.map_or(1, |most| 3 + usize::from(most.is_some())) + 1;
            let Some(b) = (0..2000).find_map(|_| damaged(&whole, from, &mut random)) else { continue };
            args.push(format!("{},{}", u8::from(p.message), p.start.map_or(-1, |most| i32::from(most.is_some()))));
            programs.push(b);
            originals.push(whole);
        }
        args.push("--".into());
        args.extend(inputs.map(|(word, length)| format!("{word},{length}")));
        let run = |programs: &[Vec<u8>]| objects(&programs.iter().map(|b| &b[..]).collect::<Vec<_>>()).map(|(_, guest)| host_output(&guest, "tenant_vm_tails_host.cpp", &args));
        let [cranelift, llvm] = run(&programs);
        for (n, (a, b)) in cranelift.lines().zip(llvm.lines()).enumerate() {
            assert_eq!(a, b, "seed {seed}, turn {}: {:02x?}", n % inputs.len(), programs[n / inputs.len()]);
        }
        assert_eq!(cranelift.lines().count(), programs.len() * inputs.len());
        assert_eq!(llvm.lines().count(), programs.len() * inputs.len());
        replied += cranelift.lines().filter(|line| line.ends_with('.')).count();
        restarted += cranelift.lines().filter(|line| line.ends_with("restarted")).count();
        let [before, _] = run(&originals);
        changed += before.lines().zip(cranelift.lines()).filter(|(a, b)| a != b).count();
    }
    let text = format!("{replied} turns that replied, {restarted} that trapped, and {changed} that did something else than before the damage");
    // Without these the comparison would prove little.
    assert!(replied > 500 && restarted > 200 && changed > 300, "{text}");
    println!("PASS: {text}");
}

const TAIL: &[u8] = &[0x4b];
const TAKE: &[u8] = &[0x48];
const USED: &[u8] = &[0x49];
const COPY: &[u8] = &[0x78];
const COMPARE: &[u8] = &[0x79];
const REPLY_TAIL: &[u8] = &[0x4e];
/// Push the offset and then the length of the tail of the state, and make these the tail of the state.
const KEPT_TAIL: &[u8] = &[0x56];
const KEEP_TAIL: &[u8] = &[0x57];
fn kept(n: u8) -> [u8; 3] { [0x54, n, 0] }
fn keep(n: u8) -> [u8; 3] { [0x55, n, 0] }
/// The log2 of the memory, the turn mode, the bytes of kept words, the log2 of the kept tail or 0, and whether messages (1) and
/// replies (2) have a tail.
type Memory = (u8, u8, u16, u8, u8);
/// The types of the arguments, the log2 of their tail, and the start step.
type Start9<'a> = (&'a [u8], u8, Part<'a>);
fn v9((memory, mode, words, tail, tails): Memory, message: &[u8], start: Option<Start9>, turn: Part) -> Vec<u8> {
    let mut b = [b"ATAB\x09", &[memory, mode][..], &words.to_le_bytes(), &[tail, tails, message.len() as u8], message].concat();
    let mut parts = vec![turn];
    if let Some((arguments, most, step)) = start {
        b.extend([&[2, arguments.len() as u8], arguments, &[most]].concat());
        parts.insert(0, step);
    } else { b.push(0); }
    b.push(parts.len() as u8);
    for (locals, results, body) in parts {
        b.extend([&[0, locals.len() as u8], locals, &[results.len() as u8], results, &[1], &body, &[255]].concat());
    }
    b
}

/// Tails in messages, arguments, replies and state, what ends at a limit, turns that overlap, and commits that fail.
#[test]
#[ignore = "requires ATTO_LLVM_SOURCE and a C++17 compiler; run explicitly"]
fn v9_tails_and_memory_of_a_turn() {
    let when = |test: &[u8], then: &[u8]| [test, IF, then, ELSE, END].concat();
    let command = |n: i64, then: &[u8]| when(&[&input(0)[..], &long(n), EQ64].concat(), then);
    let all: Vec<u8> = [&long(0)[..], TAIL].concat();
    // Counts its changes, and replies with the count and with its tail. 2 appends, 3 fails after a change, and 4 changes twice.
    let count = [&kept(0)[..], &long(1), ADD64, &keep(0)].concat();
    let put = [&all[..], KEEP_TAIL, &count].concat();
    let append = [
        KEPT_TAIL, &set(1), &set(0), &get(1), TAIL, ADD64, TAKE, &set(2), &get(2), &get(0), &get(1), COPY,
        &get(2), &get(1), ADD64, &long(0), TAIL, COPY, &get(2), &get(1), TAIL, ADD64, KEEP_TAIL, &count,
    ].concat();
    let store = v9((18, 1, 8, 16, 3), &[I64], None, (&[I64, I64, I64], &[I64], [
        &command(0, &put)[..], &command(77, &put), &command(2, &append), &command(3, &[&put[..], FAIL].concat()),
        &command(4, &[&put[..], &long(0), TAIL, &long(1), &[0x6a], KEEP_TAIL].concat()),
        KEPT_TAIL, REPLY_TAIL, &kept(0),
    ].concat()));

    // 0 sends its tail to the actor that the message names, 1 starts a child with it, 2 sends it to that child, and 3 fails after 1.
    let (own, given) = (int(1), int(2));
    let send_tail = |types: &[u8]| [&[0x4c, types.len() as u8], types].concat();
    let begin = [&own[..], &long(5), &given, &all, &[0x4d, 2, 6, 2, I64, ACTOR], &set(0)].concat();
    let relay = v9((16, 1, 0, 0, 1), &[I64, ACTOR], None, (&[I32], &[I64], [
        &given[..], &receive(1),
        &command(0, &[&given[..], &long(0), &all, &send_tail(&[I64]), &set(0)].concat()),
        &command(1, &begin),
        &command(2, &[&own[..], &input(0), &all, &send_tail(&[I64]), &set(0)].concat()),
        &command(3, &[&begin[..], &own, &input(0), &all, &send_tail(&[I64]), &set(0), FAIL].concat()),
        &get(0), EXTEND,
    ].concat()));
    // Keeps the tail it was started with, sends it on, and counts its starts. A message puts its own tail behind it, or fails.
    let child = v9((12, 1, 16, 7, 3), &[I64],
        Some((&[I64, ACTOR], 6, (&[I32], &[], [
            &when(FIRST, &[&all[..], KEEP_TAIL, &input(0), &keep(1)].concat())[..], &kept(0), &long(1), ADD64, &keep(0),
            &int(0), &receive(1), &int(0), &long(0), &all, &send_tail(&[I64]), &set(0),
        ].concat()))),
        (&[I64, I64, I64], &[I64, I64], [
            &append[..append.len() - count.len()], &command(-1, FAIL), KEPT_TAIL, REPLY_TAIL, &kept(0), &kept(1),
        ].concat()));

    // Takes 1 MiB, which has to be zero, fills it with the word, and replies with it if it is still there.
    let half = 1i64 << 19;
    let same = [&long(0)[..], &long(half), &long(half), COMPARE, &long(0), EQ64].concat();
    let fill: Vec<u8> = (3..20).flat_map(|n| [&long(1 << n)[..], &long(0), &long(1 << n), COPY].concat()).collect();
    let bad = [&long(-1)[..], &set(0)].concat();
    let unless = |test: &[u8]| [test, IF, ELSE, &bad, END].concat();
    let wide = v9((20, 0, 0, 0, 0), &[I64], None, (&[I64], &[I64], [
        &input(0)[..], &set(0), &long(2 * half), TAKE, &long(0), EQ64, IF, ELSE, &bad, END,
        &unless(&same), &unless(&[&long(0)[..], LOAD64, &long(0), EQ64].concat()),
        &[0x26, 4], &long(0), &input(0), STORE64, &fill, &unless(&same), END,
        &unless(&[&long(2 * half - 8)[..], LOAD64, &input(0), EQ64].concat()), &get(0),
    ].concat()));
    let long_reply = v9((16, 1, 0, 0, 2), &[I64], None, (&[], &[I64], [&input(0)[..], TAKE, &input(0), REPLY_TAIL, USED].concat()));
    let taker = v9((12, 1, 0, 0, 0), &[I64], None, (&[], &[I64, I64], [&long(8)[..], TAKE, &[0x4a], &input(0), TAKE, USED].concat()));
    let programs: [&[u8]; 6] = [&store, &relay, &child, &wide, &long_reply, &taker];

    let check = |backend: &str, guest: &[u8], mode: &str| {
        let text = host_output(guest, "tenant_vm_v9_host.cpp", &[mode.to_string()]);
        println!("{backend}, {mode}: {text}");
        assert!(text.starts_with("PASS"), "{backend}, {mode}: {text}");
    };
    for (backend, guest) in objects(&programs) { check(backend, &guest, "plain"); }
    check("cranelift", &atto_assembly_cranelift::compile_with_commit_fault(&programs, 77, false).unwrap(), "fault");
    check("llvm", &clang().compile_with_commit_fault(&programs, 77, false).unwrap(), "fault");

    // The limit of the tail is part of what a start step takes.
    for (most, words, good) in [(6, &[I64, ACTOR][..], true), (7, &[I64, ACTOR], false), (6, &[I64, I64], false)] {
        let given: Vec<u8> = words.iter().flat_map(|ty| if *ty == ACTOR { int(1) } else { long(1) }).collect();
        let body = [&own[..], &given, &long(0), &long(0), &[0x4d, 0, most, 2], words, EXTEND].concat();
        let spawner = v9((12, 1, 0, 0, 0), &[], None, (&[], &[I64], body));
        assert_eq!(atto_assembly_cranelift::compile_tenant_module(&[&child, &spawner]).is_ok(), good, "{most} {words:?}");
        assert_eq!(clang().compile_tenant_module(&[&child, &spawner]).is_ok(), good, "{most} {words:?}");
    }
}
