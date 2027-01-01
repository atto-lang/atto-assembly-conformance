//! Random v6 programs with nested calls, and what they must give.

#[derive(Debug, Clone)]
pub enum Expr {
    Const(i32), Input, Get(u8), Binary(u8, Box<[Expr; 2]>), Load(Box<Expr>),
    /// A function with a lower index, and its arguments.
    Call(u8, Vec<Expr>),
}
#[derive(Debug, Clone)]
pub enum Stmt { Set(u8, Expr), Store(Expr, Expr), If(Expr, Vec<Stmt>, Vec<Stmt>), Repeat(u8, Vec<Stmt>) }
#[derive(Debug, Clone)]
struct Function { params: u8, locals: u8, body: Vec<Stmt>, result: Expr }
/// The last function is the entry.
#[derive(Debug, Clone)]
pub struct Program(Vec<Function>);

/// What the calls in a set of programs exercise, counted in the source.
#[derive(Debug, Default)]
pub struct Covered {
    /// Calls made while the caller keeps values on the stack.
    pub kept: usize,
    /// Calls that are an argument of a call.
    pub nested: usize,
}

const OPS: [(u8, &str); 9] = [(2, "+"), (3, "-"), (4, "*"), (7, "^"), (8, "/"), (10, "%"), (15, "rotl"), (17, "=="), (19, "<")];

impl Program {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![b'A', b'T', b'A', b'B', 6, 8, 1, self.0.len() as u8];
        for f in &self.0 {
            out.extend([f.params, f.locals]);
            out.extend(vec![1; (f.params + f.locals) as usize + 1]);
            out.push(0);
            f.body.iter().for_each(|s| s.encode(&mut out));
            f.result.encode(&mut out);
            out.push(255);
        }
        out
    }

    /// One turn: the reply, or the negated trap status. Stores made before a trap remain.
    pub fn turn(&self, input: i32, memory: &mut [u8; 256]) -> Result<i32, i32> {
        Turn { functions: &self.0, input, memory }.call(self.0.len() - 1, vec![])
    }
}

struct Turn<'a> { functions: &'a [Function], input: i32, memory: &'a mut [u8; 256] }

impl Turn<'_> {
    /// Every call gets locals of its own, and the extra ones start at zero.
    fn call(&mut self, index: usize, mut locals: Vec<i32>) -> Result<i32, i32> {
        let f = &self.functions[index];
        locals.resize((f.params + f.locals) as usize, 0);
        self.run(&f.body, &mut locals)?;
        self.value(&f.result, &mut locals)
    }

    fn run(&mut self, body: &[Stmt], locals: &mut Vec<i32>) -> Result<(), i32> {
        for s in body {
            match s {
                Stmt::Set(n, e) => locals[*n as usize] = self.value(e, locals)?,
                Stmt::Store(at, e) => {
                    let (at, v) = (self.value(at, locals)?, self.value(e, locals)?);
                    let at = Self::offset(at)?;
                    self.memory[at..at + 4].copy_from_slice(&v.to_le_bytes());
                }
                Stmt::If(c, yes, no) => {
                    let arm = if self.value(c, locals)? != 0 { yes } else { no };
                    self.run(arm, locals)?;
                }
                Stmt::Repeat(n, body) => for _ in 0..*n { self.run(body, locals)?; },
            }
        }
        Ok(())
    }

    fn offset(at: i32) -> Result<usize, i32> { if at as u32 <= 252 { Ok(at as usize) } else { Err(-3) } }

    fn value(&mut self, e: &Expr, locals: &mut Vec<i32>) -> Result<i32, i32> {
        Ok(match e {
            Expr::Const(n) => *n,
            Expr::Input => self.input,
            Expr::Get(n) => locals[*n as usize],
            Expr::Load(at) => {
                let at = Self::offset(self.value(at, locals)?)?;
                i32::from_le_bytes(self.memory[at..at + 4].try_into().unwrap())
            }
            Expr::Call(f, args) => {
                let args = args.iter().map(|a| self.value(a, locals)).collect::<Result<_, _>>()?;
                self.call(*f as usize, args)?
            }
            Expr::Binary(op, sides) => {
                let (x, y) = (self.value(&sides[0], locals)?, self.value(&sides[1], locals)?);
                match *op {
                    2 => x.wrapping_add(y),
                    3 => x.wrapping_sub(y),
                    4 => x.wrapping_mul(y),
                    7 => x ^ y,
                    8 | 10 if y == 0 => return Err(-1),
                    8 => x.checked_div(y).ok_or(-2)?,
                    10 => x.wrapping_rem(y),
                    15 => x.rotate_left(y as u32 & 31),
                    17 => i32::from(x == y),
                    19 => i32::from(x < y),
                    _ => unreachable!(),
                }
            }
        })
    }
}

impl Expr {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Expr::Const(n) => { out.push(1); out.extend(n.to_le_bytes()); }
            Expr::Input => out.push(0x43),
            Expr::Get(n) => out.extend([0x20, *n]),
            Expr::Load(at) => { at.encode(out); out.push(0x30); }
            Expr::Binary(op, sides) => { sides.iter().for_each(|s| s.encode(out)); out.push(*op); }
            Expr::Call(f, args) => { args.iter().for_each(|a| a.encode(out)); out.extend([0x22, *f]); }
        }
    }

    /// `kept` values of this function are below the expression on the stack.
    fn cover(&self, kept: usize, argument: bool, covered: &mut Covered) {
        match self {
            Expr::Const(_) | Expr::Input | Expr::Get(_) => {}
            Expr::Load(at) => at.cover(kept, false, covered),
            Expr::Binary(_, sides) => for (i, s) in sides.iter().enumerate() { s.cover(kept + i, false, covered); },
            Expr::Call(_, args) => {
                covered.kept += usize::from(kept > 0);
                covered.nested += usize::from(argument);
                for (i, a) in args.iter().enumerate() { a.cover(kept + i, true, covered); }
            }
        }
    }
}

