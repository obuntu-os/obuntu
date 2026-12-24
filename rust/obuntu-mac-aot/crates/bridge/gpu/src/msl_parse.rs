//! Metal Shading Language (MSL / C++14) preprocessor, lexer, AST, and recursive-descent parser.

use crate::metallib::ShaderStage;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub enum MslType {
    Void,
    Bool,
    Int,
    Uint,
    Float,
    Vec(ScalarKind, u32), // count = 2, 3, 4
    Mat(u32, u32),        // cols, rows (float matrices)
    Texture2D(bool),      // true = write/storage, false = sampled
    Sampler,
    SamplerWrapper,       // Blender _mtl_sampler_2d<...> wrapper struct
    Array(Box<MslType>, u32),
    Struct(String),
    Ptr(Box<MslType>),
    Ref(Box<MslType>),
    /// A scalar or vector as it is stored in memory, where that differs from the value a
    /// shader computes with (see [`MemTy`]).
    Mem(MemTy),
}

/// The scalar types Metal stores that are not 32 bits wide, and the 32-bit ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemScalar {
    Bool,
    I8,
    U8,
    I16,
    U16,
    F16,
    I32,
    U32,
    F32,
    I64,
    U64,
}

impl MemScalar {
    pub fn bytes(self) -> u32 {
        match self {
            Self::Bool | Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 | Self::F16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::I64 | Self::U64 => 8,
        }
    }

    pub fn value_kind(self) -> ScalarKind {
        match self {
            Self::Bool => ScalarKind::Bool,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 => ScalarKind::Int,
            Self::U8 | Self::U16 | Self::U32 | Self::U64 => ScalarKind::Uint,
            Self::F16 | Self::F32 => ScalarKind::Float,
        }
    }
}

/// `n` scalars in memory. A `packed_` vector is only aligned to its scalar, and its three
/// component form is not padded to four.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemTy {
    pub scalar: MemScalar,
    pub n: u32,
    pub packed: bool,
}

impl MemTy {
    /// The memory form of a type name whose values are computed with in another form.
    fn from_name(name: &str) -> Option<MemTy> {
        let (packed, base) = match name.strip_prefix("packed_") {
            Some(b) => (true, b),
            None => (false, name),
        };
        let (base, n) = match base.as_bytes().last() {
            Some(c @ b'2'..=b'4') => (&base[..base.len() - 1], u32::from(c - b'0')),
            _ => (base, 1),
        };
        let scalar = match base {
            "bool" | "bvec" => MemScalar::Bool,
            "char" | "int8_t" => MemScalar::I8,
            "uchar" | "uint8_t" => MemScalar::U8,
            "short" | "int16_t" => MemScalar::I16,
            "ushort" | "uint16_t" => MemScalar::U16,
            "half" => MemScalar::F16,
            "int" => MemScalar::I32,
            "uint" => MemScalar::U32,
            "float" => MemScalar::F32,
            "long" | "int64_t" => MemScalar::I64,
            "ulong" | "uint64_t" | "size_t" => MemScalar::U64,
            _ => return None,
        };
        (scalar.bytes() != 4 || packed).then_some(MemTy { scalar, n, packed: packed && n > 1 })
    }

    /// The type a shader computes with after loading this.
    pub fn value(self) -> MslType {
        match (self.scalar.value_kind(), self.n) {
            (ScalarKind::Bool, 1) => MslType::Bool,
            (ScalarKind::Int, 1) => MslType::Int,
            (ScalarKind::Uint, 1) => MslType::Uint,
            (ScalarKind::Float, 1) => MslType::Float,
            (kind, n) => MslType::Vec(kind, n),
        }
    }

    pub fn component(self) -> MemTy {
        MemTy { n: 1, packed: false, ..self }
    }
}

