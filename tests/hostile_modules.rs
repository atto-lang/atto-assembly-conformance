//! No module that the validator accepts may keep a compiler busy for long.
use atto_assembly_validator::structured::{plan_tenant, plan_tenant_module, KEPT_TAIL_STEPS, SLOT_STEPS, TAKE_STEPS};
use std::time::{Duration, Instant};

/// Several times what the slowest body takes on a busy laptop. Without the limits of the validator some bodies took minutes.
const SOON: Duration = Duration::from_secs(20);

const INT: [u8; 5] = [1, 1, 0, 0, 0];
const LONG: [u8; 9] = [0x60, 1, 0, 0, 0, 0, 0, 0, 0];
/// Puts a result into the local of its type.
fn int(code: &[u8]) -> Vec<u8> { [code, &[0x21, 0]].concat() }
fn long(code: &[u8]) -> Vec<u8> { [code, &[0x21, 1]].concat() }
fn ints(n: usize, code: &[u8]) -> Vec<u8> { [&INT.repeat(n)[..], code].concat() }
fn longs(n: usize, code: &[u8]) -> Vec<u8> { [&LONG.repeat(n)[..], code].concat() }

/// Every instruction that v9 has.
fn v9() -> Vec<Vec<u8>> {
    let mut all: Vec<Vec<u8>> = (2..=26).map(|op| int(&ints(2, &[op]))).collect();
    all.extend((0x61..=0x6b).map(|op| long(&longs(2, &[op]))));
    all.extend((0x6c..=0x71).map(|op| int(&longs(2, &[op]))));
    all.extend([
        long(&ints(1, &[0x72])), int(&longs(1, &[0x73])),
        int(&longs(1, &[0x30])), [&LONG[..], &INT, &[0x31]].concat(), long(&longs(1, &[0x74])), longs(2, &[0x75]),
        long(&longs(1, &[0x76])), longs(2, &[0x77]), longs(3, &[0x78]), long(&longs(3, &[0x79])),
        long(&longs(1, &[0x48])), long(&[0x49]), longs(1, &[0x4a]), long(&[0x4b]), longs(2, &[0x4e]),
        long(&[0x54, 0, 0]), longs(1, &[0x55, 0, 0]), vec![0x56, 0x57], long(&[0x43, 0]), ints(1, &[0x46, 1]),
        int(&ints(1, &[0x42])), ints(1, &[0x44]),
        int(&[&INT[..], &LONG, &INT, &[0x41, 2, 2, 3]].concat()),
        int(&[&INT[..], &LONG, &INT, &[0x45, 0, 2, 2, 3]].concat()),
        int(&[&INT[..], &LONG, &INT, &LONG, &LONG, &[0x4c, 2, 2, 3]].concat()),
        int(&[&INT[..], &LONG, &INT, &LONG, &LONG, &[0x4d, 1, 8, 2, 2, 3]].concat()),
        ints(1, &[0x23, 0x24, 0x25]), [&[0x27][..], &INT, &[0x28, 0x25]].concat(),
    ]);
    all
}

/// A program with this turn. It may keep a tail, and it may start the two programs of `children`.
fn program(body: &[u8], replies: bool) -> Vec<u8> {
    [&b"ATAB\x09\x14\x01\x08\x00\x10"[..], &[if replies { 3 } else { 1 }, 2, 2, 3, 0, 1, 0, 2, 1, 2, 0, 1], body, &[255]].concat()
}
/// Each takes an integer and an actor to start, and the second one a tail too.
fn children() -> [Vec<u8>; 2] {
    [&[1, 2, 2, 3][..], &[2, 2, 2, 3, 8]].map(|start| [&b"ATAB\x09\x0c\x01\0\0\0\0\0"[..], start, b"\x02\0\0\0\0\xff\0\0\0\0\xff"].concat())
}

/// The program that has this instruction as often as the validator allows, with `under` values below it.
fn filled(code: &[u8], under: usize) -> Option<(Vec<u8>, usize)> {
    let replies = code.ends_with(&[0x4e]);
    let build = |n: usize| {
        let (below, drop) = (LONG.repeat(under), if under == 0 { vec![] } else { [&vec![0x61; under - 1][..], &[0x21, 1]].concat() });
        // Nothing may be on the stack where a repeat starts.
        let body = if under == 0 && n >= 32 { [&[0x26, 32][..], &code.repeat(n / 32), &[0x25], &code.repeat(n % 32)].concat() } else { code.repeat(n) };
        program(&[below, body, drop].concat(), replies)
    };
    // More of them is never allowed when fewer are not.
    let (mut good, mut bad) = (0, 16_385);
    while bad - good > 1 {
        let n = (good + bad) / 2;
        if plan_tenant(&build(n)).is_ok() { good = n; } else { bad = n; }
    }
    (good > 0).then(|| (build(good), good))
}

fn clang() -> atto_assembly_llvm::Clang { atto_assembly_llvm::Clang::new("clang").unwrap() }
/// How long each backend takes for this tenant.
fn compile(programs: &[&[u8]]) -> [Duration; 2] {
    let clang = clang();
    let time = |run: &dyn Fn() -> Result<Vec<u8>, String>| { let start = Instant::now(); run().unwrap(); start.elapsed() };
    [time(&|| atto_assembly_cranelift::compile_tenant_module(programs)), time(&|| clang.compile_tenant_module(programs))]
}

#[test]
#[ignore = "requires clang; run explicitly"]
fn the_most_of_every_instruction_compiles_soon() {
    let [plain, tail] = children();
    let (mut count, mut worst) = (0, Vec::new());
    for under in [0, 200] {
        for code in v9() {
            let Some((module, times)) = filled(&code, under) else { assert!(under > 0, "{code:x?}"); continue };
            let took = compile(&[&plain, &tail, &module]);
            assert!(took.iter().all(|t| *t < SOON), "{times} times {code:x?} with {under} values below: {took:?}");
            count += 1;
            worst.push((took[0].max(took[1]), took, times, under, code));
        }
    }
    worst.sort();
    for (_, took, times, under, code) in worst.iter().rev().take(8) { println!("{took:.2?} for {times} times {code:x?} with {under} values below"); }
    println!("PASS: {count} modules");
}

/// The three kinds of steps with a limit of their own, all at that limit in one body, and as many such programs as a tenant may have.
#[test]
#[ignore = "requires clang; run explicitly"]
fn the_slowest_tenant_compiles_in_bounded_time() {
    let [plain, tail] = children();
    let slow = [
        LONG.repeat(200), [0x56, 0x57].repeat(KEPT_TAIL_STEPS / 2), ints(1, &[0x46, 1]).repeat(SLOT_STEPS / 2), ints(1, &[0x44]).repeat(SLOT_STEPS / 2),
        long(&longs(1, &[0x48])).repeat(TAKE_STEPS), [&LONG[..], &[0x61]].concat().repeat(2_500), vec![0x61; 199], vec![0x21, 1],
    ].concat();
    let slow = program(&slow, false);
    let steps = plan_tenant(&slow).unwrap().steps.len();
    let mut all = vec![&plain[..], &tail];
    while plan_tenant_module(&[&all[..], &[&slow]].concat()).is_ok() { all.push(&slow); }
    assert!(all.len() > 10, "{steps} steps in each");
    let took = compile(&all);
    println!("PASS: {took:.2?} for {} programs of {steps} steps", all.len() - 2);
    assert!(took.iter().all(|t| *t < 10 * SOON), "{took:?}");
}
