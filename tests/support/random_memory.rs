//! Random v9 actors that use the memory of a turn and tails, and what each of their turns must give.

/// Every number is an i64.
#[derive(Debug, Clone)]
enum Expr {
    Const(i64), Get(u8), Word, Tail, Used,
    /// Whether the start step runs for the first time.
    First,
    Binary(u8, Box<[Expr; 2]>),
    Byte(Box<Expr>), Int(Box<Expr>), Long(Box<Expr>),
    Compare(Box<[Expr; 3]>),
    Take(Box<Expr>), Kept(u16),
    /// The helper, which has two parameters.
    Call(Box<[Expr; 2]>),
}
#[derive(Debug, Clone)]
enum Stmt {
    Set(u8, Expr), PutByte(Expr, Expr), PutInt(Expr, Expr), PutLong(Expr, Expr), Copy([Expr; 3]), Release(Expr), Keep(u16, Expr),
    /// Puts the kept tail into memory, and its offset and its length in two slots.
    KeptTail(u8, u8),
    KeepTail(Expr, Expr), ReplyTail(Expr, Expr),
    /// Runs the first part unless the number is 0.
    If(Expr, Vec<Stmt>, Vec<Stmt>), Repeat(u8, Vec<Stmt>), Fail,
}
#[derive(Debug, Clone)]
struct Function { params: usize, slots: usize, body: Vec<Stmt>, results: Vec<Expr> }
/// The functions are the helper, perhaps the start step, and the entry. A message and the arguments each have one word.
#[derive(Debug, Clone)]
pub struct Program {
    memory: u8,
    kept: u16,
    kept_tail: Option<u8>,
    /// Whether messages have a tail, and replies.
    pub message: bool,
    reply: bool,
    /// Whether there is a start step, and the log2 of the limit of its tail if it has one.
    pub start: Option<Option<u8>>,
    functions: Vec<Function>,
}

/// What an actor keeps. `arguments` are there once it was started.
#[derive(Default)]
pub struct State { words: Vec<i64>, tail: Vec<u8>, arguments: Option<(i64, Vec<u8>)>, done: bool, begun: bool }

#[derive(Debug, PartialEq)]
pub enum Gives { Reply(Vec<i64>, Vec<u8>), Refused, Restarted }

impl Program {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = b"ATAB\x09".to_vec();
        out.extend([self.memory, 1]);
        out.extend(self.kept.to_le_bytes());
        out.extend([self.kept_tail.unwrap_or(0), u8::from(self.message) | u8::from(self.reply) << 1, 1, 2]);
        match self.start {
            None => out.push(0),
            Some(None) => out.extend([1, 1, 2]),
            Some(Some(most)) => out.extend([2, 1, 2, most]),
        }
        out.push(self.functions.len() as u8);
        for f in &self.functions {
            out.extend([f.params as u8, (f.slots - f.params) as u8]);
            out.extend(vec![2; f.slots]);
            out.push(f.results.len() as u8);
            out.extend(vec![2; f.results.len()]);
            out.push(0);
            f.body.iter().for_each(|s| s.encode(&mut out));
            f.results.iter().for_each(|e| e.encode(&mut out));
            out.push(255);
        }
        out
    }

    /// What the actor gives for this message, or for its arguments if it has a start step and was not started.
    pub fn send(&self, word: i64, tail: &[u8], state: &mut State) -> Gives {
        // A module has room for 16 words and a tail as large as its memory. What is longer never gets to the start step.
        if self.message && tail.len() > (1 << self.memory) + 128 { return Gives::Refused; }
        if let Some(most) = self.start {
            if state.arguments.is_none() {
                if most.is_some_and(|most| tail.len() > 1 << most) { return Gives::Refused; }
                state.arguments = Some((word, if most.is_some() { tail.to_vec() } else { vec![] }));
                return if self.begin(state) { Gives::Reply(vec![], vec![]) } else { Gives::Restarted };
            }
            if !state.begun && !self.begin(state) { return Gives::Restarted; }
        }
        // The start step stays done if the message is then refused.
        if self.message && tail.len() > 1 << self.memory { return Gives::Refused; }
        let tail = if self.message { tail } else { &[] };
        match self.run(self.functions.len() - 1, word, tail, false, state) {
            Ok((words, tail)) => Gives::Reply(words, tail),
            Err(Trap) => { state.begun = false; Gives::Restarted }
        }
    }

    fn begin(&self, state: &mut State) -> bool {
        let (word, tail) = state.arguments.clone().unwrap();
        let first = !state.done;
        let worked = self.run(self.functions.len() - 2, word, &tail, first, state).is_ok();
        if worked { (state.done, state.begun) = (true, true); }
        worked
    }

    /// Only a turn that succeeds changes the state.
    fn run(&self, function: usize, word: i64, tail: &[u8], first: bool, state: &mut State) -> Result<(Vec<i64>, Vec<u8>), Trap> {
        state.words.resize(usize::from(self.kept / 8), 0);
        let mut memory = tail.to_vec();
        memory.resize(1 << self.memory, 0);
        let mut turn = Turn { program: self, word, tail: tail.len() as i64, first, memory, used: tail.len().next_multiple_of(8), words: state.words.clone(), kept: state.tail.clone(), reply: (0, 0) };
        let words = turn.call(function, vec![])?;
        let (at, length) = turn.reply;
        // The reply is read when the turn ends, also if the memory was given back by then.
        (state.words, state.tail) = (turn.words, turn.kept);
        Ok((words, turn.memory[at..at + length].to_vec()))
    }
}

