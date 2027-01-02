//! Random v7 and v8 actors with typed values, calls and kept state, and what each of their turns must give.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty { I32, I64 }
use Ty::{I32, I64};
impl Ty {
    fn tag(self) -> u8 { match self { I32 => 1, I64 => 2 } }
    pub fn bytes(self) -> usize { match self { I32 => 4, I64 => 8 } }
}

/// An i32 is held sign-extended.
#[derive(Debug, Clone)]
enum Expr {
    Const(Ty, i64), Input, Get(u8),
    /// v8. A word of the message, and whether the start step runs for the first time.
    Word(u8), First,
    Load(Ty, Box<Expr>),
    /// Opcode and operands. 2 to 26 take two i32, and 0x61 to 0x71 two i64.
    Binary(u8, Box<[Expr; 2]>),
    Extend(Box<Expr>), Narrow(Box<Expr>),
    /// A function with a lower index, and its arguments.
    Call(u8, Vec<Expr>),
}
#[derive(Debug, Clone)]
enum Stmt {
    /// v8. Calls a function with any number of results, and keeps each in a slot.
    Spread(u8, Vec<Expr>, Vec<u8>),
    Set(u8, Expr), Store(Ty, Expr, Expr), If(Expr, Vec<Stmt>, Vec<Stmt>), Repeat(u8, Vec<Stmt>), Fail,
}
/// Its slots are the parameters and then the locals.
#[derive(Debug, Clone)]
struct Function { params: usize, slots: Vec<Ty>, body: Vec<Stmt>, results: Vec<Expr>, gives: Vec<Ty> }
/// The last function is the entry. Each actor has 256 bytes of memory.
#[derive(Debug, Clone)]
pub struct Program {
    pub message: Ty,
    /// v8. How many words a message has, and how many the arguments of the start step, which is the function before the entry.
    pub words: Option<(u8, Option<u8>)>,
    kept: u16,
    functions: Vec<Function>,
}

/// What an actor keeps.
#[derive(Default)]
pub struct State {
    bytes: Vec<u8>,
    /// Whether its start step ever succeeded, and whether it did since the last restart.
    done: bool,
    begun: bool,
}

/// Word `n` of a message made from `input`.
fn word(input: i64, n: u8) -> i64 { input.wrapping_add(n.into()) }

const MEMORY: usize = 256;

/// The reply of a v7 operation on two i64, or the negated status.
pub fn binary64(op: u8, x: i64, y: i64) -> Result<i64, i32> {
    let count = || u32::try_from(y).ok().filter(|n| *n < 64).ok_or(-8);
    Ok(match op {
        0x61 => x.checked_add(y).ok_or(-2)?,
        0x62 => x.checked_sub(y).ok_or(-2)?,
        0x63 => x.checked_mul(y).ok_or(-2)?,
        0x64 | 0x65 if y == 0 => return Err(-1),
        0x64 => x.checked_div(y).ok_or(-2)?,
        0x65 => x.wrapping_rem(y),
        0x66 => x & y,
        0x67 => x | y,
        0x68 => x ^ y,
        0x69 => x << count()?,
        0x6a => x >> count()?,
        0x6b => (x as u64 >> count()?) as i64,
        0x6c => i64::from(x == y),
        0x6d => i64::from(x != y),
        0x6e => i64::from(x < y),
        0x6f => i64::from(x <= y),
        0x70 => i64::from(x > y),
        0x71 => i64::from(x >= y),
        _ => unreachable!(),
    })
}

