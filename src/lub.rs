//! A reader for the data files of the game client (`System\*.lub`): Lua 5.1 bytecode whose main
//! function only builds tables and sets globals (`tbl_string = { [4035] = { identifiedDisplayName
//! = "Hydra Card", ... } }`). Nothing is run as Lua: the instructions that build tables and set
//! globals are followed, a call (the client's own functions, `C_MsgString`) gives nil, functions
//! defined in the file are not run, and everything else is skipped. Only reads the file; the game
//! is not touched. A port of the part of `roz-clientdata\lub.py` the item files need.

use std::collections::HashMap;
use std::rc::Rc;

/// A value of a data file.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Num(f64),
    /// The bytes as the file has them (the item texts are UTF-8, resource names cp949).
    Str(Vec<u8>),
    Table(Table),
    /// A function of the file; it is not run.
    Function,
}

/// A table key. Numbers with a fraction are no keys here (the data files have none).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Int(i64),
    Str(Vec<u8>),
    Bool(bool),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table(HashMap<Key, Value>);

impl Table {
    pub fn get(&self, key: &Key) -> Option<&Value> {
        self.0.get(key)
    }

    /// `t.name`
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.0.get(&Key::Str(name.as_bytes().to_vec()))
    }

    /// `t[i]`
    pub fn index(&self, i: i64) -> Option<&Value> {
        self.0.get(&Key::Int(i))
    }

    /// The values at 1, 2, 3 … up to the first gap: the table as a Lua list.
    pub fn list(&self) -> Vec<&Value> {
        (1..).map_while(|i| self.index(i)).collect()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Key, &Value)> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Value {
    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }

    pub fn as_num(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// A string as text: UTF-8, else Latin-1 (as `lub.py` reads them).
    pub fn as_text(&self) -> Option<String> {
        self.as_bytes().map(text)
    }
}

/// Bytes of the file as text: UTF-8, else Latin-1.
pub fn text(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}

// ---------------------------------------------------------------------------------------
// The chunk

/// "\x1bLua", version 5.1, official format, little endian, int 4, size_t 4, instruction 4,
/// number 8 (a double): the layout of the client's files. Anything else is not read.
const HEADER: [u8; 12] = [0x1b, b'L', b'u', b'a', 0x51, 0, 1, 4, 4, 4, 8, 0];

#[derive(Clone, Debug)]
enum Const {
    Nil,
    Bool(bool),
    Num(f64),
    Str(Rc<[u8]>),
}

struct Proto {
    nups: u8,
    maxstack: u8,
    code: Vec<u32>,
    k: Vec<Const>,
    protos: Vec<Proto>,
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(4)?.try_into().ok()?))
    }

    /// A count of what follows, each at least `size` bytes: no more than the file can hold.
    fn count(&mut self, size: usize) -> Option<usize> {
        let n = self.u32()? as usize;
        (n.checked_mul(size)? <= self.b.len() - self.p).then_some(n)
    }

    /// A string: its length counts the closing NUL; 0 is no string at all.
    fn string(&mut self) -> Option<Option<&'a [u8]>> {
        let n = self.count(1)?;
        if n == 0 {
            return Some(None);
        }
        let s = self.bytes(n)?;
        Some(Some(&s[..n - 1]))
    }

    fn proto(&mut self, depth: u32) -> Option<Proto> {
        if depth > 64 {
            return None;
        }
        self.string()?; // source
        self.u32()?; // line defined
        self.u32()?; // last line defined
        let nups = self.byte()?;
        self.byte()?; // parameters
        self.byte()?; // vararg
        let maxstack = self.byte()?;
        let n = self.count(4)?;
        let code = self.bytes(n * 4)?.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let n = self.count(1)?;
        let mut k = Vec::with_capacity(n);
        for _ in 0..n {
            k.push(match self.byte()? {
                0 => Const::Nil,
                1 => Const::Bool(self.byte()? != 0),
                3 => Const::Num(f64::from_le_bytes(self.bytes(8)?.try_into().ok()?)),
                4 => self.string()?.map_or(Const::Nil, |s| Const::Str(s.into())),
                _ => return None,
            });
        }
        let n = self.count(1)?;
        let protos = (0..n).map(|_| self.proto(depth + 1)).collect::<Option<Vec<_>>>()?;
        // Debug information: line numbers, locals, upvalue names.
        let n = self.count(4)?;
        self.bytes(n * 4)?;
        for _ in 0..self.count(1)? {
            self.string()?;
            self.u32()?;
            self.u32()?;
        }
        for _ in 0..self.count(1)? {
            self.string()?;
        }
        Some(Proto { nups, maxstack, code, k, protos })
    }
}