#[derive(Debug)]
struct Trap;
struct Turn<'a> {
    program: &'a Program, word: i64, tail: i64, first: bool,
    memory: Vec<u8>,
    /// How much of it is in use.
    used: usize,
    words: Vec<i64>, kept: Vec<u8>, reply: (usize, usize),
}

impl Turn<'_> {
    fn call(&mut self, index: usize, mut slots: Vec<i64>) -> Result<Vec<i64>, Trap> {
        let f = &self.program.functions[index];
        slots.resize(f.slots, 0);
        self.run(&f.body, &mut slots)?;
        f.results.iter().map(|e| self.value(e, &mut slots)).collect()
    }

    fn range(&self, at: i64, length: i64) -> Result<std::ops::Range<usize>, Trap> {
        let end = at.checked_add(length).ok_or(Trap)?;
        if at < 0 || length < 0 || end > self.used as i64 { return Err(Trap); }
        Ok(at as usize..end as usize)
    }
    fn take(&mut self, size: i64) -> Result<i64, Trap> {
        let (old, most) = (self.used, 1i64 << self.program.memory);
        if size < 0 || size > most { return Err(Trap); }
        let used = old + (size as usize).next_multiple_of(8);
        if used as i64 > most { return Err(Trap); }
        self.memory[old..used].fill(0);
        self.used = used;
        Ok(old as i64)
    }
    fn put(&mut self, at: i64, bytes: &[u8]) -> Result<(), Trap> {
        let range = self.range(at, bytes.len() as i64)?;
        self.memory[range].copy_from_slice(bytes);
        Ok(())
    }

    fn run(&mut self, body: &[Stmt], slots: &mut Vec<i64>) -> Result<(), Trap> {
        for s in body {
            match s {
                Stmt::Set(n, e) => slots[*n as usize] = self.value(e, slots)?,
                Stmt::PutByte(at, e) => { let (at, v) = self.two(at, e, slots)?; self.put(at, &[v as u8])?; }
                Stmt::PutInt(at, e) => { let (at, v) = self.two(at, e, slots)?; self.put(at, &i32::try_from(v).map_err(|_| Trap)?.to_le_bytes())?; }
                Stmt::PutLong(at, e) => { let (at, v) = self.two(at, e, slots)?; self.put(at, &v.to_le_bytes())?; }
                Stmt::Copy([to, from, length]) => {
                    let (to, from) = self.two(to, from, slots)?;
                    let length = self.value(length, slots)?;
                    let (to, from) = (self.range(to, length)?, self.range(from, length)?);
                    self.memory.copy_within(from, to.start);
                }
                Stmt::Release(e) => {
                    let used = self.value(e, slots)?;
                    if used < 0 || used > self.used as i64 || used % 8 != 0 { return Err(Trap); }
                    self.used = used as usize;
                }
                Stmt::Keep(n, e) => self.words[*n as usize] = self.value(e, slots)?,
                Stmt::KeptTail(at, length) => {
                    let tail = self.kept.clone();
                    let start = self.take(tail.len() as i64)?;
                    self.put(start, &tail)?;
                    slots[*length as usize] = tail.len() as i64;
                    slots[*at as usize] = start;
                }
                Stmt::KeepTail(at, length) => {
                    let (at, length) = self.two(at, length, slots)?;
                    let range = self.range(at, length)?;
                    if length > 1 << self.program.kept_tail.unwrap() { return Err(Trap); }
                    self.kept = self.memory[range].to_vec();
                }
                Stmt::ReplyTail(at, length) => {
                    let (at, length) = self.two(at, length, slots)?;
                    self.range(at, length)?;
                    self.reply = (at as usize, length as usize);
                }
                Stmt::If(c, yes, no) => { let arm = if self.value(c, slots)? != 0 { yes } else { no }; self.run(arm, slots)?; }
                Stmt::Repeat(n, body) => for _ in 0..*n { self.run(body, slots)?; },
                Stmt::Fail => return Err(Trap),
            }
        }
        Ok(())
    }

    fn two(&mut self, a: &Expr, b: &Expr, slots: &mut Vec<i64>) -> Result<(i64, i64), Trap> { Ok((self.value(a, slots)?, self.value(b, slots)?)) }

    fn value(&mut self, e: &Expr, slots: &mut Vec<i64>) -> Result<i64, Trap> {
        Ok(match e {
            Expr::Const(n) => *n,
            Expr::Get(n) => slots[*n as usize],
            Expr::Word => self.word,
            Expr::Tail => self.tail,
            Expr::Used => self.used as i64,
            Expr::First => self.first.into(),
            Expr::Binary(op, sides) => {
                let (x, y) = self.two(&sides[0], &sides[1], slots)?;
                super::random_actors::binary64(*op, x, y).map_err(|_| Trap)?
            }
            Expr::Byte(at) => { let at = self.value(at, slots)?; self.memory[self.range(at, 1)?][0].into() }
            Expr::Int(at) => { let at = self.value(at, slots)?; i32::from_le_bytes(self.memory[self.range(at, 4)?].try_into().unwrap()).into() }
            Expr::Long(at) => { let at = self.value(at, slots)?; i64::from_le_bytes(self.memory[self.range(at, 8)?].try_into().unwrap()) }
            Expr::Compare(parts) => {
                let (left, right) = self.two(&parts[0], &parts[1], slots)?;
                let length = self.value(&parts[2], slots)?;
                let (left, right) = (self.range(left, length)?, self.range(right, length)?);
                self.memory[left].cmp(&self.memory[right]) as i64
            }
            Expr::Take(size) => { let size = self.value(size, slots)?; self.take(size)? }
            Expr::Kept(n) => self.words[*n as usize],
            Expr::Call(args) => { let (a, b) = self.two(&args[0], &args[1], slots)?; self.call(0, vec![a, b])?[0] }
        })
    }
}