impl Program {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = b"ATAB\x07\x08\x01".to_vec();
        if let Some((message, start)) = self.words {
            out[4] = 8;
            out.extend(self.kept.to_le_bytes());
            let shape = |words: u8| std::iter::once(words).chain((0..words).map(|_| 2));
            out.extend(shape(message));
            out.push(start.is_some().into());
            if let Some(start) = start { out.extend(shape(start)); }
        } else {
            out.push(self.message.tag());
            out.extend(self.kept.to_le_bytes());
        }
        out.push(self.functions.len() as u8);
        for f in &self.functions {
            out.extend([f.params as u8, (f.slots.len() - f.params) as u8]);
            out.extend(f.slots.iter().map(|t| t.tag()));
            if self.words.is_some() { out.push(f.gives.len() as u8); }
            out.extend(f.gives.iter().map(|t| t.tag()));
            out.push(0);
            f.body.iter().for_each(|s| s.encode(&mut out));
            f.results.iter().for_each(|e| e.encode(&mut out));
            out.push(255);
        }
        out
    }

    /// The type of the only reply of a v7 actor.
    pub fn reply(&self) -> Ty { self.functions[self.functions.len() - 1].gives[0] }

    /// One turn: the replies, or the negated trap status, and whether the turn wrote new state. `state` is what
    /// the actor keeps, and only a turn that replies changes it.
    pub fn turn(&self, input: i64, state: &mut State) -> (Result<Vec<i64>, i32>, bool) {
        self.run(self.functions.len() - 1, input, false, state)
    }

    /// Runs the start step with arguments made from `input`. Gives an error, or whether it was not the first time.
    pub fn start(&self, input: i64, state: &mut State) -> Result<bool, i32> {
        let before = state.done;
        self.run(self.functions.len() - 2, input, !before, state).0?;
        (state.done, state.begun) = (true, true);
        Ok(before)
    }
    /// Whether the start step has to run before the next message.
    pub fn starts(&self, state: &State) -> bool { matches!(self.words, Some((_, Some(_)))) && !state.begun }

    fn run(&self, function: usize, input: i64, first: bool, state: &mut State) -> (Result<Vec<i64>, i32>, bool) {
        state.bytes.resize(self.kept as usize, 0);
        let mut memory = [0; MEMORY];
        memory[..state.bytes.len()].copy_from_slice(&state.bytes);
        let mut turn = Turn { functions: &self.functions, input, first, memory };
        let reply = turn.call(function, vec![]);
        let new = &turn.memory[..state.bytes.len()];
        let wrote = *new != state.bytes[..];
        // A turn that fails restarts the actor.
        if reply.is_ok() { state.bytes.copy_from_slice(new); } else { state.begun = false; }
        (reply, wrote)
    }
}

struct Turn<'a> { functions: &'a [Function], input: i64, first: bool, memory: [u8; MEMORY] }

impl Turn<'_> {
    fn call(&mut self, index: usize, mut slots: Vec<i64>) -> Result<Vec<i64>, i32> {
        let f = &self.functions[index];
        slots.resize(f.slots.len(), 0);
        self.run(&f.body, &mut slots)?;
        f.results.iter().map(|e| self.value(e, &mut slots)).collect()
    }

    fn run(&mut self, body: &[Stmt], slots: &mut Vec<i64>) -> Result<(), i32> {
        for s in body {
            match s {
                Stmt::Spread(f, args, to) => {
                    let args = args.iter().map(|a| self.value(a, slots)).collect::<Result<_, _>>()?;
                    // The last result is stored first.
                    for (n, value) in to.iter().zip(self.call(*f as usize, args)?).rev() { slots[*n as usize] = value; }
                }
                Stmt::Set(n, e) => slots[*n as usize] = self.value(e, slots)?,
                Stmt::Store(ty, at, e) => {
                    let (at, v) = (self.value(at, slots)?, self.value(e, slots)?);
                    let at = Self::offset(*ty, at)?;
                    self.memory[at..at + ty.bytes()].copy_from_slice(&v.to_le_bytes()[..ty.bytes()]);
                }
                Stmt::If(c, yes, no) => {
                    let arm = if self.value(c, slots)? != 0 { yes } else { no };
                    self.run(arm, slots)?;
                }
                Stmt::Repeat(n, body) => for _ in 0..*n { self.run(body, slots)?; },
                Stmt::Fail => return Err(-8),
            }
        }
        Ok(())
    }

    fn offset(ty: Ty, at: i64) -> Result<usize, i32> {
        let at = at as u32 as usize;
        if at <= MEMORY - ty.bytes() { Ok(at) } else { Err(-3) }
    }

    fn value(&mut self, e: &Expr, slots: &mut Vec<i64>) -> Result<i64, i32> {
        Ok(match e {
            Expr::Const(_, n) => *n,
            Expr::Input => self.input,
            Expr::Word(n) => word(self.input, *n),
            Expr::First => self.first.into(),
            Expr::Get(n) => slots[*n as usize],
            Expr::Load(ty, at) => {
                let at = Self::offset(*ty, self.value(at, slots)?)?;
                match ty {
                    I32 => i32::from_le_bytes(self.memory[at..at + 4].try_into().unwrap()).into(),
                    I64 => i64::from_le_bytes(self.memory[at..at + 8].try_into().unwrap()),
                }
            }
            Expr::Extend(e) => self.value(e, slots)?,
            Expr::Narrow(e) => i32::try_from(self.value(e, slots)?).map_err(|_| -2)?.into(),
            Expr::Call(f, args) => {
                let args = args.iter().map(|a| self.value(a, slots)).collect::<Result<_, _>>()?;
                self.call(*f as usize, args)?[0]
            }
            Expr::Binary(op, sides) => {
                let (x, y) = (self.value(&sides[0], slots)?, self.value(&sides[1], slots)?);
                let (a, b) = (x as i32, y as i32);
                match *op {
                    2 => a.wrapping_add(b).into(),
                    4 => a.wrapping_mul(b).into(),
                    17 => i64::from(a == b),
                    19 => i64::from(a < b),
                    _ => binary64(*op, x, y)?,
                }
            }
        })
    }
}