// ---------------------------------------------------------------------------------------
// Following the main function

/// A value while the main function runs: tables live in the arena, so a table stored somewhere
/// and changed later is changed everywhere, as in Lua.
#[derive(Clone, Debug)]
enum V {
    Nil,
    Bool(bool),
    Num(f64),
    Str(Rc<[u8]>),
    Table(usize),
    Function,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum K {
    Int(i64),
    Str(Rc<[u8]>),
    Bool(bool),
}

/// Lua 5.1's fields per SETLIST batch.
const FIELDS_PER_FLUSH: usize = 50;
/// Registers beyond the function's own stack size, for SETLIST's B and calls (B and C are 9 bits).
const SPARE_REGISTERS: usize = 1024;

#[derive(Default)]
struct Vm {
    tables: Vec<HashMap<K, V>>,
    globals: HashMap<Rc<[u8]>, V>,
}

fn key(v: &V) -> Option<K> {
    match v {
        V::Num(n) if n.is_finite() && n.fract() == 0.0 && n.abs() < 9.0e15 => Some(K::Int(*n as i64)),
        V::Str(s) => Some(K::Str(s.clone())),
        V::Bool(b) => Some(K::Bool(*b)),
        _ => None,
    }
}

impl Vm {
    fn set(&mut self, table: &V, k: Option<K>, v: V) {
        let (V::Table(t), Some(k)) = (table, k) else { return };
        let Some(t) = self.tables.get_mut(*t) else { return };
        match v {
            V::Nil => {
                t.remove(&k);
            }
            v => {
                t.insert(k, v);
            }
        }
    }

    fn run(&mut self, f: &Proto) {
        let konst = |i: usize| match f.k.get(i) {
            Some(Const::Bool(b)) => V::Bool(*b),
            Some(Const::Num(n)) => V::Num(*n),
            Some(Const::Str(s)) => V::Str(s.clone()),
            Some(Const::Nil) | None => V::Nil,
        };
        let mut r = vec![V::Nil; f.maxstack as usize + SPARE_REGISTERS];
        let reg = |r: &Vec<V>, i: usize| r.get(i).cloned().unwrap_or(V::Nil);
        let put = |r: &mut Vec<V>, i: usize, v: V| {
            if let Some(slot) = r.get_mut(i) {
                *slot = v;
            }
        };
        // A register or a constant (B and C of some instructions).
        let rk = |r: &Vec<V>, x: usize| if x >= 256 { konst(x - 256) } else { reg(r, x) };
        let mut top = 0usize;
        let mut pc = 0usize;
        // Jumps back are followed too; this bounds a loop that never ends.
        let mut budget = f.code.len().saturating_mul(4) + 1000;
        while pc < f.code.len() && budget > 0 {
            budget -= 1;
            let i = f.code[pc];
            pc += 1;
            let op = i & 0x3f;
            let a = ((i >> 6) & 0xff) as usize;
            let c = ((i >> 14) & 0x1ff) as usize;
            let b = ((i >> 23) & 0x1ff) as usize;
            let bx = (i >> 14) as usize;
            match op {
                // MOVE
                0 => {
                    let v = reg(&r, b);
                    put(&mut r, a, v);
                }
                // LOADK
                1 => put(&mut r, a, konst(bx)),
                // LOADBOOL
                2 => {
                    put(&mut r, a, V::Bool(b != 0));
                    if c != 0 {
                        pc += 1;
                    }
                }
                // LOADNIL
                3 => {
                    for x in a..=b {
                        put(&mut r, x, V::Nil);
                    }
                }
                // GETGLOBAL
                5 => {
                    let v = match konst(bx) {
                        V::Str(name) => self.globals.get(&name).cloned().unwrap_or(V::Nil),
                        _ => V::Nil,
                    };
                    put(&mut r, a, v);
                }
                // GETTABLE
                6 => {
                    let v = match (reg(&r, b), key(&rk(&r, c))) {
                        (V::Table(t), Some(k)) => self.tables.get(t).and_then(|t| t.get(&k)).cloned().unwrap_or(V::Nil),
                        _ => V::Nil,
                    };
                    put(&mut r, a, v);
                }
                // SETGLOBAL
                7 => {
                    if let V::Str(name) = konst(bx) {
                        self.globals.insert(name, reg(&r, a));
                    }
                }
                // SETTABLE
                9 => {
                    let (t, k, v) = (reg(&r, a), key(&rk(&r, b)), rk(&r, c));
                    self.set(&t, k, v);
                }
                // NEWTABLE
                10 => {
                    self.tables.push(HashMap::new());
                    put(&mut r, a, V::Table(self.tables.len() - 1));
                }
                // JMP
                22 => {
                    let to = pc as i64 + bx as i64 - 131_071;
                    if to < 0 {
                        break;
                    }
                    pc = to as usize;
                }
                // CALL: the client's functions are not here; their results are nil.
                28 => {
                    if c == 0 {
                        put(&mut r, a, V::Nil);
                        top = a + 1;
                    } else {
                        for x in a..a + c - 1 {
                            put(&mut r, x, V::Nil);
                        }
                    }
                }
                // RETURN
                30 => break,
                // SETLIST
                34 => {
                    let n = if b == 0 { top.saturating_sub(a + 1) } else { b };
                    let batch = if c == 0 {
                        let next = f.code.get(pc).copied().unwrap_or(0) as usize;
                        pc += 1;
                        next
                    } else {
                        c
                    };
                    let t = reg(&r, a);
                    let base = batch.saturating_sub(1) * FIELDS_PER_FLUSH;
                    for j in 1..=n {
                        let v = reg(&r, a + j);
                        self.set(&t, Some(K::Int((base + j) as i64)), v);
                    }
                }
                // CLOSURE: a function of the file, not run; its upvalues follow as pseudo
                // instructions.
                36 => {
                    put(&mut r, a, V::Function);
                    pc += f.protos.get(bx).map_or(0, |p| p.nups as usize);
                }
                // VARARG: the main function gets no arguments.
                37 => {
                    if b == 0 {
                        top = a;
                    } else {
                        for x in a..a + b - 1 {
                            put(&mut r, x, V::Nil);
                        }
                    }
                }
                // Arithmetic, comparisons, loops: not in the data files.
                _ => {}
            }
        }
    }