impl Expr {
    fn encode(&self, out: &mut Vec<u8>) {
        let one = |e: &Expr, op: &[u8], out: &mut Vec<u8>| { e.encode(out); out.extend(op); };
        match self {
            Expr::Const(n) => { out.push(0x60); out.extend(n.to_le_bytes()); }
            Expr::Get(n) => out.extend([0x20, *n]),
            Expr::Word => out.extend([0x43, 0]),
            Expr::Tail => out.push(0x4b),
            Expr::Used => out.push(0x49),
            Expr::First => out.extend([0x47, 0x72]),
            Expr::Binary(op, sides) => { sides.iter().for_each(|s| s.encode(out)); out.push(*op); }
            Expr::Byte(e) => one(e, &[0x76], out),
            Expr::Int(e) => one(e, &[0x30, 0x72], out),
            Expr::Long(e) => one(e, &[0x74], out),
            Expr::Compare(parts) => { parts.iter().for_each(|s| s.encode(out)); out.push(0x79); }
            Expr::Take(e) => one(e, &[0x48], out),
            Expr::Kept(n) => { out.push(0x54); out.extend(n.to_le_bytes()); }
            Expr::Call(args) => { args.iter().for_each(|s| s.encode(out)); out.extend([0x22, 0]); }
        }
    }
}