impl Expr {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Expr::Const(I32, n) => { out.push(1); out.extend((*n as i32).to_le_bytes()); }
            Expr::Const(I64, n) => { out.push(0x60); out.extend(n.to_le_bytes()); }
            Expr::Input => out.push(0x43),
            Expr::Word(n) => out.extend([0x43, *n]),
            Expr::First => out.push(0x47),
            Expr::Get(n) => out.extend([0x20, *n]),
            Expr::Load(ty, at) => { at.encode(out); out.push(match ty { I32 => 0x30, I64 => 0x74 }); }
            Expr::Extend(e) => { e.encode(out); out.push(0x72); }
            Expr::Narrow(e) => { e.encode(out); out.push(0x73); }
            Expr::Binary(op, sides) => { sides.iter().for_each(|s| s.encode(out)); out.push(*op); }
            Expr::Call(f, args) => { args.iter().for_each(|a| a.encode(out)); out.extend([0x22, *f]); }
        }
    }
}

impl Stmt {
    fn encode(&self, out: &mut Vec<u8>) {
        let all = |body: &[Stmt], out: &mut Vec<u8>| body.iter().for_each(|s| s.encode(out));
        match self {
            Stmt::Spread(f, args, to) => {
                args.iter().for_each(|a| a.encode(out));
                out.extend([0x22, *f]);
                to.iter().rev().for_each(|n| out.extend([0x21, *n]));
            }
            Stmt::Set(n, e) => { e.encode(out); out.extend([0x21, *n]); }
            Stmt::Store(ty, at, e) => { at.encode(out); e.encode(out); out.push(match ty { I32 => 0x31, I64 => 0x75 }); }
            Stmt::If(c, yes, no) => { c.encode(out); out.push(0x23); all(yes, out); out.push(0x24); all(no, out); out.push(0x25); }
            Stmt::Repeat(n, body) => { out.extend([0x26, *n]); all(body, out); out.push(0x25); }
            Stmt::Fail => out.push(0x7f),
        }
    }
}