impl MslType {
    /// Itself, or for a type in memory the type of its value.
    pub fn value(&self) -> MslType {
        match self {
            MslType::Mem(m) => m.value(),
            t => t.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScalarKind {
    Bool,
    Int,
    Uint,
    Float,
}

#[derive(Clone, Debug)]
pub enum Attr {
    Position,
    PointSize,
    PointCoord,
    FrontFacing,
    /// `barycentric_coord`; true without perspective correction.
    Barycentric(bool),
    VertexId,
    InstanceId,
    BaseInstance,
    StageIn,
    Attribute(u32),
    Color(u32),
    Buffer(Option<u32>, String, i32),
    Texture(u32),
    Sampler(u32),
    FunctionConstant(Option<u32>, String),
    ThreadPosInGrid,
    ThreadPosInGroup,
    GroupPosInGrid,
    ThreadIndexInGroup,
    ThreadsPerGroup,
    GroupsPerGrid,
    ThreadsPerGrid,
    UserLoc(u32),
    Flat,
    Other(String),
}

#[derive(Clone, Debug)]
pub struct StructField {
    pub name: String,
    pub ty: MslType,
    pub attrs: Vec<Attr>,
    pub init: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<StructField>,
}

#[derive(Clone, Debug)]
pub struct ClassDef {
    pub name: String,
    pub fields: Vec<StructField>,
    pub methods: Vec<FuncDef>,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub ty: MslType,
    pub attrs: Vec<Attr>,
}

#[derive(Clone, Debug)]
pub struct GlobalConst {
    pub name: String,
    pub ty: MslType,
    pub init: Option<Expr>,
    pub attrs: Vec<Attr>,
}

#[derive(Clone, Debug)]
pub struct FuncDef {
    pub name: String,
    pub stage: Option<ShaderStage>,
    pub ret_ty: MslType,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub struct ParsedUnit {
    pub structs: HashMap<String, StructDef>,
    pub classes: HashMap<String, ClassDef>,
    pub typedefs: HashMap<String, MslType>,
    pub globals: Vec<GlobalConst>,
    pub functions: Vec<FuncDef>,
    pub func_consts: HashMap<String, (u32, MslType)>,
    pub enum_consts: HashMap<String, i64>,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    VarDecl { name: String, ty: MslType, init: Option<Expr> },
    Expr(Expr),
    Return(Option<Expr>),
    Discard,
    Break,
    Continue,
    Block(Vec<Stmt>),
    Multi(Vec<Stmt>),
    If { cond: Expr, then_branch: Vec<Stmt>, else_branch: Vec<Stmt> },
    While { cond: Expr, body: Vec<Stmt> },
    DoWhile { body: Vec<Stmt>, cond: Expr },
    For { init: Option<Box<Stmt>>, cond: Option<Expr>, step: Option<Expr>, body: Vec<Stmt> },
    /// Cases in source order: their labels (`None` is `default`) and statements, which fall
    /// through into the next case unless they end in `break`.
    Switch { expr: Expr, cases: Vec<(Vec<Option<i64>>, Vec<Stmt>)> },
}

#[derive(Clone, Debug)]
pub enum BinOp {
    Add, Sub, Mul, Div, Mod,
    Eq, Ne, Lt, Le, Gt, Ge,
    And, Or, BitAnd, BitOr, BitXor, Shl, Shr,
    Assign, AddAssign, SubAssign, MulAssign, DivAssign,
    ModAssign, BitOrAssign, BitAndAssign, BitXorAssign, ShlAssign, ShrAssign,
}

#[derive(Clone, Debug)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Debug)]
pub enum Expr {
    BoolLit(bool),
    IntLit(i64, bool),
    FloatLit(f32),
    Ident(String),
    InitList(Vec<Expr>),
    StructInit(String, Vec<(Option<String>, Expr)>),
    AddrOf(Box<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Member(Box<Expr>, String),
    Call(String, Vec<Expr>),
    MethodCall(Box<Expr>, String, Vec<Expr>),
    Cast(MslType, Box<Expr>),
    AsType(MslType, Box<Expr>),
    Comma(Vec<Expr>),
}

// ---- Preprocessor ----

#[derive(Clone, Debug)]
struct MacroDef {
    params: Option<Vec<String>>,
    variadic: bool,
    body: String,
}

pub fn preprocess(src: &str, user_macros: &[(String, String)]) -> String {
    let mut macros: HashMap<String, MacroDef> = HashMap::new();
    let defaults = [
        ("__METAL_VERSION__", "310"),
        ("__METAL_MACOS__", "1"),
        ("METAL_STDLIB", "1"),
        ("__CLANG__", "1"),
        ("__INT_MAX__", "2147483647"),
        ("INT_MAX", "2147483647"),
        ("UINT_MAX", "4294967295u"),
        ("M_PI_F", "3.14159265f"),
        ("M_PI", "3.14159265f"),
        ("FLT_MAX", "3.402823466e+38f"),
    ];
    for (k, v) in defaults {
        macros.insert(k.into(), MacroDef { params: None, variadic: false, body: v.into() });
    }
    for (k, v) in user_macros {
        macros.insert(k.clone(), MacroDef { params: None, variadic: false, body: v.clone() });
    }

    let no_comments = strip_comments(src);

    // Join backslash line continuations.
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for raw in no_comments.lines() {
        let trimmed = raw.trim_end_matches('\r').trim_end();
        if let Some(prefix) = trimmed.strip_suffix('\\') {
            cur.push_str(prefix);
            cur.push(' ');
        } else {
            cur.push_str(raw.trim_end_matches('\r'));
            lines.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }

    let mut out = String::with_capacity(src.len());
    let mut pending_chunk = String::new();
    // Stack entries: (branch_is_active, any_branch_already_taken)
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let is_active = |st: &[(bool, bool)]| st.iter().all(|&(a, _)| a);

    let flush_chunk = |pending: &mut String, out: &mut String, macros: &HashMap<String, MacroDef>| {
        if !pending.is_empty() {
            let mut expanding = HashSet::new();
            out.push_str(&expand_line(pending, macros, &mut expanding, 0));
            pending.clear();
        }
    };

    for line in lines {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix('#') {
            flush_chunk(&mut pending_chunk, &mut out, &macros);
            let r = rest.trim();
            if let Some(arg) = strip_directive(r, "ifdef") {
                let name = arg.split_whitespace().next().unwrap_or("");
                let cond = macros.contains_key(name);
                let parent_on = is_active(&stack);
                stack.push((parent_on && cond, cond));
            } else if let Some(arg) = strip_directive(r, "ifndef") {
                let name = arg.split_whitespace().next().unwrap_or("");
                let cond = !macros.contains_key(name);
                let parent_on = is_active(&stack);
                stack.push((parent_on && cond, cond));
            } else if let Some(arg) = strip_directive(r, "if") {
                let cond = eval_pp_cond(arg, &macros);
                let parent_on = is_active(&stack);
                stack.push((parent_on && cond, cond));
            } else if let Some(arg) = strip_directive(r, "elif") {
                if let Some(top) = stack.pop() {
                    let parent_on = is_active(&stack);
                    let cond = !top.1 && eval_pp_cond(arg, &macros);
                    stack.push((parent_on && cond, top.1 || cond));
                }
            } else if strip_directive(r, "else").is_some() {
                if let Some(top) = stack.pop() {
                    let parent_on = is_active(&stack);
                    let cond = !top.1;
                    stack.push((parent_on && cond, true));
                }
            } else if strip_directive(r, "endif").is_some() {
                stack.pop();
            } else if is_active(&stack) {
                if let Some(arg) = strip_directive(r, "define") {
                    parse_define(arg, &mut macros);
                } else if let Some(arg) = strip_directive(r, "undef") {
                    let name = arg.split_whitespace().next().unwrap_or("");
                    macros.remove(name);
                }
                // #include, #line, #pragma, #error ignored cleanly
            }
            continue;
        }
        if !is_active(&stack) {
            continue;
        }
        pending_chunk.push_str(&line);
        pending_chunk.push('\n');
    }
    flush_chunk(&mut pending_chunk, &mut out, &macros);
    out
}

fn strip_directive<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(kw)?;
    match rest.as_bytes().first() {
        None => Some(""),
        Some(b) if b.is_ascii_whitespace() || *b == b'(' || *b == b'!' => Some(rest.trim()),
        _ => None,
    }
}

fn parse_define(arg: &str, macros: &mut HashMap<String, MacroDef>) {
    let b = arg.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
        i += 1;
    }
    if i == 0 {
        return;
    }
    let name = arg[..i].to_string();
    // Function-like macro ONLY if `(` immediately follows the identifier (no space).
    if i < b.len() && b[i] == b'(' {
        if let Some(close) = arg[i + 1..].find(')') {
            let plist = &arg[i + 1..i + 1 + close];
            let body = arg[i + 2 + close..].trim().to_string();
            let mut params = Vec::new();
            let mut variadic = false;
            for p in plist.split(',') {
                let pt = p.trim();
                if pt == "..." {
                    variadic = true;
                } else if !pt.is_empty() {
                    params.push(pt.to_string());
                }
            }
            macros.insert(name, MacroDef { params: Some(params), variadic, body });
            return;
        }
    }
    let body = arg[i..].trim().to_string();
    macros.insert(name, MacroDef { params: None, variadic: false, body });
}

fn strip_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            out.push('"');
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                out.push(c as char);
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    out.push(bytes[i] as char);
                    i += 1;
                } else if c == b'"' {
                    break;
                }
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn eval_pp_cond(expr: &str, macros: &HashMap<String, MacroDef>) -> bool {
    // First replace `defined(X)` and `defined X` with 1/0 before expanding object-like macros!
    let pre = eval_pp_defined(expr, macros);
    let mut expanding = HashSet::new();
    let expanded = expand_line(&pre, macros, &mut expanding, 0);
    let toks = pp_tokenize(&expanded, macros);
    let mut p = 0usize;
    pp_eval_or(&toks, &mut p) != 0
}

fn eval_pp_defined(expr: &str, macros: &HashMap<String, MacroDef>) -> String {
    let b = expr.as_bytes();
    let mut out = String::with_capacity(expr.len());
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let ident = &expr[s..i];
            if ident == "defined" {
                while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
                let has_p = i < b.len() && b[i] == b'(';
                if has_p { i += 1; }
                while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
                let ns = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') { i += 1; }
                let mname = &expr[ns..i];
                if has_p {
                    while i < b.len() && b[i] != b')' { i += 1; }
                    if i < b.len() { i += 1; }
                }
                out.push(if macros.contains_key(mname) { '1' } else { '0' });
            } else {
                out.push_str(ident);
            }
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
enum PpTok {
    Num(i64),
    LParen, RParen, Bang, Tilde, OrOr, AndAnd, BitOr, BitXor, BitAnd,
    EqEq, Ne, Lt, Le, Gt, Ge, Shl, Shr, Plus, Minus, Star, Slash, Percent,
}

fn pp_tokenize(expr: &str, _macros: &HashMap<String, MacroDef>) -> Vec<PpTok> {
    let b = expr.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let ident = &expr[s..i];
            if ident == "true" {
                out.push(PpTok::Num(1));
            } else {
                out.push(PpTok::Num(0));
            }
            continue;
        }
        if b[i].is_ascii_digit() {
            let s = i;
            if b[i] == b'0' && i + 1 < b.len() && (b[i + 1] == b'x' || b[i + 1] == b'X') {
                i += 2;
                while i < b.len() && b[i].is_ascii_hexdigit() { i += 1; }
                let n = i64::from_str_radix(&expr[s + 2..i], 16).unwrap_or(0);
                while i < b.len() && matches!(b[i], b'u' | b'U' | b'l' | b'L') { i += 1; }
                out.push(PpTok::Num(n));
            } else {
                while i < b.len() && b[i].is_ascii_digit() { i += 1; }
                let n = expr[s..i].parse::<i64>().unwrap_or(0);
                while i < b.len() && matches!(b[i], b'u' | b'U' | b'l' | b'L') { i += 1; }
                out.push(PpTok::Num(n));
            }
            continue;
        }
        let next = if i + 1 < b.len() { b[i + 1] } else { 0 };
        match (b[i], next) {
            (b'|', b'|') => { out.push(PpTok::OrOr); i += 2; }
            (b'&', b'&') => { out.push(PpTok::AndAnd); i += 2; }
            (b'=', b'=') => { out.push(PpTok::EqEq); i += 2; }
            (b'!', b'=') => { out.push(PpTok::Ne); i += 2; }
            (b'<', b'=') => { out.push(PpTok::Le); i += 2; }
            (b'>', b'=') => { out.push(PpTok::Ge); i += 2; }
            (b'<', b'<') => { out.push(PpTok::Shl); i += 2; }
            (b'>', b'>') => { out.push(PpTok::Shr); i += 2; }
            (b'(', _) => { out.push(PpTok::LParen); i += 1; }
            (b')', _) => { out.push(PpTok::RParen); i += 1; }
            (b'!', _) => { out.push(PpTok::Bang); i += 1; }
            (b'~', _) => { out.push(PpTok::Tilde); i += 1; }
            (b'|', _) => { out.push(PpTok::BitOr); i += 1; }
            (b'^', _) => { out.push(PpTok::BitXor); i += 1; }
            (b'&', _) => { out.push(PpTok::BitAnd); i += 1; }
            (b'<', _) => { out.push(PpTok::Lt); i += 1; }
            (b'>', _) => { out.push(PpTok::Gt); i += 1; }
            (b'+', _) => { out.push(PpTok::Plus); i += 1; }
            (b'-', _) => { out.push(PpTok::Minus); i += 1; }
            (b'*', _) => { out.push(PpTok::Star); i += 1; }
            (b'/', _) => { out.push(PpTok::Slash); i += 1; }
            (b'%', _) => { out.push(PpTok::Percent); i += 1; }
            _ => { i += 1; }
        }
    }
    out
}

fn pp_eval_or(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_and(t, p);
    while t.get(*p) == Some(&PpTok::OrOr) {
        *p += 1;
        let r = pp_eval_and(t, p);
        v = i64::from(v != 0 || r != 0);
    }
    v
}
fn pp_eval_and(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_bitor(t, p);
    while t.get(*p) == Some(&PpTok::AndAnd) {
        *p += 1;
        let r = pp_eval_bitor(t, p);
        v = i64::from(v != 0 && r != 0);
    }
    v
}
fn pp_eval_bitor(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_bitxor(t, p);
    while t.get(*p) == Some(&PpTok::BitOr) {
        *p += 1;
        v |= pp_eval_bitxor(t, p);
    }
    v
}
fn pp_eval_bitxor(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_bitand(t, p);
    while t.get(*p) == Some(&PpTok::BitXor) {
        *p += 1;
        v ^= pp_eval_bitand(t, p);
    }
    v
}
fn pp_eval_bitand(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_eq(t, p);
    while t.get(*p) == Some(&PpTok::BitAnd) {
        *p += 1;
        v &= pp_eval_eq(t, p);
    }
    v
}
fn pp_eval_eq(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_rel(t, p);
    loop {
        match t.get(*p) {
            Some(PpTok::EqEq) => { *p += 1; let r = pp_eval_rel(t, p); v = i64::from(v == r); }
            Some(PpTok::Ne) => { *p += 1; let r = pp_eval_rel(t, p); v = i64::from(v != r); }
            _ => break,
        }
    }
    v
}
fn pp_eval_rel(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_shift(t, p);
    loop {
        match t.get(*p) {
            Some(PpTok::Lt) => { *p += 1; let r = pp_eval_shift(t, p); v = i64::from(v < r); }
            Some(PpTok::Le) => { *p += 1; let r = pp_eval_shift(t, p); v = i64::from(v <= r); }
            Some(PpTok::Gt) => { *p += 1; let r = pp_eval_shift(t, p); v = i64::from(v > r); }
            Some(PpTok::Ge) => { *p += 1; let r = pp_eval_shift(t, p); v = i64::from(v >= r); }
            _ => break,
        }
    }
    v
}
fn pp_eval_shift(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_add(t, p);
    loop {
        match t.get(*p) {
            Some(PpTok::Shl) => { *p += 1; let r = pp_eval_add(t, p); v = v.wrapping_shl(r as u32); }
            Some(PpTok::Shr) => { *p += 1; let r = pp_eval_add(t, p); v = v.wrapping_shr(r as u32); }
            _ => break,
        }
    }
    v
}
fn pp_eval_add(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_mul(t, p);
    loop {
        match t.get(*p) {
            Some(PpTok::Plus) => { *p += 1; v = v.wrapping_add(pp_eval_mul(t, p)); }
            Some(PpTok::Minus) => { *p += 1; v = v.wrapping_sub(pp_eval_mul(t, p)); }
            _ => break,
        }
    }
    v
}
fn pp_eval_mul(t: &[PpTok], p: &mut usize) -> i64 {
    let mut v = pp_eval_unary(t, p);
    loop {
        match t.get(*p) {
            Some(PpTok::Star) => { *p += 1; v = v.wrapping_mul(pp_eval_unary(t, p)); }
            Some(PpTok::Slash) => { *p += 1; let r = pp_eval_unary(t, p); v = if r != 0 { v / r } else { 0 }; }
            Some(PpTok::Percent) => { *p += 1; let r = pp_eval_unary(t, p); v = if r != 0 { v % r } else { 0 }; }
            _ => break,
        }
    }
    v
}
fn pp_eval_unary(t: &[PpTok], p: &mut usize) -> i64 {
    match t.get(*p) {
        Some(PpTok::Bang) => { *p += 1; i64::from(pp_eval_unary(t, p) == 0) }
        Some(PpTok::Tilde) => { *p += 1; !pp_eval_unary(t, p) }
        Some(PpTok::Minus) => { *p += 1; -pp_eval_unary(t, p) }
        Some(PpTok::Plus) => { *p += 1; pp_eval_unary(t, p) }
        Some(PpTok::LParen) => {
            *p += 1;
            let v = pp_eval_or(t, p);
            if t.get(*p) == Some(&PpTok::RParen) { *p += 1; }
            v
        }
        Some(PpTok::Num(n)) => { *p += 1; *n }
        _ => 0,
    }
}

fn expand_line(
    line: &str,
    macros: &HashMap<String, MacroDef>,
    expanding: &mut HashSet<String>,
    depth: usize,
) -> String {
    if macros.is_empty() || depth > 24 {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            out.push('"');
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                out.push(c as char);
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    out.push(bytes[i] as char);
                    i += 1;
                } else if c == b'"' {
                    break;
                }
            }
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &line[start..i];
            if !expanding.contains(ident) {
                if let Some(m) = macros.get(ident) {
                    if let Some(ref params) = m.params {
                        let mut j = i;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < bytes.len() && bytes[j] == b'(' {
                            if let Some((args, after_paren)) = parse_macro_call_args(line, j) {
                                let subst = substitute_macro_body(&m.body, params, m.variadic, &args);
                                expanding.insert(ident.to_string());
                                let expanded = expand_line(&subst, macros, expanding, depth + 1);
                                expanding.remove(ident);
                                out.push_str(&expanded);
                                i = after_paren;
                                continue;
                            }
                        }
                    } else {
                        expanding.insert(ident.to_string());
                        let expanded = expand_line(&m.body, macros, expanding, depth + 1);
                        expanding.remove(ident);
                        out.push_str(&expanded);
                        continue;
                    }
                }
            }
            out.push_str(ident);
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn parse_macro_call_args(s: &str, open_paren: usize) -> Option<(Vec<String>, usize)> {
    let b = s.as_bytes();
    let mut i = open_paren + 1;
    let mut depth = 1i32;
    let mut args = Vec::new();
    let mut cur = String::new();
    while i < b.len() {
        let c = b[i];
        if c == b'(' {
            depth += 1;
            cur.push('(');
        } else if c == b')' {
            depth -= 1;
            if depth == 0 {
                if !cur.trim().is_empty() || !args.is_empty() {
                    args.push(cur.trim().to_string());
                }
                return Some((args, i + 1));
            }
            cur.push(')');
        } else if c == b',' && depth == 1 {
            args.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c as char);
        }
        i += 1;
    }
    None
}

fn substitute_macro_body(body: &str, params: &[String], variadic: bool, args: &[String]) -> String {
    let mut map: HashMap<&str, String> = HashMap::new();
    for (idx, p) in params.iter().enumerate() {
        map.insert(p.as_str(), args.get(idx).cloned().unwrap_or_default());
    }
    if variadic {
        let rest = if args.len() > params.len() {
            args[params.len()..].join(", ")
        } else {
            String::new()
        };
        map.insert("__VA_ARGS__", rest);
    }

    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'#' && bytes[i + 1] == b'#' {
            // Token pasting: strip trailing space before ## and leading space after ##
            while out.ends_with(' ') { out.pop(); }
            i += 2;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() { i += 1; }
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let s = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &body[s..i];
            if let Some(val) = map.get(ident) {
                out.push_str(val);
            } else {
                out.push_str(ident);
            }
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

// ---- Lexer ----

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Int(i64, bool),
    Float(f32),
    LParen, RParen, LBrace, RBrace, LBracket, RBracket,
    Semi, Comma, Dot, Colon, Question,
    Plus, Minus, Star, Slash, Percent,
    Eq, EqEq, Ne, Lt, Le, Gt, Ge,
    And, AndAnd, Or, OrOr, Caret, Bang, Tilde,
    Shl, Shr, PlusEq, MinusEq, StarEq, SlashEq, PercentEq,
    OrEq, AndEq, XorEq, ShlEq, ShrEq,
    PlusPlus, MinusMinus, Arrow, ColonColon,
    Eof,
}

fn lex(src: &str) -> Vec<Tok> {
    let b = src.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'"' {
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' { i += 2; continue; }
                if b[i] == b'"' { i += 1; break; }
                i += 1;
            }
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            toks.push(Tok::Ident(src[s..i].to_string()));
            continue;
        }
        if c.is_ascii_digit() || (c == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_digit()) {
            let s = i;
            let mut is_float = c == b'.';
            if c == b'0' && i + 1 < b.len() && (b[i + 1] == b'x' || b[i + 1] == b'X') {
                i += 2;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let hex = &src[s + 2..i];
                let mut unsigned = false;
                while i < b.len() && matches!(b[i], b'u' | b'U' | b'l' | b'L') {
                    if matches!(b[i], b'u' | b'U') { unsigned = true; }
                    i += 1;
                }
                let v = i64::from_str_radix(hex, 16).unwrap_or(0);
                toks.push(Tok::Int(v, unsigned));
                continue;
            }
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i < b.len() && b[i] == b'.' {
                is_float = true;
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                is_float = true;
                i += 1;
                if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                    i += 1;
                }
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let num_end = i;
            let mut unsigned = false;
            while i < b.len() && matches!(b[i], b'f' | b'F' | b'h' | b'H' | b'u' | b'U' | b'l' | b'L') {
                if matches!(b[i], b'f' | b'F' | b'h' | b'H') { is_float = true; }
                if matches!(b[i], b'u' | b'U') { unsigned = true; }
                i += 1;
            }
            let text = &src[s..num_end];
            if is_float {
                toks.push(Tok::Float(text.parse::<f32>().unwrap_or(0.0)));
            } else {
                toks.push(Tok::Int(text.parse::<i64>().unwrap_or(0), unsigned));
            }
            continue;
        }
        let next = if i + 1 < b.len() { b[i + 1] } else { 0 };
        let next2 = if i + 2 < b.len() { b[i + 2] } else { 0 };
        if c == b'<' && next == b'<' && next2 == b'=' {
            toks.push(Tok::ShlEq);
            i += 3;
            continue;
        }
        if c == b'>' && next == b'>' && next2 == b'=' {
            toks.push(Tok::ShrEq);
            i += 3;
            continue;
        }
        match (c, next) {
            (b'=', b'=') => { toks.push(Tok::EqEq); i += 2; }
            (b'!', b'=') => { toks.push(Tok::Ne); i += 2; }
            (b'<', b'=') => { toks.push(Tok::Le); i += 2; }
            (b'>', b'=') => { toks.push(Tok::Ge); i += 2; }
            (b'&', b'&') => { toks.push(Tok::AndAnd); i += 2; }
            (b'|', b'|') => { toks.push(Tok::OrOr); i += 2; }
            (b'<', b'<') => { toks.push(Tok::Shl); i += 2; }
            (b'>', b'>') => { toks.push(Tok::Shr); i += 2; }
            (b'+', b'=') => { toks.push(Tok::PlusEq); i += 2; }
            (b'-', b'=') => { toks.push(Tok::MinusEq); i += 2; }
            (b'*', b'=') => { toks.push(Tok::StarEq); i += 2; }
            (b'/', b'=') => { toks.push(Tok::SlashEq); i += 2; }
            (b'%', b'=') => { toks.push(Tok::PercentEq); i += 2; }
            (b'|', b'=') => { toks.push(Tok::OrEq); i += 2; }
            (b'&', b'=') => { toks.push(Tok::AndEq); i += 2; }
            (b'^', b'=') => { toks.push(Tok::XorEq); i += 2; }
            (b'+', b'+') => { toks.push(Tok::PlusPlus); i += 2; }
            (b'-', b'-') => { toks.push(Tok::MinusMinus); i += 2; }
            (b'-', b'>') => { toks.push(Tok::Arrow); i += 2; }
            (b':', b':') => { toks.push(Tok::ColonColon); i += 2; }
            _ => {
                let t = match c {
                    b'(' => Some(Tok::LParen),
                    b')' => Some(Tok::RParen),
                    b'{' => Some(Tok::LBrace),
                    b'}' => Some(Tok::RBrace),
                    b'[' => Some(Tok::LBracket),
                    b']' => Some(Tok::RBracket),
                    b';' => Some(Tok::Semi),
                    b',' => Some(Tok::Comma),
                    b'.' => Some(Tok::Dot),
                    b':' => Some(Tok::Colon),
                    b'?' => Some(Tok::Question),
                    b'+' => Some(Tok::Plus),
                    b'-' => Some(Tok::Minus),
                    b'*' => Some(Tok::Star),
                    b'/' => Some(Tok::Slash),
                    b'%' => Some(Tok::Percent),
                    b'=' => Some(Tok::Eq),
                    b'<' => Some(Tok::Lt),
                    b'>' => Some(Tok::Gt),
                    b'&' => Some(Tok::And),
                    b'|' => Some(Tok::Or),
                    b'^' => Some(Tok::Caret),
                    b'!' => Some(Tok::Bang),
                    b'~' => Some(Tok::Tilde),
                    _ => None,
                };
                if let Some(tok) = t {
                    toks.push(tok);
                }
                i += 1;
            }
        }
    }
    toks.push(Tok::Eof);
    toks
}