impl Stmt {
    fn encode(&self, out: &mut Vec<u8>) {
        let all = |body: &[Stmt], out: &mut Vec<u8>| body.iter().for_each(|s| s.encode(out));
        let two = |a: &Expr, b: &Expr, op: &[u8], out: &mut Vec<u8>| { a.encode(out); b.encode(out); out.extend(op); };
        match self {
            Stmt::Set(n, e) => { e.encode(out); out.extend([0x21, *n]); }
            Stmt::PutByte(at, e) => two(at, e, &[0x77], out),
            Stmt::PutInt(at, e) => two(at, e, &[0x73, 0x31], out),
            Stmt::PutLong(at, e) => two(at, e, &[0x75], out),
            Stmt::Copy(parts) => { parts.iter().for_each(|e| e.encode(out)); out.push(0x78); }
            Stmt::Release(e) => { e.encode(out); out.push(0x4a); }
            Stmt::Keep(n, e) => { e.encode(out); out.push(0x55); out.extend(n.to_le_bytes()); }
            Stmt::KeptTail(at, length) => out.extend([0x56, 0x21, *length, 0x21, *at]),
            Stmt::KeepTail(at, length) => two(at, length, &[0x57], out),
            Stmt::ReplyTail(at, length) => two(at, length, &[0x4e], out),
            Stmt::If(c, yes, no) => { two(c, &Expr::Const(0), &[0x6d, 0x23], out); all(yes, out); out.push(0x24); all(no, out); out.push(0x25); }
            Stmt::Repeat(n, body) => { out.extend([0x26, *n]); all(body, out); out.push(0x25); }
            Stmt::Fail => out.push(0x7f),
        }
    }
}