/// xorshift64*, so a seed always gives the same programs.
struct Random(u64);
/// What an expression may use.
struct Scope<'a> {
    message: Ty, slots: &'a [Ty], callable: &'a [Function],
    /// v8. How many words it may read, and whether it is the start step.
    words: Option<u8>, first: bool,
}

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
    fn of<T: Copy>(&mut self, all: &[T]) -> T { all[self.below(all.len())] }
    fn ty(&mut self) -> Ty { self.of(&[I32, I64, I64]) }

    fn pair(&mut self, scope: &Scope, ty: Ty, size: usize) -> Box<[Expr; 2]> {
        Box::new([self.expr(scope, ty, size - 1), self.expr(scope, ty, size - 1)])
    }

    fn expr(&mut self, scope: &Scope, ty: Ty, size: usize) -> Expr {
        if size == 0 {
            let slots: Vec<u8> = (0..scope.slots.len()).filter(|n| scope.slots[*n] == ty).map(|n| n as u8).collect();
            return match self.below(3) {
                0 if !slots.is_empty() => Expr::Get(self.of(&slots)),
                1 if scope.words.is_some_and(|n| n > 0) && ty == I64 => Expr::Word(self.below(scope.words.unwrap_or(1).into()) as u8),
                1 if scope.first && ty == I32 => Expr::First,
                1 if scope.words.is_none() && scope.message == ty => Expr::Input,
                _ if ty == I32 => Expr::Const(I32, self.of(&[0, 1, 2, -1, 13, i32::MAX.into(), i32::MIN.into()])),
                _ => Expr::Const(I64, self.of(&[0, 1, 2, -1, 7, 63, 1 << 31, 1 << 40, i64::MAX, i64::MIN])),
            };
        }
        let callable: Vec<usize> = (0..scope.callable.len()).filter(|f| scope.callable[*f].gives == [ty]).collect();
        match (self.below(8), ty) {
            (0 | 1, _) if !callable.is_empty() => {
                let f = self.of(&callable);
                let params = scope.callable[f].slots[..scope.callable[f].params].to_vec();
                Expr::Call(f as u8, params.into_iter().map(|t| self.expr(scope, t, size - 1)).collect())
            }
            // Mostly inside the memory, now and then anywhere.
            (2 | 3, _) => {
                let at = self.expr(scope, I32, size - 1);
                Expr::Load(ty, Box::new(if self.below(16) == 0 { at } else { self.inside(at) }))
            }
            (4, I64) => Expr::Extend(Box::new(self.expr(scope, I32, size - 1))),
            (4, I32) => Expr::Narrow(Box::new(Expr::Extend(Box::new(self.expr(scope, I32, size - 1))))),
            (5, I32) if self.below(4) == 0 => Expr::Narrow(Box::new(self.expr(scope, I64, size - 1))),
            (5 | 6, I32) => Expr::Binary(0x6c + self.below(6) as u8, self.pair(scope, I64, size)),
            (_, I32) => Expr::Binary(self.of(&[2, 4, 17, 19]), self.pair(scope, I32, size)),
            (_, I64) => {
                let op = 0x61 + self.below(11) as u8;
                let mut sides = self.pair(scope, I64, size);
                // Most operands are made small enough not to trap, so that most turns finish.
                if self.below(12) != 0 {
                    let low = |e: &mut Expr, mask: i64| {
                        let whole = std::mem::replace(e, Expr::Input);
                        *e = Expr::Binary(0x66, Box::new([whole, Expr::Const(I64, mask)]));
                    };
                    match op {
                        0x61..=0x63 => sides.iter_mut().for_each(|s| low(s, 0xffff)),
                        0x64 | 0x65 => {
                            let whole = std::mem::replace(&mut sides[1], Expr::Input);
                            sides[1] = Expr::Binary(0x67, Box::new([whole, Expr::Const(I64, 1)]));
                            if op == 0x64 { low(&mut sides[0], i64::MAX); }
                        }
                        0x69..=0x6b => low(&mut sides[1], 63),
                        _ => {}
                    }
                }
                Expr::Binary(op, sides)
            }
        }
    }

    /// `(at == 0) * n`, which is 0 or n.
    fn inside(&mut self, at: Expr) -> Expr {
        let n = self.of(&[4, 8, 12, 24, 61, 120, 248]);
        Expr::Binary(4, Box::new([Expr::Binary(17, Box::new([at, Expr::Const(I32, 0)])), Expr::Const(I32, n)]))
    }

    /// A call whose results all have a slot of their type.
    fn spread(&mut self, scope: &Scope) -> Option<Stmt> {
        let f = self.below(scope.callable.len().max(1));
        let called = scope.callable.get(f)?;
        let to: Option<Vec<u8>> = called.gives.iter().map(|ty| {
            let fits: Vec<u8> = (0..scope.slots.len()).filter(|n| scope.slots[*n] == *ty).map(|n| n as u8).collect();
            if fits.is_empty() { None } else { Some(self.of(&fits)) }
        }).collect();
        let args = called.slots[..called.params].iter().map(|ty| self.expr(scope, *ty, 1)).collect();
        Some(Stmt::Spread(f as u8, args, to?))
    }

    fn stmt(&mut self, scope: &Scope, size: usize) -> Stmt {
        if scope.words.is_some() && self.below(4) == 0 {
            if let Some(call) = self.spread(scope) { return call; }
        }
        match self.below(if size == 0 { 6 } else { 9 }) {
            0..=2 if !scope.slots.is_empty() => {
                let n = self.below(scope.slots.len());
                Stmt::Set(n as u8, self.expr(scope, scope.slots[n], 2))
            }
            6 | 7 => Stmt::If(self.expr(scope, I32, 1), self.block(scope, size - 1), self.block(scope, size - 1)),
            8 => Stmt::Repeat(1 + self.below(3) as u8, self.block(scope, size - 1)),
            5 if size == 0 && self.below(6) == 0 => Stmt::Fail,
            _ => {
                let (ty, at) = (self.ty(), self.expr(scope, I32, 1));
                let at = self.inside(at);
                Stmt::Store(ty, at, self.expr(scope, ty, 2))
            }
        }
    }

    /// Never empty, because a repeat must not be.
    fn block(&mut self, scope: &Scope, size: usize) -> Vec<Stmt> {
        (0..1 + self.below(2)).map(|_| self.stmt(scope, size)).collect()
    }

    fn types(&mut self, count: usize) -> Vec<Ty> { (0..count).map(|_| self.ty()).collect() }

    /// Functions may read only the words that the message and the arguments both have.
    fn words_program(&mut self) -> Program {
        let message = self.below(17) as u8;
        let start = if self.below(3) > 0 { Some(self.below(17) as u8) } else { None };
        let roots = 1 + usize::from(start.is_some());
        let count = roots + self.below(4);
        let mut functions: Vec<Function> = Vec::new();
        for i in 0..count {
            let (entry, step) = (i + 1 == count, start.is_some() && i + 2 == count);
            let params = if entry || step { 0 } else { self.below(5) };
            let many = if self.below(8) == 0 { 64 - params } else { self.below(7) };
            let slots = self.types(params + many);
            let gives = match (entry, step) {
                (true, _) => vec![I64; self.of(&[0, 1, 2, 3, 16])],
                (_, true) => vec![],
                _ => { let n = self.of(&[0, 1, 1, 1, 2, 3, 5]); self.types(n) }
            };
            let words = if entry { message } else if step { start.unwrap_or(0) } else { message.min(start.unwrap_or(16)) };
            let scope = Scope { message: I64, slots: &slots, callable: &functions[..i.min(count - roots)], words: Some(words), first: step };
            let size = if gives.len() > 3 { 1 } else { 2 };
            let (body, results) = (self.block(&scope, 1), gives.iter().map(|ty| self.expr(&scope, *ty, size)).collect());
            functions.push(Function { params, slots, body, results, gives });
        }
        Program { message: I64, words: Some((message, start)), kept: self.of(&[0, 8, 64, 256, 256]), functions }
    }

    fn program(&mut self) -> Program {
        let (message, count) = (self.ty(), 2 + self.below(4));
        let mut functions: Vec<Function> = Vec::new();
        for i in 0..count {
            let params = if i + 1 == count { 0 } else { self.below(4) };
            let slots: Vec<Ty> = (0..params + self.below(4)).map(|_| self.ty()).collect();
            let gives = self.ty();
            let scope = Scope { message, slots: &slots, callable: &functions, words: None, first: false };
            let (body, result) = (self.block(&scope, 1), self.expr(&scope, gives, 3));
            functions.push(Function { params, slots, body, results: vec![result], gives: vec![gives] });
        }
        Program { message, words: None, kept: self.of(&[0, 8, 16, 64, 128, 256, 256, 256]), functions }
    }
}

/// `count` valid programs. Those that grow past the step limit are left out.
pub fn programs(seed: u64, count: usize) -> Vec<Program> { valid(seed, count, Random::program) }
/// The same for v8.
pub fn words_programs(seed: u64, count: usize) -> Vec<Program> { valid(seed, count, Random::words_program) }

fn valid(seed: u64, count: usize, program: fn(&mut Random) -> Program) -> Vec<Program> {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut all = Vec::new();
    while all.len() < count {
        let p = program(&mut random);
        match atto_assembly_validator::validate(&p.encode()) {
            Ok(()) => all.push(p),
            Err(why) => assert!(matches!(why, "budget" | "repeat budget"), "{why}: {p:#?}"),
        }
    }
    all
}
