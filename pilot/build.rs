#![forbid(unsafe_code)]
use atto_assembly::structured::{self, Function, Instruction::{self,*}};
use atto_compiler::{ast::{Expr, ExprKind, BinOp, Stmt, Type}, lexer, parser::Parser};
use std::{env, fs, path::PathBuf, process::Command};

// Prove every intermediate fits i32 before selecting wrapping instructions
// for this closed subset of Atto's checked i64 arithmetic.
fn lower(expr: &Expr, code: &mut Vec<Instruction>) -> Option<i32> {
    match &expr.kind {
        ExprKind::Int(Some(n)) => {
            let n = i32::try_from(*n).ok()?;
            code.push(Const(n));
            Some(n)
        }
        ExprKind::Binary(op,a,b) => {
            let x = lower(a,code)?;
            let y = lower(b,code)?;
            let (opcode, result) = match op {
                BinOp::Add => (2,x.checked_add(y)?),
                BinOp::Sub => (3,x.checked_sub(y)?),
                BinOp::Mul => (4,x.checked_mul(y)?),
                _ => return None,
            };
            code.push(Binary(opcode));
            Some(result)
        }
        _ => None,
    }
}

fn compile(source: &str) -> Option<Vec<u8>> {
    if source.len() > 1024 { return None; }
    let tokens = lexer::lex(source).ok()?;
    if tokens.len() > 128 { return None; }
    let program = Parser::new(tokens).parse_program().ok()?;
    let [f] = program.funcs.as_slice() else { return None };
    if !program.classes.is_empty() || !program.contracts.is_empty() || !program.actors.is_empty()
        || !program.enums.is_empty() || program.actor_interface.is_some()
        || f.name != "main" || f.ret != Type::Int || !f.params.is_empty()
        || f.is_suspending || f.is_generator || f.declared_effects.is_some() { return None; }
    let [Stmt::Return(Some(expr),_)] = f.body.as_slice() else { return None };
    let mut instructions = vec![Const(0)];
    lower(expr,&mut instructions)?;
    instructions.extend([Store,Const(0),Load]);
    structured::encode(&[Function { parameters:0, locals:0, instructions }]).ok()
}

fn main() {
    assert_eq!(env::var("HOST").unwrap(),env::var("TARGET").unwrap());
    println!("cargo:rerun-if-changed=program.atto");
    for bad in ["2147483647 + 1", "7 / 0", "unknown", "true"] {
        assert!(compile(&format!("pub fnc main(): int {{ return {bad}; }}")).is_none());
    }
    let b = compile(include_str!("program.atto")).expect("unsupported Atto subset");
    assert_eq!(structured::encode(&structured::decode(&b).unwrap()).unwrap(),b);
    let obj = atto_assembly_cranelift::compile_with_limit(&b,64).unwrap();
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(dir.join("program.atab"),b).unwrap();
    fs::write(dir.join("program.o"),obj).unwrap();
    assert!(Command::new("ar").current_dir(&dir).args(["rcs","libguest.a","program.o"]).status().unwrap().success());
    println!("cargo:rustc-link-search=native={}",dir.display());
    println!("cargo:rustc-link-lib=static=guest");
}