    fn own(&self, v: &V, depth: u32) -> Value {
        match v {
            V::Nil => Value::Nil,
            V::Bool(b) => Value::Bool(*b),
            V::Num(n) => Value::Num(*n),
            V::Str(s) => Value::Str(s.to_vec()),
            V::Function => Value::Function,
            V::Table(_) if depth > 32 => Value::Table(Table::default()),
            V::Table(t) => Value::Table(Table(
                self.tables[*t]
                    .iter()
                    .map(|(k, v)| {
                        let k = match k {
                            K::Int(i) => Key::Int(*i),
                            K::Str(s) => Key::Str(s.to_vec()),
                            K::Bool(b) => Key::Bool(*b),
                        };
                        (k, self.own(v, depth + 1))
                    })
                    .collect(),
            )),
        }
    }
}

/// The globals a data file sets (`tbl_string`, `tbl_data`, …), by name. `None` for anything
/// that is no Lua 5.1 bytecode of the client's layout.
pub fn globals(chunk: &[u8]) -> Option<HashMap<String, Value>> {
    if !chunk.starts_with(&HEADER) {
        return None;
    }
    let main = Reader { b: chunk, p: HEADER.len() }.proto(0)?;
    let mut vm = Vm::default();
    vm.run(&main);
    Some(vm.globals.iter().map(|(name, v)| (text(name), vm.own(v, 0))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abc(op: u32, a: u32, b: u32, c: u32) -> u32 {
        op | a << 6 | c << 14 | b << 23
    }

    fn abx(op: u32, a: u32, bx: u32) -> u32 {
        op | a << 6 | bx << 14
    }

    fn string(out: &mut Vec<u8>, s: &[u8]) {
        out.extend_from_slice(&(s.len() as u32 + 1).to_le_bytes());
        out.extend_from_slice(s);
        out.push(0);
    }

    /// A chunk as `luac` 5.1 writes it for
    /// `tbl = { [4035] = { name = "Hydra Card", desc = { "Line 1", "^777777Line 2^000000" }, slots = 0 } }
    ///  other = tbl[4035]; other.seen = true; f = function() end; x = C_MsgString("MSI")`.
    fn chunk() -> Vec<u8> {
        let k: Vec<Option<&[u8]>> = vec![
            None, // 0: 4035
            Some(b"name"),
            Some(b"Hydra Card"),
            Some(b"desc"),
            Some(b"Line 1"),
            Some(b"^777777Line 2^000000"),
            Some(b"slots"),
            None, // 7: 0
            Some(b"tbl"),
            Some(b"other"),
            Some(b"seen"),
            Some(b"f"),
            Some(b"C_MsgString"),
            Some(b"MSI"),
            Some(b"x"),
        ];
        let code = vec![
            abc(10, 0, 0, 1),         // NEWTABLE R0
            abc(10, 1, 0, 3),         // NEWTABLE R1
            abc(9, 1, 256 + 1, 256 + 2), // R1.name = "Hydra Card"
            abc(10, 2, 2, 0),         // NEWTABLE R2
            abx(1, 3, 4),             // LOADK R3 "Line 1"
            abx(1, 4, 5),             // LOADK R4 "^777777Line 2^000000"
            abc(34, 2, 2, 1),         // SETLIST R2 2 1
            abc(9, 1, 256 + 3, 2),    // R1.desc = R2
            abc(9, 1, 256 + 6, 256 + 7), // R1.slots = 0
            abc(9, 0, 256, 1),        // R0[4035] = R1
            abx(7, 0, 8),             // SETGLOBAL tbl
            abx(5, 0, 8),             // GETGLOBAL R0 tbl
            abc(6, 0, 0, 256),        // R0 = R0[4035]
            abx(7, 0, 9),             // SETGLOBAL other
            abc(2, 1, 1, 0),          // LOADBOOL R1 true
            abc(9, 0, 256 + 10, 1),   // R0.seen = R1
            abx(36, 0, 0),            // CLOSURE R0 proto 0
            abx(7, 0, 11),            // SETGLOBAL f
            abx(5, 0, 12),            // GETGLOBAL R0 C_MsgString
            abx(1, 1, 13),            // LOADK R1 "MSI"
            abc(28, 0, 2, 2),         // CALL R0 1 arg, 1 result
            abx(7, 0, 14),            // SETGLOBAL x
            abc(30, 0, 1, 0),         // RETURN
        ];
        let mut out = HEADER.to_vec();
        let function = |out: &mut Vec<u8>, code: &[u32], k: &[Option<&[u8]>], protos: usize| {
            string(out, b"@test.lua");
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&[0, 0, 2, 8]);
            out.extend_from_slice(&(code.len() as u32).to_le_bytes());
            for i in code {
                out.extend_from_slice(&i.to_le_bytes());
            }
            out.extend_from_slice(&(k.len() as u32).to_le_bytes());
            for (n, c) in k.iter().enumerate() {
                match c {
                    Some(s) => {
                        out.push(4);
                        string(out, s);
                    }
                    None => {
                        out.push(3);
                        out.extend_from_slice(&(if n == 0 { 4035.0f64 } else { 0.0 }).to_le_bytes());
                    }
                }
            }
            out.extend_from_slice(&(protos as u32).to_le_bytes());
        };
        function(&mut out, &code, &k, 1);
        // The function `f`: just a RETURN, no constants, no debug information.
        function(&mut out, &[abc(30, 0, 1, 0)], &[], 0);
        out.extend_from_slice(&[0; 12]);
        // Debug information of the main function: one line number, no locals, no upvalues.
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out
    }

    #[test]
    fn tables_of_a_small_chunk() {
        let g = globals(&chunk()).expect("chunk lesbar");
        let tbl = g["tbl"].as_table().unwrap();
        let item = tbl.index(4035).and_then(Value::as_table).unwrap();
        assert_eq!(item.field("name").and_then(Value::as_text).as_deref(), Some("Hydra Card"));
        let desc: Vec<String> = item.field("desc").and_then(Value::as_table).unwrap().list().into_iter().filter_map(Value::as_text).collect();
        assert_eq!(desc, ["Line 1", "^777777Line 2^000000"]);
        assert_eq!(item.field("slots").and_then(Value::as_num), Some(0.0));
        // `other` is the same table, changed after it was stored in `tbl`.
        assert_eq!(item.field("seen"), Some(&Value::Bool(true)));
        assert_eq!(g["f"], Value::Function);
        assert_eq!(g.get("x"), Some(&Value::Nil));
    }

    #[test]
    fn anything_else_is_no_chunk() {
        assert!(globals(b"").is_none());
        assert!(globals(b"tbl = {}").is_none());
        let mut c = chunk();
        c.truncate(c.len() / 2);
        assert!(globals(&c).is_none());
        // A count beyond the file's end.
        let mut c = HEADER.to_vec();
        c.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(globals(&c).is_none());
    }

    #[test]
    fn text_is_utf8_or_latin1() {
        assert_eq!(text("×".as_bytes()), "×");
        assert_eq!(text(&[0xb0, 0xa1]), "°¡");
    }
}