// ---- Recursive-Descent Parser ----

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    structs: HashMap<String, StructDef>,
    classes: HashMap<String, ClassDef>,
    typedefs: HashMap<String, MslType>,
    /// Memory forms of typedefs, for those whose values take another form.
    mem_typedefs: HashMap<String, MslType>,
    /// The memory form of the type `parse_type` last read, if it has one of its own.
    mem_form: Option<MslType>,
    enum_consts: HashMap<String, i64>,
    func_consts: HashMap<String, (u32, MslType)>,
}

impl Parser {
    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn peek_at(&self, off: usize) -> &Tok {
        self.toks.get(self.pos + off).unwrap_or(&Tok::Eof)
    }

    fn bump(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, expected: &Tok) -> bool {
        if self.peek() == expected {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat_ident(&mut self, name: &str) -> bool {
        if matches!(self.peek(), Tok::Ident(s) if s == name) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn parse_ident(&mut self) -> Result<String, String> {
        match self.bump() {
            Tok::Ident(s) => Ok(s),
            other => Err(format!("expected identifier, got {other:?}")),
        }
    }

    fn skip_qualifiers(&mut self) {
        loop {
            match self.peek() {
                Tok::Ident(s)
                    if matches!(
                        s.as_str(),
                        "const"
                            | "constant"
                            | "device"
                            | "thread"
                            | "threadgroup"
                            | "constexpr"
                            | "static"
                            | "inline"
                            | "volatile"
                            | "restrict"
                            | "uniform"
                            | "typename"
                    ) =>
                {
                    self.bump();
                }
                Tok::Ident(s) if s == "metal" && matches!(self.peek_at(1), Tok::ColonColon) => {
                    self.bump();
                    self.bump();
                }
                // `__attribute__((always_inline))` and the like, which change nothing here.
                Tok::Ident(s) if s == "__attribute__" => {
                    self.bump();
                    let mut depth = 0;
                    loop {
                        match self.peek() {
                            Tok::LParen => depth += 1,
                            Tok::RParen => depth -= 1,
                            Tok::Eof => break,
                            _ => {}
                        }
                        self.bump();
                        if depth == 0 {
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn skip_template_args(&mut self) {
        if self.peek() == &Tok::Lt {
            self.bump();
            let mut depth = 1i32;
            while depth > 0 && self.peek() != &Tok::Eof {
                match self.bump() {
                    Tok::Lt => depth += 1,
                    Tok::Gt => depth -= 1,
                    Tok::Shr => depth -= 2,
                    _ => {}
                }
            }
        }
    }

    fn skip_to_semi_or_block(&mut self) {
        let mut braces = 0i32;
        let mut saw_brace = false;
        while self.peek() != &Tok::Eof {
            match self.bump() {
                Tok::LBrace => {
                    braces += 1;
                    saw_brace = true;
                }
                Tok::RBrace => {
                    braces -= 1;
                    if braces <= 0 {
                        let _ = self.eat(&Tok::Semi);
                        break;
                    }
                }
                Tok::Semi if braces == 0 => {
                    if !saw_brace {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_attrs(&mut self) -> Vec<Attr> {
        let mut out = Vec::new();
        while self.peek() == &Tok::LBracket && self.peek_at(1) == &Tok::LBracket {
            self.bump();
            self.bump();
            while self.peek() != &Tok::RBracket && self.peek() != &Tok::Eof {
                if let Tok::Ident(name) = self.bump() {
                    let (a_num, a_ident, a_off) = if self.eat(&Tok::LParen) {
                        let mut num = None;
                        let mut ident = String::new();
                        let mut offset = 0i32;
                        let mut sign = 1i32;
                        let mut depth = 1;
                        while depth > 0 && self.peek() != &Tok::Eof {
                            match self.bump() {
                                Tok::LParen => depth += 1,
                                Tok::RParen => depth -= 1,
                                Tok::Plus => sign = 1,
                                Tok::Minus => sign = -1,
                                Tok::Int(n, _) => {
                                    if num.is_none() && ident.is_empty() {
                                        num = Some(n as u32);
                                    } else {
                                        offset += sign * (n as i32);
                                        sign = 1;
                                    }
                                }
                                Tok::Ident(s) if ident.is_empty() => ident = s,
                                _ => {}
                            }
                        }
                        (num, ident, offset)
                    } else {
                        (None, String::new(), 0)
                    };
                    let attr = match name.as_str() {
                        "position" => Attr::Position,
                        "point_size" => Attr::PointSize,
                        "point_coord" => Attr::PointCoord,
                        "front_facing" => Attr::FrontFacing,
                        "barycentric_coord" => Attr::Barycentric(false),
                        "center_no_perspective" | "centroid_no_perspective" | "sample_no_perspective" => Attr::Barycentric(true),
                        "vertex_id" => Attr::VertexId,
                        "instance_id" => Attr::InstanceId,
                        "base_instance" => Attr::BaseInstance,
                        "stage_in" => Attr::StageIn,
                        "attribute" => Attr::Attribute(a_num.unwrap_or(0)),
                        "color" => Attr::Color(a_num.unwrap_or(0)),
                        "buffer" => Attr::Buffer(a_num, a_ident, a_off),
                        "texture" => Attr::Texture(a_num.unwrap_or(0)),
                        "sampler" => Attr::Sampler(a_num.unwrap_or(0)),
                        "function_constant" => Attr::FunctionConstant(a_num, a_ident),
                        "thread_position_in_grid" => Attr::ThreadPosInGrid,
                        "thread_position_in_threadgroup" => Attr::ThreadPosInGroup,
                        "threadgroup_position_in_grid" => Attr::GroupPosInGrid,
                        "thread_index_in_threadgroup" => Attr::ThreadIndexInGroup,
                        "threads_per_threadgroup" | "dispatch_threads_per_threadgroup" => Attr::ThreadsPerGroup,
                        "threadgroups_per_grid" => Attr::GroupsPerGrid,
                        "threads_per_grid" => Attr::ThreadsPerGrid,
                        "flat" => Attr::Flat,
                        "user" => {
                            let loc = a_ident
                                .strip_prefix("locn")
                                .and_then(|s| s.parse::<u32>().ok())
                                .or(a_num)
                                .unwrap_or(0);
                            Attr::UserLoc(loc)
                        }
                        _ => Attr::Other(name),
                    };
                    out.push(attr);
                } else {
                    self.bump();
                }
                let _ = self.eat(&Tok::Comma);
            }
            let _ = self.eat(&Tok::RBracket);
            let _ = self.eat(&Tok::RBracket);
        }
        out
    }

    fn is_texture_type_name(s: &str) -> bool {
        matches!(
            s,
            "texture1d"
                | "texture1d_array"
                | "texture2d"
                | "texture2d_array"
                | "texture2d_ms"
                | "texture2d_ms_array"
                | "texture3d"
                | "texturecube"
                | "texturecube_array"
                | "texture_buffer"
                | "depth2d"
                | "depth2d_array"
                | "depth2d_ms"
                | "depth2d_ms_array"
                | "depthcube"
                | "depthcube_array"
        )
    }

    fn is_type_start(&self) -> bool {
        let mut idx = self.pos;
        while let Some(Tok::Ident(s)) = self.toks.get(idx) {
            if matches!(
                s.as_str(),
                "const"
                    | "constant"
                    | "device"
                    | "thread"
                    | "threadgroup"
                    | "constexpr"
                    | "static"
                    | "inline"
                    | "volatile"
                    | "restrict"
                    | "uniform"
            ) {
                idx += 1;
            } else if s == "metal" && matches!(self.toks.get(idx + 1), Some(Tok::ColonColon)) {
                idx += 2;
            } else {
                break;
            }
        }
        match self.toks.get(idx) {
            Some(Tok::Ident(s)) => {
                if Self::builtin_type_name(s).is_some()
                    || Self::is_texture_type_name(s)
                    || s == "sampler"
                    || (matches!(s.as_str(), "vec" | "matrix" | "array")
                        && matches!(self.toks.get(idx + 1), Some(Tok::Lt)))
                    || s.starts_with("_mtl_sampler_")
                    || s == "struct"
                    || self.structs.contains_key(s)
                    || self.classes.contains_key(s)
                    || self.typedefs.contains_key(s)
                {
                    return true;
                }
                if matches!(self.toks.get(idx + 1), Some(Tok::ColonColon)) {
                    if let Some(Tok::Ident(sub)) = self.toks.get(idx + 2) {
                        let q = format!("{s}::{sub}");
                        return self.structs.contains_key(&q)
                            || self.classes.contains_key(&q)
                            || self.typedefs.contains_key(&q);
                    }
                }
                false
            }
            _ => false,
        }
    }

    fn builtin_type_name(s: &str) -> Option<MslType> {
        Some(match s {
            "void" => MslType::Void,
            "bool" => MslType::Bool,
            "bool32_t" | "int" | "int32_t" | "short" | "int16_t" | "char" | "int8_t" | "long" => MslType::Int,
            "uint" | "uint32_t" | "ushort" | "uint16_t" | "uchar" | "uint8_t" | "ulong" | "size_t"
            | "vec3_1010102_Unorm" | "vec3_1010102_Inorm" => MslType::Uint,
            "float" | "half" | "double" => MslType::Float,
            "bool2" | "bvec2" => MslType::Vec(ScalarKind::Bool, 2),
            "bool3" | "bvec3" => MslType::Vec(ScalarKind::Bool, 3),
            "bool4" | "bvec4" => MslType::Vec(ScalarKind::Bool, 4),
            "int2" | "ivec2" | "short2" | "char2" | "packed_int2" => MslType::Vec(ScalarKind::Int, 2),
            "int3" | "ivec3" | "short3" | "char3" | "packed_int3" => MslType::Vec(ScalarKind::Int, 3),
            "int4" | "ivec4" | "short4" | "char4" | "packed_int4" => MslType::Vec(ScalarKind::Int, 4),
            "uint2" | "uvec2" | "ushort2" | "uchar2" | "packed_uint2" => MslType::Vec(ScalarKind::Uint, 2),
            "uint3" | "uvec3" | "ushort3" | "uchar3" | "packed_uint3" => MslType::Vec(ScalarKind::Uint, 3),
            "uint4" | "uvec4" | "ushort4" | "uchar4" | "packed_uint4" => MslType::Vec(ScalarKind::Uint, 4),
            "float2" | "vec2" | "half2" | "packed_float2" | "packed_half2" => MslType::Vec(ScalarKind::Float, 2),
            "float3" | "vec3" | "half3" | "packed_float3" | "packed_half3" => MslType::Vec(ScalarKind::Float, 3),
            "float4" | "vec4" | "half4" | "packed_float4" | "packed_half4" => MslType::Vec(ScalarKind::Float, 4),
            "float2x2" | "mat2" | "mat2x2" | "half2x2" => MslType::Mat(2, 2),
            "float2x3" | "mat2x3" => MslType::Mat(2, 3),
            "float2x4" | "mat2x4" => MslType::Mat(2, 4),
            "float3x2" | "mat3x2" => MslType::Mat(3, 2),
            "float3x3" | "mat3" | "mat3x3" | "half3x3" => MslType::Mat(3, 3),
            "float3x4" | "mat3x4" => MslType::Mat(3, 4),
            "float4x2" | "mat4x2" => MslType::Mat(4, 2),
            "float4x3" | "mat4x3" => MslType::Mat(4, 3),
            "float4x4" | "mat4" | "mat4x4" | "half4x4" => MslType::Mat(4, 4),
            _ => return None,
        })
    }

    fn parse_type(&mut self) -> Result<MslType, String> {
        self.skip_qualifiers();
        let _ = self.eat_ident("struct");
        let mut name = self.parse_ident()?;
        while self.eat(&Tok::ColonColon) {
            let sub = self.parse_ident()?;
            name = format!("{name}::{sub}");
        }
        let name = name.strip_prefix("metal::").map(String::from).unwrap_or(name);
        let name = if name == "unsigned" {
            if matches!(self.peek(), Tok::Ident(_)) {
                let _ = self.bump();
            }
            "uint".to_string()
        } else {
            name
        };

        self.mem_form = MemTy::from_name(&name).map(MslType::Mem).or_else(|| self.mem_typedefs.get(&name).cloned());
        let mem_form = self.mem_form.clone();
        let mut ty = if let Some(bt) = Self::builtin_type_name(&name) {
            bt
        } else if name == "vec" && self.eat(&Tok::Lt) {
            let elem = self.parse_type().unwrap_or(MslType::Float);
            let _ = self.eat(&Tok::Comma);
            let count = match self.bump() {
                Tok::Int(n, _) => (n as u32).clamp(2, 4),
                _ => 4,
            };
            let _ = self.eat(&Tok::Gt);
            let sk = match elem {
                MslType::Int => ScalarKind::Int,
                MslType::Uint => ScalarKind::Uint,
                MslType::Bool => ScalarKind::Bool,
                _ => ScalarKind::Float,
            };
            MslType::Vec(sk, count)
        } else if name == "matrix" && self.eat(&Tok::Lt) {
            let _elem = self.parse_type().unwrap_or(MslType::Float);
            let _ = self.eat(&Tok::Comma);
            let cols = match self.bump() { Tok::Int(n, _) => (n as u32).clamp(2, 4), _ => 4 };
            let _ = self.eat(&Tok::Comma);
            let rows = match self.bump() { Tok::Int(n, _) => (n as u32).clamp(2, 4), _ => 4 };
            let _ = self.eat(&Tok::Gt);
            MslType::Mat(cols, rows)
        } else if name == "array" && self.eat(&Tok::Lt) {
            // Preserve exact std430 byte size for byte/short padding arrays (`array<int8_t, 8>` -> 8B).
            let raw_elem = match self.peek() {
                Tok::Ident(s) => Some(s.clone()),
                _ => None,
            };
            let elem = self.parse_type().unwrap_or(MslType::Float);
            let _ = self.eat(&Tok::Comma);
            let len = match self.bump() { Tok::Int(n, _) => (n as u32).max(1), _ => 1 };
            let _ = self.eat(&Tok::Gt);
            match raw_elem.as_deref() {
                Some("int8_t" | "uint8_t" | "char" | "uchar") => {
                    let words = (len + 3) / 4;
                    MslType::Array(Box::new(MslType::Uint), words.max(1))
                }
                Some("int16_t" | "uint16_t" | "short" | "ushort") => {
                    let words = (len * 2 + 3) / 4;
                    MslType::Array(Box::new(MslType::Uint), words.max(1))
                }
                _ => MslType::Array(Box::new(elem), len),
            }
        } else if name.starts_with("_mtl_sampler_") {
            self.skip_template_args();
            MslType::SamplerWrapper
        } else if Self::is_texture_type_name(&name) {
            let mut is_write = false;
            if self.eat(&Tok::Lt) {
                let mut depth = 1i32;
                while depth > 0 && self.peek() != &Tok::Eof {
                    match self.bump() {
                        Tok::Lt => depth += 1,
                        Tok::Gt => depth -= 1,
                        Tok::Shr => depth -= 2,
                        Tok::Ident(s) if s == "write" || s == "read_write" => is_write = true,
                        _ => {}
                    }
                }
            }
            MslType::Texture2D(is_write)
        } else if name == "sampler" {
            MslType::Sampler
        } else if let Some(td) = self.typedefs.get(&name).cloned() {
            td
        } else {
            self.skip_template_args();
            MslType::Struct(name)
        };

        // What a pointer points at is in memory; a type by itself is a value, and callers that
        // declare memory (struct fields) take `mem_form`.
        let mut pointee = mem_form.clone();
        loop {
            self.skip_qualifiers();
            if self.eat(&Tok::Star) {
                ty = MslType::Ptr(Box::new(pointee.take().unwrap_or(ty)));
            } else if self.eat(&Tok::And) {
                ty = MslType::Ref(Box::new(pointee.take().unwrap_or(ty)));
            } else {
                break;
            }
        }
        self.mem_form = if matches!(ty, MslType::Ptr(_) | MslType::Ref(_)) { None } else { mem_form };
        Ok(ty)
    }

    fn parse_enum_body(&mut self) {
        // Optional underlying type `: uint32_t` before `{`
        if self.eat(&Tok::Colon) {
            let _ = self.parse_type();
        }
        if self.eat(&Tok::LBrace) {
            let mut next_val = 0i64;
            while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
                if let Tok::Ident(ename) = self.bump() {
                    if self.eat(&Tok::Eq) {
                        next_val = self.eval_const_enum_expr();
                    }
                    self.enum_consts.insert(ename, next_val);
                    next_val += 1;
                } else {
                    self.bump();
                }
                let _ = self.eat(&Tok::Comma);
            }
            let _ = self.eat(&Tok::RBrace);
        }
    }

    fn eval_const_enum_expr(&mut self) -> i64 {
        let val = self.eval_const_bitor();
        // Skip any remaining tokens up to `,` or `}` at depth 0
        let mut depth = 0i32;
        while self.peek() != &Tok::Eof {
            match self.peek() {
                Tok::Comma | Tok::RBrace if depth == 0 => break,
                Tok::LParen => { self.bump(); depth += 1; }
                Tok::RParen => {
                    if depth == 0 { break; }
                    self.bump();
                    depth -= 1;
                }
                _ => { self.bump(); }
            }
        }
        val
    }

    fn eval_const_bitor(&mut self) -> i64 {
        let mut v = self.eval_const_bitxor();
        while self.eat(&Tok::Or) {
            v |= self.eval_const_bitxor();
        }
        v
    }
    fn eval_const_bitxor(&mut self) -> i64 {
        let mut v = self.eval_const_bitand();
        while self.eat(&Tok::Caret) {
            v ^= self.eval_const_bitand();
        }
        v
    }
    fn eval_const_bitand(&mut self) -> i64 {
        let mut v = self.eval_const_shift();
        while self.eat(&Tok::And) {
            v &= self.eval_const_shift();
        }
        v
    }
    fn eval_const_shift(&mut self) -> i64 {
        let mut v = self.eval_const_add();
        loop {
            if self.eat(&Tok::Shl) {
                v = v.wrapping_shl(self.eval_const_add() as u32);
            } else if self.eat(&Tok::Shr) {
                v = v.wrapping_shr(self.eval_const_add() as u32);
            } else {
                break;
            }
        }
        v
    }
    fn eval_const_add(&mut self) -> i64 {
        let mut v = self.eval_const_mul();
        loop {
            if self.eat(&Tok::Plus) {
                v = v.wrapping_add(self.eval_const_mul());
            } else if self.eat(&Tok::Minus) {
                v = v.wrapping_sub(self.eval_const_mul());
            } else {
                break;
            }
        }
        v
    }
    fn eval_const_mul(&mut self) -> i64 {
        let mut v = self.eval_const_unary();
        loop {
            if self.eat(&Tok::Star) {
                v = v.wrapping_mul(self.eval_const_unary());
            } else if self.eat(&Tok::Slash) {
                let d = self.eval_const_unary();
                v = if d == 0 { 0 } else { v.wrapping_div(d) };
            } else if self.eat(&Tok::Percent) {
                let d = self.eval_const_unary();
                v = if d == 0 { 0 } else { v.wrapping_rem(d) };
            } else {
                break;
            }
        }
        v
    }
    fn eval_const_unary(&mut self) -> i64 {
        if self.eat(&Tok::Minus) {
            self.eval_const_unary().wrapping_neg()
        } else if self.eat(&Tok::Plus) {
            self.eval_const_unary()
        } else if self.eat(&Tok::Tilde) {
            !self.eval_const_unary()
        } else if self.eat(&Tok::LParen) {
            let v = self.eval_const_bitor();
            let _ = self.eat(&Tok::RParen);
            v
        } else {
            match self.peek().clone() {
                Tok::Int(n, _) => { self.bump(); n }
                Tok::Ident(s) => {
                    self.bump();
                    self.enum_consts.get(&s).copied().unwrap_or(0)
                }
                _ => 0,
            }
        }
    }

    fn parse_const_array_len(&mut self, default_if_empty: u32) -> u32 {
        if self.peek() == &Tok::RBracket {
            let _ = self.eat(&Tok::RBracket);
            return default_if_empty;
        }
        let val = self.eval_const_bitor();
        let mut depth = 0i32;
        while self.peek() != &Tok::Eof {
            match self.peek() {
                Tok::RBracket if depth == 0 => { self.bump(); break; }
                Tok::LBracket => { self.bump(); depth += 1; }
                Tok::RBracket => { self.bump(); depth -= 1; }
                Tok::Semi | Tok::RBrace if depth == 0 => break,
                _ => { self.bump(); }
            }
        }
        val.max(1) as u32
    }

    fn parse_struct_fields(&mut self) -> Result<Vec<StructField>, String> {
        let mut fields = Vec::new();
        while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
            if self.eat(&Tok::Semi) {
                continue;
            }
            if matches!(self.peek(), Tok::Ident(s) if s == "public" || s == "private" || s == "protected")
                && self.peek_at(1) == &Tok::Colon
            {
                self.bump();
                self.bump();
                continue;
            }
            let value_ty = self.parse_type()?;
            let base_ty = self.mem_form.take().unwrap_or(value_ty);
            loop {
                let mut fty = base_ty.clone();
                let fname = self.parse_ident()?;
                let mut attrs = self.parse_attrs();
                if self.peek() == &Tok::LBracket && self.peek_at(1) != &Tok::LBracket {
                    self.bump();
                    let len = self.parse_const_array_len(1);
                    fty = MslType::Array(Box::new(fty), len);
                }
                attrs.extend(self.parse_attrs());
                let init = if self.eat(&Tok::Eq) {
                    self.parse_expr().ok()
                } else {
                    None
                };
                fields.push(StructField { name: fname, ty: fty, attrs, init });
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            let _ = self.eat(&Tok::Semi);
        }
        let _ = self.eat(&Tok::RBrace);
        Ok(fields)
    }

    fn parse_typedef(&mut self, scope_prefix: Option<&str>) -> Result<(), String> {
        if self.eat_ident("enum") {
            let _ = self.eat_ident("class");
            if matches!(self.peek(), Tok::Ident(_)) && self.peek_at(1) == &Tok::LBrace {
                let _ = self.bump();
            }
            self.parse_enum_body();
            if let Ok(alias) = self.parse_ident() {
                self.typedefs.insert(alias, MslType::Int);
            }
            let _ = self.eat(&Tok::Semi);
            return Ok(());
        }
        if self.eat_ident("struct") {
            let tag_name = if matches!(self.peek(), Tok::Ident(_)) && self.peek_at(1) == &Tok::LBrace {
                self.parse_ident().ok()
            } else {
                None
            };
            if self.eat(&Tok::LBrace) {
                let fields = self.parse_struct_fields()?;
                let alias = self.parse_ident().ok().or(tag_name).unwrap_or_else(|| "_anon".into());
                let _ = self.eat(&Tok::Semi);
                self.register_struct(scope_prefix, alias, fields);
                return Ok(());
            }
        }
        if let Ok(ty) = self.parse_type() {
            let mem_form = self.mem_form.take();
            if let Ok(alias) = self.parse_ident() {
                self.typedef_mem_form(scope_prefix, &alias, mem_form);
                self.typedefs.insert(alias.clone(), ty.clone());
                if let Some(p) = scope_prefix {
                    self.typedefs.insert(format!("{p}::{alias}"), ty);
                }
            }
        }
        let _ = self.eat(&Tok::Semi);
        Ok(())
    }

    fn typedef_mem_form(&mut self, scope_prefix: Option<&str>, alias: &str, mem_form: Option<MslType>) {
        if let Some(m) = mem_form {
            if let Some(p) = scope_prefix {
                self.mem_typedefs.insert(format!("{p}::{alias}"), m.clone());
            }
            self.mem_typedefs.insert(alias.to_string(), m);
        }
    }

    /// A struct declared in a class is one type whether it is named `Class::Name` or, inside
    /// the class, `Name`; both names lower to the same SPIR-V type so values copy between them.
    fn register_struct(&mut self, scope_prefix: Option<&str>, name: String, fields: Vec<StructField>) {
        if let Some(p) = scope_prefix {
            let qname = format!("{p}::{name}");
            let same = |d: &StructDef| format!("{:?}", d.fields) == format!("{fields:?}");
            if self.structs.get(&name).is_some_and(|d| !same(d)) {
                // A different top-level struct already has the plain name.
                self.structs.insert(qname.clone(), StructDef { name: qname, fields });
                return;
            }
            self.typedefs.insert(qname, MslType::Struct(name.clone()));
        }
        self.structs.insert(name.clone(), StructDef { name, fields });
    }

    fn parse_class_def(&mut self) -> Result<(), String> {
        let cname = self.parse_ident()?;
        if !self.eat(&Tok::LBrace) {
            self.skip_to_semi_or_block();
            return Ok(());
        }
        let mut fields = Vec::new();
        let mut methods = Vec::new();

        while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
            if self.eat(&Tok::Semi) {
                continue;
            }
            if matches!(self.peek(), Tok::Ident(s) if s == "public" || s == "private" || s == "protected")
                && self.peek_at(1) == &Tok::Colon
            {
                self.bump();
                self.bump();
                continue;
            }
            if self.eat_ident("template") {
                self.skip_template_args();
                self.skip_to_semi_or_block();
                continue;
            }
            if self.eat_ident("typedef") {
                self.parse_typedef(Some(&cname))?;
                continue;
            }
            if self.eat_ident("using") {
                self.parse_using(Some(&cname));
                continue;
            }
            if self.eat_ident("enum") {
                let _ = self.eat_ident("class");
                if matches!(self.peek(), Tok::Ident(_)) {
                    let ename = self.parse_ident().unwrap_or_default();
                    if !ename.is_empty() {
                        self.typedefs.insert(ename, MslType::Uint);
                    }
                }
                self.parse_enum_body();
                let _ = self.eat(&Tok::Semi);
                continue;
            }
            if matches!(self.peek(), Tok::Ident(s) if s == "struct") && matches!(self.peek_at(2), Tok::LBrace) {
                self.bump();
                let sname = self.parse_ident()?;
                let saved_s = self.pos;
                if self.eat(&Tok::LBrace) {
                    if let Ok(sfields) = self.parse_struct_fields() {
                        let _ = self.eat(&Tok::Semi);
                        self.register_struct(Some(&cname), sname, sfields);
                    } else {
                        self.pos = saved_s;
                        self.skip_to_semi_or_block();
                    }
                }
                continue;
            }

            let saved = self.pos;
            let ty = match self.parse_type() {
                Ok(t) => t,
                Err(_) => {
                    self.pos = saved + 1;
                    continue;
                }
            };
            // Skip `operator...` methods
            if matches!(self.peek(), Tok::Ident(s) if s == "operator") {
                self.skip_to_semi_or_block();
                continue;
            }
            let mname = match self.parse_ident() {
                Ok(n) => n,
                Err(_) => {
                    self.skip_to_semi_or_block();
                    continue;
                }
            };
            if self.eat(&Tok::LParen) {
                let params = self.parse_param_list()?;
                let _ = self.eat_ident("const");
                let _ = self.parse_attrs();
                if self.eat(&Tok::LBrace) {
                    let body = self.parse_block_body()?;
                    methods.push(FuncDef { name: mname, stage: None, ret_ty: ty, params, body });
                } else {
                    let _ = self.eat(&Tok::Semi);
                }
            } else {
                let base_ty = ty;
                let mut first = Some(mname);
                loop {
                    let fname = match first.take() {
                        Some(n) => n,
                        None => match self.parse_ident() {
                            Ok(n) => n,
                            Err(_) => break,
                        },
                    };
                    let mut fty = base_ty.clone();
                    if self.peek() == &Tok::LBracket && self.peek_at(1) != &Tok::LBracket {
                        self.bump();
                        let len = self.parse_const_array_len(0);
                        fty = MslType::Array(Box::new(fty), len);
                    }
                    let attrs = self.parse_attrs();
                    let init = if self.eat(&Tok::Eq) {
                        self.parse_expr().ok()
                    } else {
                        None
                    };
                    if let (MslType::Array(ref inner, 0), Some(Expr::InitList(ref elems))) = (&fty, &init) {
                        fty = MslType::Array(inner.clone(), elems.len().max(1) as u32);
                    }
                    fields.push(StructField { name: fname, ty: fty, attrs, init });
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                let _ = self.eat(&Tok::Semi);
            }
        }
        let _ = self.eat(&Tok::RBrace);
        let _ = self.eat(&Tok::Semi);
        self.classes.insert(cname.clone(), ClassDef { name: cname, fields, methods });
        Ok(())
    }

    fn parse_using(&mut self, scope_prefix: Option<&str>) {
        if self.eat_ident("namespace") {
            self.skip_to_semi_or_block();
            return;
        }
        if let Ok(alias) = self.parse_ident() {
            if self.eat(&Tok::Eq) {
                if let Ok(ty) = self.parse_type() {
                    let mem_form = self.mem_form.take();
                    self.typedef_mem_form(scope_prefix, &alias, mem_form);
                    self.typedefs.insert(alias.clone(), ty.clone());
                    if let Some(p) = scope_prefix {
                        self.typedefs.insert(format!("{p}::{alias}"), ty);
                    }
                }
            }
        }
        while self.peek() != &Tok::Semi && self.peek() != &Tok::Eof {
            self.bump();
        }
        let _ = self.eat(&Tok::Semi);
    }

    fn parse_param_list(&mut self) -> Result<Vec<Param>, String> {
        let mut params = Vec::new();
        while self.peek() != &Tok::RParen && self.peek() != &Tok::Eof {
            let mut pty = self.parse_type()?;
            // Handle Blender `_out_sta`/`_inout_sta` parenthesized reference params: `thread float4 (& dataA)`
            let (pname, wrapped_ref) = if self.eat(&Tok::LParen) {
                let is_ref = self.eat(&Tok::And) || self.eat(&Tok::Star);
                let n = if matches!(self.peek(), Tok::Ident(_)) {
                    self.parse_ident()?
                } else {
                    format!("_arg{}", params.len())
                };
                let _ = self.eat(&Tok::RParen);
                (n, is_ref)
            } else if matches!(self.peek(), Tok::Ident(_)) {
                (self.parse_ident()?, false)
            } else {
                (format!("_arg{}", params.len()), false)
            };
            if self.peek() == &Tok::LBracket && self.peek_at(1) != &Tok::LBracket {
                self.bump();
                let len = self.parse_const_array_len(1);
                pty = MslType::Array(Box::new(pty), len);
            }
            if wrapped_ref {
                pty = MslType::Ref(Box::new(pty));
            }
            let pattrs = self.parse_attrs();
            // Skip default parameter values (`= 0`)
            if self.eat(&Tok::Eq) {
                let _ = self.parse_expr();
            }
            params.push(Param { name: pname, ty: pty, attrs: pattrs });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        let _ = self.eat(&Tok::RParen);
        Ok(params)
    }

    fn parse_unit(&mut self) -> Result<ParsedUnit, String> {
        let mut globals = Vec::new();
        let mut functions = Vec::new();

        while self.peek() != &Tok::Eof {
            if self.eat(&Tok::Semi) {
                continue;
            }
            if self.eat_ident("using") {
                self.parse_using(None);
                continue;
            }
            if self.eat_ident("namespace") {
                let _ = self.parse_ident();
                let _ = self.eat(&Tok::LBrace);
                continue;
            }
            if self.eat(&Tok::RBrace) {
                continue;
            }
            if self.eat_ident("template") {
                self.skip_template_args();
                self.skip_to_semi_or_block();
                continue;
            }
            if self.eat_ident("typedef") {
                self.parse_typedef(None)?;
                continue;
            }
            if self.eat_ident("enum") {
                let _ = self.eat_ident("class");
                if matches!(self.peek(), Tok::Ident(_)) {
                    let ename = self.parse_ident().unwrap_or_default();
                    if !ename.is_empty() {
                        self.typedefs.insert(ename, MslType::Uint);
                    }
                }
                self.parse_enum_body();
                let _ = self.eat(&Tok::Semi);
                continue;
            }
            if self.eat_ident("class") {
                self.parse_class_def()?;
                continue;
            }
            if matches!(self.peek(), Tok::Ident(s) if s == "struct") && matches!(self.peek_at(2), Tok::LBrace) {
                self.bump();
                let sname = self.parse_ident()?;
                // If struct contains templates/constructors/methods (like Blender common header structs),
                // check whether it's a pure POD struct or a C++ helper class.
                let saved = self.pos;
                if self.eat(&Tok::LBrace) {
                    if let Ok(fields) = self.parse_struct_fields() {
                        let _ = self.eat(&Tok::Semi);
                        self.register_struct(None, sname, fields);
                    } else {
                        self.pos = saved;
                        self.skip_to_semi_or_block();
                    }
                }
                continue;
            }

            let _leading_attrs = self.parse_attrs();
            let mut stage = None;
            loop {
                if self.eat_ident("vertex") {
                    stage = Some(ShaderStage::Vertex);
                } else if self.eat_ident("fragment") {
                    stage = Some(ShaderStage::Fragment);
                } else if self.eat_ident("kernel") {
                    stage = Some(ShaderStage::Compute);
                } else {
                    break;
                }
            }

            let start_pos = self.pos;
            let ty = match self.parse_type() {
                Ok(t) => t,
                Err(_) => {
                    self.pos = start_pos + 1;
                    continue;
                }
            };
            // Skip operator overloads (`inline bool operator==(...) { ... }`)
            if matches!(self.peek(), Tok::Ident(s) if s == "operator") {
                self.skip_to_semi_or_block();
                continue;
            }
            let name = match self.parse_ident() {
                Ok(n) => n,
                Err(_) => {
                    self.skip_to_semi_or_block();
                    continue;
                }
            };

            // `constexpr sampler s(coord::normalized, address::clamp_to_edge, filter::linear);`
            // or `constexpr sampler s {};` at module scope
            if stage.is_none() && ty == MslType::Sampler {
                let mut depth = 0i32;
                while self.peek() != &Tok::Eof {
                    match self.peek() {
                        Tok::Semi if depth == 0 => {
                            self.bump();
                            break;
                        }
                        Tok::LParen | Tok::LBrace | Tok::LBracket => {
                            depth += 1;
                            self.bump();
                        }
                        Tok::RParen | Tok::RBrace | Tok::RBracket => {
                            depth = (depth - 1).max(0);
                            self.bump();
                        }
                        _ => {
                            self.bump();
                        }
                    }
                }
                globals.push(GlobalConst {
                    name,
                    ty: MslType::Sampler,
                    init: None,
                    attrs: Vec::new(),
                });
                continue;
            }

            if self.eat(&Tok::LParen) {
                let params = match self.parse_param_list() {
                    Ok(p) => p,
                    Err(_) => {
                        self.skip_to_semi_or_block();
                        continue;
                    }
                };
                let _fn_attrs = self.parse_attrs();
                if self.eat(&Tok::LBrace) {
                    match self.parse_block_body() {
                        Ok(body) => functions.push(FuncDef { name, stage, ret_ty: ty, params, body }),
                        Err(e) if stage.is_some() => return Err(e),
                        Err(_) => {}
                    }
                } else {
                    let _ = self.eat(&Tok::Semi);
                }
            } else {
                let mut gty = ty;
                if self.peek() == &Tok::LBracket && self.peek_at(1) != &Tok::LBracket {
                    self.bump();
                    let len = if let Tok::Int(n, _) = self.peek().clone() {
                        self.bump();
                        n.max(1) as u32
                    } else {
                        0
                    };
                    let _ = self.eat(&Tok::RBracket);
                    gty = MslType::Array(Box::new(gty), len);
                }
                let attrs = self.parse_attrs();
                let init = if self.eat(&Tok::Eq) {
                    self.parse_expr().ok()
                } else {
                    None
                };
                if let (MslType::Array(ref inner, 0), Some(Expr::InitList(ref elems))) = (&gty, &init) {
                    gty = MslType::Array(inner.clone(), elems.len().max(1) as u32);
                }
                let _ = self.eat(&Tok::Semi);
                if let Some(fc_idx) = attrs.iter().find_map(|a| match a {
                    Attr::FunctionConstant(Some(n), _) => Some(*n),
                    _ => None,
                }) {
                    self.func_consts.insert(name.clone(), (fc_idx, gty.clone()));
                } else {
                    globals.push(GlobalConst { name, ty: gty, init, attrs });
                }
            }
        }

        Ok(ParsedUnit {
            structs: std::mem::take(&mut self.structs),
            classes: std::mem::take(&mut self.classes),
            typedefs: std::mem::take(&mut self.typedefs),
            globals,
            functions,
            func_consts: std::mem::take(&mut self.func_consts),
            enum_consts: std::mem::take(&mut self.enum_consts),
        })
    }

    fn parse_block_body(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
            if self.eat(&Tok::Semi) {
                continue;
            }
            stmts.push(self.parse_stmt()?);
        }
        let _ = self.eat(&Tok::RBrace);
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        if self.eat(&Tok::LBrace) {
            return Ok(Stmt::Block(self.parse_block_body()?));
        }
        if self.eat_ident("return") {
            let e = if self.peek() == &Tok::Semi { None } else { Some(self.parse_expr()?) };
            let _ = self.eat(&Tok::Semi);
            return Ok(Stmt::Return(e));
        }
        if self.eat_ident("discard_fragment") {
            let _ = self.eat(&Tok::LParen);
            let _ = self.eat(&Tok::RParen);
            let _ = self.eat(&Tok::Semi);
            return Ok(Stmt::Discard);
        }
        if self.eat_ident("break") {
            let _ = self.eat(&Tok::Semi);
            return Ok(Stmt::Break);
        }
        if self.eat_ident("continue") {
            let _ = self.eat(&Tok::Semi);
            return Ok(Stmt::Continue);
        }
        if self.eat_ident("do") {
            let body = self.parse_stmt_as_vec()?;
            if !self.eat_ident("while") {
                return Err("`do` without `while`".into());
            }
            let _ = self.eat(&Tok::LParen);
            let cond = self.parse_expr()?;
            let _ = self.eat(&Tok::RParen);
            let _ = self.eat(&Tok::Semi);
            return Ok(Stmt::DoWhile { body, cond });
        }
        if self.eat_ident("if") {
            let _ = self.eat(&Tok::LParen);
            let cond = self.parse_expr()?;
            let _ = self.eat(&Tok::RParen);
            let then_branch = self.parse_stmt_as_vec()?;
            let else_branch = if self.eat_ident("else") {
                self.parse_stmt_as_vec()?
            } else {
                Vec::new()
            };
            return Ok(Stmt::If { cond, then_branch, else_branch });
        }
        if self.eat_ident("while") {
            let _ = self.eat(&Tok::LParen);
            let cond = self.parse_expr()?;
            let _ = self.eat(&Tok::RParen);
            let body = self.parse_stmt_as_vec()?;
            return Ok(Stmt::While { cond, body });
        }
        if self.eat_ident("for") {
            let _ = self.eat(&Tok::LParen);
            let init = if self.eat(&Tok::Semi) {
                None
            } else {
                Some(Box::new(self.parse_stmt()?))
            };
            let cond = if self.peek() == &Tok::Semi { None } else { Some(self.parse_expr()?) };
            let _ = self.eat(&Tok::Semi);
            let step = if self.peek() == &Tok::RParen { None } else { Some(self.parse_comma_expr()?) };
            let _ = self.eat(&Tok::RParen);
            let body = self.parse_stmt_as_vec()?;
            return Ok(Stmt::For { init, cond, step, body });
        }
        if self.eat_ident("switch") {
            let _ = self.eat(&Tok::LParen);
            let expr = self.parse_expr()?;
            let _ = self.eat(&Tok::RParen);
            let _ = self.eat(&Tok::LBrace);
            let mut cases: Vec<(Vec<Option<i64>>, Vec<Stmt>)> = Vec::new();
            let mut pending_labels: Vec<Option<i64>> = Vec::new();
            while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
                if self.eat_ident("case") {
                    let val = self.eval_const_bitor();
                    while self.peek() != &Tok::Colon && self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
                        self.bump();
                    }
                    let _ = self.eat(&Tok::Colon);
                    pending_labels.push(Some(val));
                } else if self.eat_ident("default") {
                    let _ = self.eat(&Tok::Colon);
                    pending_labels.push(None);
                } else {
                    let mut stmts = Vec::new();
                    while self.peek() != &Tok::RBrace
                        && self.peek() != &Tok::Eof
                        && !matches!(self.peek(), Tok::Ident(s) if s == "case" || s == "default")
                    {
                        if self.eat(&Tok::Semi) { continue; }
                        stmts.push(self.parse_stmt()?);
                    }
                    cases.push((std::mem::take(&mut pending_labels), stmts));
                }
            }
            if !pending_labels.is_empty() {
                cases.push((pending_labels, Vec::new()));
            }
            let _ = self.eat(&Tok::RBrace);
            return Ok(Stmt::Switch { expr, cases });
        }
        if self.is_type_start() && !matches!(self.peek_at(1), Tok::LParen) {
            let saved = self.pos;
            if let Ok(mut ty) = self.parse_type() {
                if let Ok(name) = self.parse_ident() {
                    if ty == MslType::Sampler {
                        let mut depth = 0i32;
                        while self.peek() != &Tok::Eof {
                            match self.peek() {
                                Tok::Semi if depth == 0 => {
                                    self.bump();
                                    break;
                                }
                                Tok::LParen | Tok::LBrace | Tok::LBracket => {
                                    depth += 1;
                                    self.bump();
                                }
                                Tok::RParen | Tok::RBrace | Tok::RBracket => {
                                    depth = (depth - 1).max(0);
                                    self.bump();
                                }
                                _ => {
                                    self.bump();
                                }
                            }
                        }
                        return Ok(Stmt::VarDecl { name, ty: MslType::Sampler, init: None });
                    }
                    if self.peek() == &Tok::LBracket && self.peek_at(1) != &Tok::LBracket {
                        self.bump();
                        let len = self.parse_const_array_len(0);
                        ty = MslType::Array(Box::new(ty), len);
                    }
                    let init = if self.eat(&Tok::Eq) {
                        Some(self.parse_expr()?)
                    } else if self.eat(&Tok::LParen) {
                        let mut args = Vec::new();
                        while self.peek() != &Tok::RParen && self.peek() != &Tok::Eof {
                            args.push(self.parse_expr()?);
                            if !self.eat(&Tok::Comma) {
                                break;
                            }
                        }
                        let _ = self.eat(&Tok::RParen);
                        Some(Expr::InitList(args))
                    } else {
                        None
                    };
                    if let (MslType::Array(ref inner, 0), Some(Expr::InitList(ref elems))) = (&ty, &init) {
                        ty = MslType::Array(inner.clone(), elems.len().max(1) as u32);
                    }
                    if matches!(ty, MslType::Int | MslType::Uint) {
                        if let Some(ref ie) = init {
                            if let Some(cv) = self.try_eval_const_expr(ie) {
                                self.enum_consts.insert(name.clone(), cv);
                            }
                        }
                    }
                    let mut decls = vec![Stmt::VarDecl { name, ty: ty.clone(), init }];
                    while self.eat(&Tok::Comma) {
                        if let Ok(n2) = self.parse_ident() {
                            let mut ty2 = ty.clone();
                            if self.peek() == &Tok::LBracket && self.peek_at(1) != &Tok::LBracket {
                                self.bump();
                                let len = self.parse_const_array_len(0);
                                ty2 = MslType::Array(Box::new(ty2), len);
                            }
                            let i2 = if self.eat(&Tok::Eq) {
                                Some(self.parse_expr()?)
                            } else if self.eat(&Tok::LParen) {
                                Some(Expr::InitList(self.parse_arg_list()?))
                            } else {
                                None
                            };
                            decls.push(Stmt::VarDecl { name: n2, ty: ty2, init: i2 });
                        }
                    }
                    let _ = self.eat(&Tok::Semi);
                    return if decls.len() == 1 {
                        Ok(decls.pop().unwrap())
                    } else {
                        Ok(Stmt::Multi(decls))
                    };
                }
            }
            self.pos = saved;
        }
        let e = self.parse_comma_expr()?;
        let _ = self.eat(&Tok::Semi);
        Ok(Stmt::Expr(e))
    }

    fn try_eval_const_expr(&self, expr: &Expr) -> Option<i64> {
        match expr {
            Expr::IntLit(n, _) => Some(*n),
            Expr::Ident(s) => self.enum_consts.get(s).copied(),
            Expr::Unary(UnOp::Neg, a) => Some(self.try_eval_const_expr(a)?.wrapping_neg()),
            Expr::Unary(UnOp::BitNot, a) => Some(!self.try_eval_const_expr(a)?),
            Expr::Binary(op, a, b) => {
                let l = self.try_eval_const_expr(a)?;
                let r = self.try_eval_const_expr(b)?;
                match op {
                    BinOp::Add => Some(l.wrapping_add(r)),
                    BinOp::Sub => Some(l.wrapping_sub(r)),
                    BinOp::Mul => Some(l.wrapping_mul(r)),
                    BinOp::Div if r != 0 => Some(l.wrapping_div(r)),
                    BinOp::Mod if r != 0 => Some(l.wrapping_rem(r)),
                    BinOp::Shl => Some(l.wrapping_shl(r as u32)),
                    BinOp::Shr => Some(l.wrapping_shr(r as u32)),
                    BinOp::BitOr => Some(l | r),
                    BinOp::BitAnd => Some(l & r),
                    BinOp::BitXor => Some(l ^ r),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn parse_comma_expr(&mut self) -> Result<Expr, String> {
        let first = self.parse_expr()?;
        if self.peek() != &Tok::Comma {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat(&Tok::Comma) {
            items.push(self.parse_expr()?);
        }
        Ok(Expr::Comma(items))
    }

    fn parse_stmt_as_vec(&mut self) -> Result<Vec<Stmt>, String> {
        if self.eat(&Tok::LBrace) {
            self.parse_block_body()
        } else {
            Ok(vec![self.parse_stmt()?])
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_assign()
    }

    fn parse_assign(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_ternary()?;
        let op = match self.peek() {
            Tok::Eq => Some(BinOp::Assign),
            Tok::PlusEq => Some(BinOp::AddAssign),
            Tok::MinusEq => Some(BinOp::SubAssign),
            Tok::StarEq => Some(BinOp::MulAssign),
            Tok::SlashEq => Some(BinOp::DivAssign),
            Tok::PercentEq => Some(BinOp::ModAssign),
            Tok::OrEq => Some(BinOp::BitOrAssign),
            Tok::AndEq => Some(BinOp::BitAndAssign),
            Tok::XorEq => Some(BinOp::BitXorAssign),
            Tok::ShlEq => Some(BinOp::ShlAssign),
            Tok::ShrEq => Some(BinOp::ShrAssign),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let rhs = self.parse_assign()?;
            Ok(Expr::Binary(op, Box::new(lhs), Box::new(rhs)))
        } else {
            Ok(lhs)
        }
    }

    fn parse_ternary(&mut self) -> Result<Expr, String> {
        let c = self.parse_or()?;
        if self.eat(&Tok::Question) {
            let t = self.parse_expr()?;
            let _ = self.eat(&Tok::Colon);
            let f = self.parse_ternary()?;
            Ok(Expr::Ternary(Box::new(c), Box::new(t), Box::new(f)))
        } else {
            Ok(c)
        }
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_and()?;
        while self.eat(&Tok::OrOr) {
            let rhs = self.parse_and()?;
            lhs = Expr::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_bitor()?;
        while self.eat(&Tok::AndAnd) {
            let rhs = self.parse_bitor()?;
            lhs = Expr::Binary(BinOp::And, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_bitor(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_bitxor()?;
        while self.eat(&Tok::Or) {
            let rhs = self.parse_bitxor()?;
            lhs = Expr::Binary(BinOp::BitOr, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_bitxor(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_bitand()?;
        while self.eat(&Tok::Caret) {
            let rhs = self.parse_bitand()?;
            lhs = Expr::Binary(BinOp::BitXor, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_bitand(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_eq()?;
        while self.eat(&Tok::And) {
            let rhs = self.parse_eq()?;
            lhs = Expr::Binary(BinOp::BitAnd, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_rel()?;
        loop {
            let op = match self.peek() {
                Tok::EqEq => BinOp::Eq,
                Tok::Ne => BinOp::Ne,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_rel()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_shift()?;
        loop {
            let op = match self.peek() {
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_shift()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Tok::Shl => BinOp::Shl,
                Tok::Shr => BinOp::Shr,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Mod,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Tok::Minus => {
                self.bump();
                Ok(Expr::Unary(UnOp::Neg, Box::new(self.parse_unary()?)))
            }
            Tok::Plus => {
                self.bump();
                self.parse_unary()
            }
            Tok::Bang => {
                self.bump();
                Ok(Expr::Unary(UnOp::Not, Box::new(self.parse_unary()?)))
            }
            Tok::Tilde => {
                self.bump();
                Ok(Expr::Unary(UnOp::BitNot, Box::new(self.parse_unary()?)))
            }
            Tok::And => {
                self.bump();
                Ok(Expr::AddrOf(Box::new(self.parse_unary()?)))
            }
            Tok::Star => {
                self.bump();
                self.parse_unary()
            }
            Tok::PlusPlus => {
                self.bump();
                let target = self.parse_unary()?;
                Ok(Expr::Binary(BinOp::AddAssign, Box::new(target), Box::new(Expr::IntLit(1, false))))
            }
            Tok::MinusMinus => {
                self.bump();
                let target = self.parse_unary()?;
                Ok(Expr::Binary(BinOp::SubAssign, Box::new(target), Box::new(Expr::IntLit(1, false))))
            }
            Tok::LParen => {
                let saved = self.pos;
                self.bump();
                if self.is_type_start() {
                    if let Ok(ty) = self.parse_type() {
                        if self.eat(&Tok::RParen) {
                            if let Ok(inner) = self.parse_unary() {
                                return Ok(Expr::Cast(ty, Box::new(inner)));
                            }
                        }
                    }
                }
                self.pos = saved;
                self.parse_postfix()
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_primary()?;
        loop {
            if self.eat(&Tok::LBracket) {
                let idx = self.parse_expr()?;
                let _ = self.eat(&Tok::RBracket);
                e = Expr::Index(Box::new(e), Box::new(idx));
            } else if self.eat(&Tok::Dot) || self.eat(&Tok::Arrow) {
                let field = self.parse_ident()?;
                if self.eat(&Tok::LParen) {
                    let args = self.parse_arg_list()?;
                    e = Expr::MethodCall(Box::new(e), field, args);
                } else {
                    e = Expr::Member(Box::new(e), field);
                }
            } else if self.eat(&Tok::PlusPlus) {
                e = Expr::Binary(BinOp::AddAssign, Box::new(e), Box::new(Expr::IntLit(1, false)));
            } else if self.eat(&Tok::MinusMinus) {
                e = Expr::Binary(BinOp::SubAssign, Box::new(e), Box::new(Expr::IntLit(1, false)));
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn parse_arg_list(&mut self) -> Result<Vec<Expr>, String> {
        let mut args = Vec::new();
        while self.peek() != &Tok::RParen && self.peek() != &Tok::Eof {
            args.push(self.parse_expr()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        let _ = self.eat(&Tok::RParen);
        Ok(args)
    }

    fn parse_designated_init_entries(&mut self) -> Result<Vec<(Option<String>, Expr)>, String> {
        let mut entries = Vec::new();
        while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
            let field = if self.eat(&Tok::Dot) {
                let fname = self.parse_ident()?;
                let _ = self.eat(&Tok::Eq);
                Some(fname)
            } else {
                None
            };
            let val = self.parse_expr()?;
            entries.push((field, val));
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        let _ = self.eat(&Tok::RBrace);
        Ok(entries)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.bump() {
            Tok::Int(v, u) => Ok(Expr::IntLit(v, u)),
            Tok::Float(v) => Ok(Expr::FloatLit(v)),
            Tok::LParen => {
                if self.eat(&Tok::RParen) {
                    return Ok(Expr::IntLit(0, false));
                }
                let e = self.parse_comma_expr()?;
                let _ = self.eat(&Tok::RParen);
                Ok(e)
            }
            Tok::LBrace => {
                if self.peek() == &Tok::Dot {
                    let entries = self.parse_designated_init_entries()?;
                    return Ok(Expr::StructInit(String::new(), entries));
                }
                let mut elems = Vec::new();
                while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
                    elems.push(self.parse_expr()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                let _ = self.eat(&Tok::RBrace);
                Ok(Expr::InitList(elems))
            }
            Tok::Ident(mut name) => {
                while self.eat(&Tok::ColonColon) {
                    let sub = self.parse_ident()?;
                    if name == "metal" || name == "std" {
                        name = sub;
                    } else if self.enum_consts.contains_key(&sub) {
                        name = sub;
                    } else {
                        name = format!("{name}::{sub}");
                    }
                }
                if (name == "sizeof" || name == "alignof") && self.eat(&Tok::LParen) {
                    let mut depth = 1i32;
                    while depth > 0 && self.peek() != &Tok::Eof {
                        match self.bump() {
                            Tok::LParen => depth += 1,
                            Tok::RParen => depth -= 1,
                            _ => {}
                        }
                    }
                    return Ok(Expr::IntLit(4, false));
                }
                if (name == "as_type" || name == "reinterpret_cast") && self.eat(&Tok::Lt) {
                    let target_ty = self.parse_type()?;
                    let _ = self.eat(&Tok::Gt);
                    let _ = self.eat(&Tok::LParen);
                    let inner = self.parse_expr()?;
                    let _ = self.eat(&Tok::RParen);
                    return Ok(Expr::AsType(target_ty, Box::new(inner)));
                }
                if (name == "static_cast" || name == "const_cast") && self.eat(&Tok::Lt) {
                    let target_ty = self.parse_type()?;
                    let _ = self.eat(&Tok::Gt);
                    let _ = self.eat(&Tok::LParen);
                    let inner = self.parse_expr()?;
                    let _ = self.eat(&Tok::RParen);
                    return Ok(Expr::Cast(target_ty, Box::new(inner)));
                }
                if name == "vec" && self.peek() == &Tok::Lt {
                    let saved = self.pos;
                    self.bump();
                    if let Ok(elem) = self.parse_type() {
                        if self.eat(&Tok::Comma) {
                            if let Tok::Int(n, _) = self.bump() {
                                if self.eat(&Tok::Gt) && self.eat(&Tok::LParen) {
                                    let args = self.parse_arg_list()?;
                                    let ctor = match (elem, n.clamp(2, 4)) {
                                        (MslType::Int, 2) => "int2",
                                        (MslType::Int, 3) => "int3",
                                        (MslType::Int, _) => "int4",
                                        (MslType::Uint, 2) => "uint2",
                                        (MslType::Uint, 3) => "uint3",
                                        (MslType::Uint, _) => "uint4",
                                        (MslType::Bool, 2) => "bool2",
                                        (MslType::Bool, 3) => "bool3",
                                        (MslType::Bool, _) => "bool4",
                                        (_, 2) => "float2",
                                        (_, 3) => "float3",
                                        _ => "float4",
                                    };
                                    return Ok(Expr::Call(ctor.to_string(), args));
                                }
                            }
                        }
                    }
                    self.pos = saved;
                }
                // Generic template function call `func<T, ...>(args...)`
                if self.peek() == &Tok::Lt {
                    let saved = self.pos;
                    self.bump();
                    let mut depth = 1i32;
                    let mut ok = true;
                    while depth > 0 && self.peek() != &Tok::Eof {
                        match self.bump() {
                            Tok::Lt => depth += 1,
                            Tok::Gt => depth -= 1,
                            Tok::Shr => depth -= 2,
                            Tok::Semi | Tok::LBrace | Tok::RBrace => { ok = false; break; }
                            _ => {}
                        }
                    }
                    if ok && depth == 0 && self.eat(&Tok::LParen) {
                        let args = self.parse_arg_list()?;
                        return Ok(Expr::Call(name, args));
                    }
                    self.pos = saved;
                }
                if name == "true" {
                    return Ok(Expr::BoolLit(true));
                }
                if name == "false" {
                    return Ok(Expr::BoolLit(false));
                }
                if self.peek() == &Tok::LBrace
                    && (self.structs.contains_key(&name)
                        || self.classes.contains_key(&name)
                        || self.typedefs.contains_key(&name))
                {
                    self.bump();
                    let entries = self.parse_designated_init_entries()?;
                    return Ok(Expr::StructInit(name, entries));
                }
                if self.eat(&Tok::LParen) {
                    let args = self.parse_arg_list()?;
                    return Ok(Expr::Call(name, args));
                }
                Ok(Expr::Ident(name))
            }
            other => Err(format!("unexpected token in expression: {other:?}")),
        }
    }
}

/// The value type a built-in type name stands for.
pub fn builtin_type_name(name: &str) -> Option<MslType> {
    Parser::builtin_type_name(name)
}

pub fn parse_msl(source: &str, user_macros: &[(String, String)]) -> Result<ParsedUnit, String> {
    let pp = preprocess(source, user_macros);
    let toks = lex(&pp);
    let mut parser = Parser {
        toks,
        pos: 0,
        structs: HashMap::new(),
        classes: HashMap::new(),
        mem_typedefs: HashMap::new(),
        mem_form: None,
        typedefs: HashMap::new(),
        enum_consts: HashMap::new(),
        func_consts: HashMap::new(),
    };
    parser.parse_unit()
}