impl Stmt {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Stmt::Set(n, e) => { e.encode(out); out.extend([0x21, *n]); }
            Stmt::Store(at, e) => { at.encode(out); e.encode(out); out.push(0x31); }
            Stmt::If(c, yes, no) => {
                c.encode(out);
                out.push(0x23);
                yes.iter().for_each(|s| s.encode(out));
                out.push(0x24);
                no.iter().for_each(|s| s.encode(out));
                out.push(0x25);
            }
            Stmt::Repeat(n, body) => {
                out.extend([0x26, *n]);
                body.iter().for_each(|s| s.encode(out));
                out.push(0x25);
            }
        }
    }

    fn cover(&self, covered: &mut Covered) {
        match self {
            Stmt::Set(_, e) => e.cover(0, false, covered),
            Stmt::Store(at, e) => { at.cover(0, false, covered); e.cover(1, false, covered); }
            Stmt::If(c, yes, no) => {
                c.cover(0, false, covered);
                yes.iter().chain(no).for_each(|s| s.cover(covered));
            }
            Stmt::Repeat(_, body) => body.iter().for_each(|s| s.cover(covered)),
        }
    }
}

/// xorshift64*, so a seed always gives the same programs.
struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }

    /// `params` holds the parameter count of every function that may be called.
    fn expr(&mut self, params: &[u8], slots: u8, size: usize) -> Expr {
        if size == 0 {
            return match self.below(3) {
                0 if slots > 0 => Expr::Get(self.below(slots as usize) as u8),
                1 => Expr::Input,
                _ => Expr::Const([0, 1, 2, -1, 13, 252, i32::MAX, i32::MIN][self.below(8)]),
            };
        }
        match self.below(8) {
            0..=3 if !params.is_empty() => {
                let f = self.below(params.len());
                Expr::Call(f as u8, (0..params[f]).map(|_| self.expr(params, slots, size - 1)).collect())
            }
            // Mostly inside the 256 bytes, now and then anywhere.
            4 => {
                let at = self.expr(params, slots, size - 1);
                Expr::Load(Box::new(if self.below(12) == 0 { at } else { Self::inside(at) }))
            }
            _ => {
                let op = OPS[self.below(OPS.len())].0;
                let (x, mut y) = (self.expr(params, slots, size - 1), self.expr(params, slots, size - 1));
                // Most divisors are made odd, so that most turns get past them.
                if matches!(op, 8 | 10) && self.below(8) != 0 {
                    y = Expr::Binary(2, Box::new([Expr::Binary(4, Box::new([y, Expr::Const(2)])), Expr::Const(1)]));
                }
                Expr::Binary(op, Box::new([x, y]))
            }
        }
    }

    /// 0 or 1 times 77, or any other way to stay at 252 or below: here `(x == 0) * 77`.
    fn inside(at: Expr) -> Expr {
        Expr::Binary(4, Box::new([Expr::Binary(17, Box::new([at, Expr::Const(0)])), Expr::Const(77)]))
    }

    fn stmt(&mut self, params: &[u8], slots: u8, size: usize) -> Stmt {
        match self.below(if size == 0 { 5 } else { 7 }) {
            0..=2 if slots > 0 => Stmt::Set(self.below(slots as usize) as u8, self.expr(params, slots, 2)),
            5 => Stmt::If(self.expr(params, slots, 1), self.block(params, slots, size - 1), self.block(params, slots, size - 1)),
            6 => Stmt::Repeat(1 + self.below(3) as u8, self.block(params, slots, size - 1)),
            _ => {
                let at = self.expr(params, slots, 1);
                Stmt::Store(Self::inside(at), self.expr(params, slots, 2))
            }
        }
    }

    /// Never empty, because a repeat must not be.
    fn block(&mut self, params: &[u8], slots: u8, size: usize) -> Vec<Stmt> {
        (0..1 + self.below(2)).map(|_| self.stmt(params, slots, size)).collect()
    }

    fn program(&mut self) -> Program {
        let count = 3 + self.below(4);
        let mut functions = Vec::new();
        let mut callable = Vec::new();
        for i in 0..count {
            let params = if i + 1 == count { 0 } else { self.below(4) as u8 };
            let locals = self.below(3) as u8;
            let slots = params + locals;
            functions.push(Function {
                params, locals,
                body: self.block(&callable, slots, 1),
                result: self.expr(&callable, slots, 3),
            });
            callable.push(params);
        }
        Program(functions)
    }
}

/// `count` valid programs. Those that grow past the step limit are left out.
pub fn programs(seed: u64, count: usize) -> (Vec<Program>, Covered) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut all, mut covered) = (Vec::new(), Covered::default());
    while all.len() < count {
        let p = random.program();
        match atto_assembly_validator::validate(&p.encode()) {
            Ok(()) => {
                for f in &p.0 {
                    f.body.iter().for_each(|s| s.cover(&mut covered));
                    f.result.cover(0, false, &mut covered);
                }
                all.push(p);
            }
            Err(why) => assert!(matches!(why, "budget" | "repeat budget"), "{why}: {p:#?}"),
        }
    }
    (all, covered)
}