/// xorshift64*, so a seed always gives the same programs.
struct Random(u64);
/// What a function may use.
#[derive(Clone, Copy)]
struct Scope { slots: usize, kept: u16, kept_tail: bool, tail: bool, reply: bool, first: bool, helper: bool }

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
    fn of<T: Copy>(&mut self, all: &[T]) -> T { all[self.below(all.len())] }

    fn and(e: Expr, n: i64) -> Expr { Expr::Binary(0x66, Box::new([e, Expr::Const(n)])) }
    /// Mostly an offset that is in use, sometimes one right at the end, and now and then any number.
    fn offset(&mut self, s: Scope, size: usize) -> Expr {
        let e = self.expr(s, size.saturating_sub(1));
        match self.below(200) {
            0 => e,
            1..=30 => { let less = if self.below(12) == 0 { self.of(&[1, 4, 7]) } else { self.of(&[8, 9, 16, 40, 128]) }; Expr::Binary(0x62, Box::new([Expr::Used, Expr::Const(less)])) }
            _ => { let most = self.of(&[7, 31, 63, 127, 127]); Self::and(e, most) }
        }
    }
    /// A length, mostly small enough for an offset from above.
    fn length(&mut self, s: Scope, size: usize) -> Expr {
        let e = self.expr(s, size.saturating_sub(1));
        match self.below(200) {
            0 => e,
            1 | 2 => Self::and(e, 1023),
            _ => { let most = self.of(&[1, 7, 8, 15, 31, 63, 127]); Self::and(e, most) }
        }
    }

    fn expr(&mut self, s: Scope, size: usize) -> Expr {
        if size == 0 {
            return match self.below(8) {
                0 => Expr::Word,
                1 if s.tail => Expr::Tail,
                2 => Expr::Used,
                3 if s.first => Expr::First,
                4 if s.kept > 0 => Expr::Kept(self.below(usize::from(s.kept / 8)) as u16),
                0..=5 => Expr::Get(self.below(s.slots) as u8),
                _ => Expr::Const(self.of(&[0, 1, 3, 7, 8, 9, 64, 100, 250, 4096, -1, -8, i64::MAX, i64::MIN])),
            };
        }
        let small = size - 1;
        match self.below(12) {
            0 | 1 => Expr::Byte(Box::new(self.offset(s, size))),
            2 => Expr::Int(Box::new(self.offset(s, size))),
            3 | 4 => Expr::Long(Box::new(self.offset(s, size))),
            5 | 6 => Expr::Compare(Box::new([self.offset(s, small), self.offset(s, small), self.length(s, small)])),
            7 => { let e = self.expr(s, small); let most = self.of(&[7, 63, 255, 255, 2047]); Expr::Take(Box::new(Self::and(e, most))) }
            8 if s.helper => Expr::Call(Box::new([self.expr(s, small), self.expr(s, small)])),
            9 => Expr::Binary(0x61, Box::new([Self::and(self.expr(s, small), 0xffff), Self::and(self.expr(s, small), 0xffff)])),
            _ => Expr::Binary(self.of(&[0x66, 0x67, 0x68]), Box::new([self.expr(s, small), self.expr(s, small)])),
        }
    }

    fn stmt(&mut self, s: Scope, size: usize) -> Stmt {
        match self.below(if size == 0 { 18 } else { 21 }) {
            0..=3 => Stmt::Set(self.below(s.slots) as u8, self.expr(s, 2)),
            4 => Stmt::PutByte(self.offset(s, 1), self.expr(s, 1)),
            5 => { let e = self.expr(s, 1); Stmt::PutInt(self.offset(s, 1), Self::and(e, 0x7fff_ffff)) }
            6 | 7 => Stmt::PutLong(self.offset(s, 1), self.expr(s, 2)),
            8..=10 => Stmt::Copy([self.offset(s, 1), self.offset(s, 1), self.length(s, 1)]),
            // Every function has at least 256 bytes in use.
            11 => Stmt::Release(if self.below(20) == 0 { let e = self.offset(s, 1); Self::and(e, -8) } else { Expr::Const(256) }),
            12 | 13 if s.kept > 0 => Stmt::Keep(self.below(usize::from(s.kept / 8)) as u16, self.expr(s, 1)),
            14 if s.kept_tail => Stmt::KeptTail(self.below(s.slots) as u8, self.below(s.slots) as u8),
            15 | 16 if s.kept_tail => Stmt::KeepTail(self.offset(s, 1), self.length(s, 1)),
            17 if s.reply => Stmt::ReplyTail(self.offset(s, 1), self.length(s, 1)),
            17 if self.below(12) == 0 => Stmt::Fail,
            18 | 19 => Stmt::If(Self::and(self.expr(s, 1), 1), self.block(s, size - 1), self.block(s, size - 1)),
            20 => Stmt::Repeat(1 + self.below(4) as u8, self.block(s, size - 1)),
            _ => Stmt::PutLong(self.offset(s, 1), self.expr(s, 1)),
        }
    }
    fn block(&mut self, s: Scope, size: usize) -> Vec<Stmt> { (0..1 + self.below(3)).map(|_| self.stmt(s, size)).collect() }

    fn program(&mut self) -> Program {
        let (message, reply) = (self.below(4) > 0, self.below(4) > 0);
        let start = match self.below(4) { 0 => None, 1 => Some(None), _ => Some(Some(6 + self.below(4) as u8)) };
        let kept = self.of(&[0, 8, 24, 64]);
        let kept_tail = if self.below(4) > 0 { Some(6 + self.below(5) as u8) } else { None };
        let base = Scope { slots: 4, kept, kept_tail: kept_tail.is_some(), tail: false, reply: false, first: false, helper: true };
        let mut functions = Vec::new();
        let mut add = |random: &mut Random, scope: Scope, params: usize, results: usize| {
            // Enough memory that most accesses are valid.
            let mut body = if params == 0 { vec![Stmt::Set(0, Expr::Take(Box::new(Expr::Const(random.of(&[256, 300, 1000])))))] } else { vec![] };
            for _ in 0..3 { body.extend(random.block(scope, 2)); }
            if scope.reply { body.push(Stmt::ReplyTail(random.offset(scope, 1), random.length(scope, 1))); }
            functions.push(Function { params, slots: scope.slots, body, results: (0..results).map(|_| random.expr(scope, 1)).collect() });
        };
        // The helper may ask for the tail only if the start step and the turn both have one.
        let both = message && !matches!(start, Some(None));
        add(self, Scope { helper: false, tail: both, ..base }, 2, 1);
        if let Some(most) = start { add(self, Scope { tail: most.is_some(), first: true, ..base }, 0, 0); }
        let results = self.of(&[0, 1, 3]);
        add(self, Scope { tail: message, reply, ..base }, 0, results);
        Program { memory: 12 + self.below(3) as u8, kept, kept_tail, message, reply, start, functions }
    }
}

/// `count` valid programs. Those that grow past a limit on steps are left out.
pub fn programs(seed: u64, count: usize) -> Vec<Program> {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut all = Vec::new();
    while all.len() < count {
        let p = random.program();
        match atto_assembly_validator::validate(&p.encode()) {
            Ok(()) => all.push(p),
            Err(why) => assert!(matches!(why, "budget" | "repeat budget" | "steps with the kept tail" | "steps that take memory"), "{why}: {p:#?}"),
        }
    }
    all
}
