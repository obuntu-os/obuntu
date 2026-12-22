//! MSL semantic type system, struct layout engine, symbol/template registry,
//! and compile-time constant expression evaluator.

#![allow(dead_code)]

use super::ast::*;
use crate::frameworks::metal::abi::{ConstMap, ConstVal};
use crate::frameworks::metal::spirv_builder::*;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scalar {
    Bool,
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F16,
    F32,
    F64,
}

impl Scalar {
    pub fn is_float(self) -> bool {
        matches!(self, Scalar::F16 | Scalar::F32 | Scalar::F64)
    }
    pub fn is_signed_int(self) -> bool {
        matches!(self, Scalar::I8 | Scalar::I16 | Scalar::I32 | Scalar::I64)
    }
    pub fn is_unsigned_int(self) -> bool {
        matches!(self, Scalar::U8 | Scalar::U16 | Scalar::U32 | Scalar::U64)
    }
    pub fn is_int(self) -> bool {
        self.is_signed_int() || self.is_unsigned_int()
    }
    pub fn bytes(self) -> u32 {
        match self {
            Scalar::Bool | Scalar::I8 | Scalar::U8 => 1,
            Scalar::I16 | Scalar::U16 | Scalar::F16 => 2,
            Scalar::I32 | Scalar::U32 | Scalar::F32 => 4,
            Scalar::I64 | Scalar::U64 | Scalar::F64 => 8,
        }
    }
    pub fn bits(self) -> u32 {
        self.bytes() * 8
    }
    pub fn spv(self, b: &mut SpvBuilder) -> u32 {
        match self {
            Scalar::Bool => b.ty_bool(),
            Scalar::I8 => b.ty_int(8, 1),
            Scalar::U8 => b.ty_int(8, 0),
            Scalar::I16 => b.ty_int(16, 1),
            Scalar::U16 => b.ty_int(16, 0),
            Scalar::I32 => b.ty_int(32, 1),
            Scalar::U32 => b.ty_int(32, 0),
            Scalar::I64 => b.ty_int(64, 1),
            Scalar::U64 => b.ty_int(64, 0),
            Scalar::F16 => b.ty_float(16),
            Scalar::F32 => b.ty_float(32),
            Scalar::F64 => b.ty_float(64),
        }
    }
    /// Promote two scalar arithmetic types (usual C/MSL arithmetic conversions).
    pub fn promote(a: Scalar, b: Scalar) -> Scalar {
        if a == b {
            return a;
        }
        if a.is_float() || b.is_float() {
            let max_bits = match (a.is_float(), b.is_float()) {
                (true, true) => a.bits().max(b.bits()),
                (true, false) => a.bits(),
                (false, true) => b.bits(),
                _ => 32,
            };
            return match max_bits {
                64 => Scalar::F64,
                16 => Scalar::F16,
                _ => Scalar::F32,
            };
        }
        let max_bits = a.bits().max(b.bits()).max(32);
        let unsigned = (a.is_unsigned_int() && a.bits() >= b.bits()) || (b.is_unsigned_int() && b.bits() >= a.bits());
        match (max_bits, unsigned) {
            (64, true) => Scalar::U64,
            (64, false) => Scalar::I64,
            (_, true) => Scalar::U32,
            (_, false) => Scalar::I32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TexDim {
    D1,
    D1Array,
    D2,
    D2Array,
    D2MS,
    D2MSArray,
    D3,
    Cube,
    CubeArray,
    Buffer,
}

impl TexDim {
    pub fn spv_dim(self) -> (u32, u32, u32) {
        // (Dim, Arrayed, MS)
        match self {
            TexDim::D1 => (DIM_1D, 0, 0),
            TexDim::D1Array => (DIM_1D, 1, 0),
            TexDim::D2 => (DIM_2D, 0, 0),
            TexDim::D2Array => (DIM_2D, 1, 0),
            TexDim::D2MS => (DIM_2D, 0, 1),
            TexDim::D2MSArray => (DIM_2D, 1, 1),
            TexDim::D3 => (DIM_3D, 0, 0),
            TexDim::Cube => (DIM_CUBE, 0, 0),
            TexDim::CubeArray => (DIM_CUBE, 1, 0),
            TexDim::Buffer => (DIM_BUFFER, 0, 0),
        }
    }
    pub fn coord_dims(self) -> u8 {
        match self {
            TexDim::D1 | TexDim::Buffer => 1,
            TexDim::D1Array | TexDim::D2 | TexDim::D2MS => 2,
            TexDim::D2Array | TexDim::D2MSArray | TexDim::D3 | TexDim::Cube => 3,
            TexDim::CubeArray => 4,
        }
    }
    /// Number of components returned by SPIR-V `OpImageQuerySize` / `OpImageQuerySizeLod`.
    pub fn query_size_dims(self) -> u8 {
        match self {
            TexDim::D1 | TexDim::Buffer => 1,
            TexDim::D1Array | TexDim::D2 | TexDim::D2MS | TexDim::Cube => 2,
            TexDim::D2Array | TexDim::D2MSArray | TexDim::D3 | TexDim::CubeArray => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TexAccess {
    Sample,
    Read,
    Write,
    ReadWrite,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Void,
    Scalar(Scalar),
    /// Vector of `n` (2..=4) scalars; `packed` means tight alignment (packed_float3 = 12B).
    Vec(Scalar, u8, bool),
    /// Column-major matrix of `cols` vectors of `rows` scalars.
    Mat(Scalar, u8, u8),
    Array(Box<Ty>, u32),
    Struct(String),
    Ptr(Space, Box<Ty>),
    Ref(Space, Box<Ty>),
    Texture {
        dim: TexDim,
        elem: Scalar,
        access: TexAccess,
        depth: bool,
    },
    Sampler,
    Atomic(Scalar),
}

impl Ty {
    pub fn vec(s: Scalar, n: u8) -> Ty {
        if n <= 1 { Ty::Scalar(s) } else { Ty::Vec(s, n, false) }
    }
    pub fn scalar(&self) -> Option<Scalar> {
        match self {
            Ty::Scalar(s) | Ty::Vec(s, _, _) | Ty::Mat(s, _, _) | Ty::Atomic(s) => Some(*s),
            _ => None,
        }
    }
    pub fn vec_len(&self) -> u8 {
        match self {
            Ty::Scalar(_) => 1,
            Ty::Vec(_, n, _) => *n,
            _ => 0,
        }
    }
    pub fn deref_ref(&self) -> &Ty {
        match self {
            Ty::Ref(_, inner) => inner,
            _ => self,
        }
    }
    pub fn is_handle(&self) -> bool {
        matches!(self, Ty::Texture { .. } | Ty::Sampler)
    }
}

#[derive(Clone, Debug)]
pub struct FieldInfo {
    pub name: String,
    pub ty: Ty,
    pub attrs: Vec<Attr>,
    pub offset: u32,
    pub default: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct StructInfo {
    pub name: String,
    pub fields: Vec<FieldInfo>,
    pub methods: Vec<Rc<FuncDecl>>,
    pub method_tparams: Vec<Vec<TParam>>,
    pub aliases: HashMap<String, Ty>,
    pub tvals: HashMap<String, i64>,
    pub size: u32,
    pub align: u32,
    pub union: bool,
}

/// Top-level compiled translation unit context (structs, typedefs, enums,
/// templates, globals, function constants, functions).
pub struct Unit {
    pub structs: HashMap<String, StructInfo>,
    pub struct_decls: HashMap<String, Rc<StructDecl>>,
    pub struct_templates: HashMap<String, (Vec<TParam>, Rc<StructDecl>)>,
    pub struct_inst_specs: std::cell::RefCell<HashMap<String, (String, HashMap<String, Ty>, HashMap<String, i64>)>>,
    pub aliases: HashMap<String, TypeExpr>,
    pub alias_templates: HashMap<String, (Vec<TParam>, TypeExpr)>,
    pub enums: HashMap<String, i64>,
    pub enum_types: HashMap<String, Scalar>,
    pub funcs: HashMap<String, Vec<Rc<FuncDecl>>>,
    pub func_templates: HashMap<String, Vec<(Vec<TParam>, Rc<FuncDecl>)>>,
    pub globals: HashMap<String, Rc<VarDecl>>,
    pub const_map: ConstMap,
    pub defined_func_consts: HashMap<String, (u32, Option<ConstVal>)>,
}

impl Unit {
    pub fn from_items(items: &[Rc<Item>], const_map: &ConstMap) -> Result<Self, String> {
        let mut u = Unit {
            structs: HashMap::new(),
            struct_decls: HashMap::new(),
            struct_templates: HashMap::new(),
            struct_inst_specs: std::cell::RefCell::new(HashMap::new()),
            aliases: HashMap::new(),
            alias_templates: HashMap::new(),
            enums: HashMap::new(),
            enum_types: HashMap::new(),
            funcs: HashMap::new(),
            func_templates: HashMap::new(),
            globals: HashMap::new(),
            const_map: const_map.clone(),
            defined_func_consts: HashMap::new(),
        };
        u.seed_stdlib_enums();
        for item in items {
            u.register_item(item, "");
        }
        // Resolve all non-template structs so layouts are ready.
        let names: Vec<String> = u.struct_decls.keys().cloned().collect();
        for n in names {
            let _ = u.resolve_struct(&n, &HashMap::new());
        }
        // Record function_constant declarations.
        let gnames: Vec<String> = u.globals.keys().cloned().collect();
        for gn in gnames {
            let vd = u.globals[&gn].clone();
            if let Some(attr) = vd.attrs.iter().find(|a| a.name == "function_constant") {
                let idx = attr.args.first().and_then(|e| u.eval_const_i64(e, &HashMap::new())).unwrap_or(0) as u32;
                let val = u.const_map.get(idx, &gn).cloned();
                u.defined_func_consts.insert(gn, (idx, val));
            }
        }
        Ok(u)
    }

    fn seed_stdlib_enums(&mut self) {
        for (k, v) in [
            ("mem_flags::mem_none", 0i64),
            ("mem_flags::mem_device", 1),
            ("mem_flags::mem_threadgroup", 2),
            ("mem_flags::mem_texture", 4),
            ("mem_flags::mem_threadgroup_imageblock", 8),
            ("mem_none", 0),
            ("mem_device", 1),
            ("mem_threadgroup", 2),
            ("mem_texture", 4),
            ("memory_order_relaxed", 0),
            ("memory_order::memory_order_relaxed", 0),
            ("access::sample", 0),
            ("access::read", 1),
            ("access::write", 2),
            ("access::read_write", 3),
            ("coord::normalized", 0),
            ("coord::pixel", 1),
            ("address::clamp_to_edge", 0),
            ("address::clamp_to_zero", 1),
            ("address::repeat", 2),
            ("address::mirrored_repeat", 3),
            ("filter::nearest", 0),
            ("filter::linear", 1),
            ("mip_filter::none", 0),
            ("mip_filter::nearest", 1),
            ("mip_filter::linear", 2),
        ] {
            self.enums.insert(k.to_string(), v);
        }
    }

    fn register_item(&mut self, item: &Rc<Item>, ns: &str) {
        let qual = |name: &str| {
            if ns.is_empty() { name.to_string() } else { format!("{ns}::{name}") }
        };
        match item.as_ref() {
            Item::Namespace(name, inner) => {
                let next_ns = if name.is_empty() { ns.to_string() } else { qual(name) };
                for it in inner {
                    self.register_item(it, &next_ns);
                }
            }
            Item::Alias(name, ty) => {
                self.aliases.insert(name.clone(), ty.clone());
                if !ns.is_empty() {
                    self.aliases.insert(qual(name), ty.clone());
                }
            }
            Item::Enum(ed) => {
                let base_sc = ed.base.as_ref().and_then(|b| self.resolve_type(b, &HashMap::new()).ok())
                    .and_then(|t| t.scalar()).unwrap_or(Scalar::I32);
                if !ed.name.is_empty() {
                    self.enum_types.insert(ed.name.clone(), base_sc);
                    if !ns.is_empty() {
                        self.enum_types.insert(qual(&ed.name), base_sc);
                    }
                }
                let mut cur = 0i64;
                for (vn, expr) in &ed.values {
                    if let Some(e) = expr {
                        if let Some(v) = self.eval_const_i64(e, &HashMap::new()) {
                            cur = v;
                        }
                    }
                    self.enums.insert(vn.clone(), cur);
                    if !ed.name.is_empty() {
                        self.enums.insert(format!("{}::{vn}", ed.name), cur);
                    }
                    if !ns.is_empty() {
                        self.enums.insert(qual(vn), cur);
                    }
                    cur += 1;
                }
            }
            Item::Struct(sd) => {
                if !sd.name.is_empty() && sd.complete {
                    self.struct_decls.insert(sd.name.clone(), sd.clone());
                    if !ns.is_empty() {
                        self.struct_decls.insert(qual(&sd.name), sd.clone());
                    }
                }
                let sub_ns = if sd.name.is_empty() { ns.to_string() } else { qual(&sd.name) };
                for m in &sd.members {
                    match m {
                        Member::Item(sub) => {
                            self.register_item(sub, &sub_ns);
                        }
                        Member::Field(vd, _) if vd.is_static || (vd.constexpr && vd.init.is_some()) => {
                            let rc = Rc::new(vd.clone());
                            self.globals.insert(vd.name.clone(), rc.clone());
                            if !sub_ns.is_empty() {
                                self.globals.insert(format!("{sub_ns}::{}", vd.name), rc);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Item::Func(fd) => {
                if fd.deleted {
                    return;
                }
                let fname = match &fd.name {
                    FnName::Ident(s) => s.clone(),
                    FnName::Operator(op) => format!("operator{op}"),
                    _ => return,
                };
                self.funcs.entry(fname.clone()).or_default().push(fd.clone());
                if !ns.is_empty() {
                    self.funcs.entry(qual(&fname)).or_default().push(fd.clone());
                }
            }
            Item::Var(vd) => {
                self.globals.insert(vd.name.clone(), vd.clone());
                if !ns.is_empty() {
                    self.globals.insert(qual(&vd.name), vd.clone());
                }
            }
            Item::Template(tparams, inner) => match inner.as_ref() {
                Item::Struct(sd) if !sd.name.is_empty() && sd.complete => {
                    self.struct_templates.insert(sd.name.clone(), (tparams.clone(), sd.clone()));
                }
                Item::Alias(name, ty) => {
                    self.alias_templates.insert(name.clone(), (tparams.clone(), ty.clone()));
                }
                Item::Func(fd) => {
                    let fname = match &fd.name {
                        FnName::Ident(s) => s.clone(),
                        FnName::Operator(op) => format!("operator{op}"),
                        _ => return,
                    };
                    self.func_templates.entry(fname).or_default().push((tparams.clone(), fd.clone()));
                }
                _ => {}
            },
            Item::UsingNamespace(_) | Item::UsingDecl(_) | Item::StaticAssert(_) | Item::Empty => {}
        }
    }

    pub fn entry_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for (name, list) in &self.funcs {
            if !name.contains("::") {
                for f in list {
                    if f.stage.is_some() && f.body.is_some() {
                        if !names.contains(name) {
                            names.push(name.clone());
                        }
                    }
                }
            }
        }
        names.sort();
        names
    }

    pub fn eval_const_i64(&self, e: &Expr, tvals: &HashMap<String, i64>) -> Option<i64> {
        self.eval_const_i64_with_subs(e, &HashMap::new(), tvals)
    }

    fn eval_type_trait(&self, trait_name: &str, targs: &[TArg], tsubs: &HashMap<String, Ty>, tvals: &HashMap<String, i64>) -> Option<i64> {
        let resolve_targ_ty = |ta: &TArg| -> Option<Ty> {
            match ta {
                TArg::Type(te) => self.resolve_type_with_vals(te, tsubs, tvals).ok(),
                TArg::Expr(Expr::Name(q)) => {
                    let te = TypeExpr { base: BaseType::Named(q.clone()), konst: false, space: None, decl: Vec::new(), typename: false };
                    self.resolve_type_with_vals(&te, tsubs, tvals).ok()
                }
                _ => None,
            }
        };
        let base = trait_name.strip_suffix("_v").unwrap_or(trait_name);
        match base {
            "is_same" => {
                let a = resolve_targ_ty(targs.first()?)?;
                let b = resolve_targ_ty(targs.get(1)?)?;
                Some((a == b) as i64)
            }
            "is_integral" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Scalar(s) if s.is_int() || s == Scalar::Bool) as i64)
            }
            "is_floating_point" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Scalar(s) if s.is_float()) as i64)
            }
            "is_signed" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Scalar(s) if s.is_signed_int() || s.is_float()) as i64)
            }
            "is_unsigned" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Scalar(s) if s.is_unsigned_int() || s == Scalar::Bool) as i64)
            }
            "is_scalar" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Scalar(_)) as i64)
            }
            "is_vector" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Vec(_, _, _)) as i64)
            }
            "is_pointer" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Ptr(_, _)) as i64)
            }
            "is_reference" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Ref(_, _)) as i64)
            }
            "is_arithmetic" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Scalar(_)) as i64)
            }
            "is_void" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some((t == Ty::Void) as i64)
            }
            "is_array" => {
                let t = resolve_targ_ty(targs.first()?)?;
                Some(matches!(t, Ty::Array(_, _)) as i64)
            }
            _ => None,
        }
    }

    pub fn eval_const_i64_with_subs(&self, e: &Expr, tsubs: &HashMap<String, Ty>, tvals: &HashMap<String, i64>) -> Option<i64> {
        match e {
            Expr::Int(v, _) => Some(*v as i64),
            Expr::Bool(b) => Some(*b as i64),
            Expr::Char(c) => Some(*c as i64),
            Expr::Float(f, _) => Some(*f as i64),
            Expr::Name(q) => {
                // C++17 variable template type traits: `metal::is_integral_v<U>`
                if let Some((seg_name, Some(targs))) = q.segs.last() {
                    if let Some(v) = self.eval_type_trait(seg_name, targs, tsubs, tvals) {
                        return Some(v);
                    }
                }
                // C++11/14 class template type traits: `metal::is_integral<U>::value`
                if q.segs.len() >= 2 && q.segs.last().map(|s| s.0.as_str()) == Some("value") {
                    if let Some((seg_name, Some(targs))) = q.segs.get(q.segs.len() - 2) {
                        if let Some(v) = self.eval_type_trait(seg_name, targs, tsubs, tvals) {
                            return Some(v);
                        }
                    }
                }
                let txt = q.text();
                let short = q.last();
                if let Some(&v) = tvals.get(short) {
                    return Some(v);
                }
                if let Some(&v) = self.enums.get(&txt).or_else(|| self.enums.get(short)) {
                    return Some(v);
                }
                if let Some((_, Some(cv))) = self.defined_func_consts.get(short) {
                    return match cv {
                        ConstVal::Bool(b) => Some(*b as i64),
                        ConstVal::I32(x) => Some(*x as i64),
                        ConstVal::U32(x) => Some(*x as i64),
                        ConstVal::I64(x) => Some(*x),
                        ConstVal::U64(x) => Some(*x as i64),
                        _ => None,
                    };
                }
                if let Some(vd) = self.globals.get(short) {
                    if let Some(init) = &vd.init {
                        return self.eval_const_i64_with_subs(init, tsubs, tvals);
                    }
                }
                None
            }
            Expr::Unary(op, inner) => {
                let v = self.eval_const_i64_with_subs(inner, tsubs, tvals)?;
                Some(match *op {
                    "-" => v.wrapping_neg(),
                    "+" => v,
                    "~" => !v,
                    "!" => (v == 0) as i64,
                    _ => return None,
                })
            }
            Expr::Binary(op, l, r) => {
                let a = self.eval_const_i64_with_subs(l, tsubs, tvals)?;
                let b = self.eval_const_i64_with_subs(r, tsubs, tvals)?;
                Some(match *op {
                    "+" => a.wrapping_add(b),
                    "-" => a.wrapping_sub(b),
                    "*" => a.wrapping_mul(b),
                    "/" => if b == 0 { return None } else { a / b },
                    "%" => if b == 0 { return None } else { a % b },
                    "<<" => a.wrapping_shl(b as u32),
                    ">>" => a.wrapping_shr(b as u32),
                    "&" => a & b,
                    "|" => a | b,
                    "^" => a ^ b,
                    "==" => (a == b) as i64,
                    "!=" => (a != b) as i64,
                    "<" => (a < b) as i64,
                    "<=" => (a <= b) as i64,
                    ">" => (a > b) as i64,
                    ">=" => (a >= b) as i64,
                    "&&" => (a != 0 && b != 0) as i64,
                    "||" => (a != 0 || b != 0) as i64,
                    _ => return None,
                })
            }
            Expr::Cond(c, t, f) => {
                if self.eval_const_i64_with_subs(c, tsubs, tvals)? != 0 {
                    self.eval_const_i64_with_subs(t, tsubs, tvals)
                } else {
                    self.eval_const_i64_with_subs(f, tsubs, tvals)
                }
            }
            Expr::Cast(_, inner, _) => self.eval_const_i64_with_subs(inner, tsubs, tvals),
            Expr::SizeofType(te) => {
                let ty = self.resolve_type_with_vals(te, tsubs, tvals).ok()?;
                Some(self.size_of(&ty) as i64)
            }
            Expr::SizeofExpr(inner) => {
                if let Expr::Name(q) = inner.as_ref() {
                    let te = TypeExpr { base: BaseType::Named(q.clone()), konst: false, space: None, decl: Vec::new(), typename: false };
                    if let Ok(ty) = self.resolve_type_with_vals(&te, tsubs, tvals) {
                        return Some(self.size_of(&ty) as i64);
                    }
                }
                None
            }
            Expr::AlignofType(te) => {
                let ty = self.resolve_type_with_vals(te, tsubs, tvals).ok()?;
                Some(self.align_of(&ty) as i64)
            }
            _ => None,
        }
    }

    pub fn resolve_type(&self, te: &TypeExpr, tsubs: &HashMap<String, Ty>) -> Result<Ty, String> {
        self.resolve_type_with_vals(te, tsubs, &HashMap::new())
    }

    pub fn resolve_type_with_vals(
        &self,
        te: &TypeExpr,
        tsubs: &HashMap<String, Ty>,
        tvals: &HashMap<String, i64>,
    ) -> Result<Ty, String> {
        let mut ty = match &te.base {
            BaseType::Void => Ty::Void,
            BaseType::Auto => Ty::Void, // inferred from initializer
            BaseType::Decltype(_) => Ty::Scalar(Scalar::F32),
            BaseType::Named(q) => self.resolve_qname_type(q, tsubs, tvals)?,
        };
        for d in &te.decl {
            match d {
                Decl::Ptr { space, .. } => {
                    let sp = space.or(te.space).unwrap_or(Space::Thread);
                    ty = Ty::Ptr(sp, Box::new(ty));
                }
                Decl::Ref { space, .. } => {
                    let sp = space.or(te.space).unwrap_or(Space::Thread);
                    ty = Ty::Ref(sp, Box::new(ty));
                }
                Decl::Array(len_opt) => {
                    let n = len_opt
                        .as_ref()
                        .and_then(|e| self.eval_const_i64(e, tvals))
                        .unwrap_or(1)
                        .max(1) as u32;
                    ty = Ty::Array(Box::new(ty), n);
                }
            }
        }
        Ok(ty)
    }

    fn bind_tparams(
        &self,
        tparams: &[TParam],
        targs: Option<&[TArg]>,
        tsubs: &HashMap<String, Ty>,
        tvals: &HashMap<String, i64>,
    ) -> (HashMap<String, Ty>, HashMap<String, i64>, String) {
        let mut out_ts = HashMap::new();
        let mut out_tv = HashMap::new();
        let mut key_parts = Vec::new();
        let args = targs.unwrap_or(&[]);
        for (i, tp) in tparams.iter().enumerate() {
            match &tp.kind {
                TParamKind::Type(def) => {
                    let ty = args
                        .get(i)
                        .and_then(|a| match a {
                            TArg::Type(te) => self.resolve_type_with_vals(te, tsubs, tvals).ok(),
                            TArg::Expr(Expr::Name(q)) => self.resolve_qname_type(q, tsubs, tvals).ok(),
                            _ => None,
                        })
                        .or_else(|| def.as_ref().and_then(|te| self.resolve_type_with_vals(te, &out_ts, &out_tv).ok()))
                        .unwrap_or(Ty::Scalar(Scalar::F32));
                    key_parts.push(format!("{ty:?}"));
                    if !tp.name.is_empty() {
                        out_ts.insert(tp.name.clone(), ty);
                    }
                }
                TParamKind::Value(_, def) => {
                    let v = args
                        .get(i)
                        .and_then(|a| match a {
                            TArg::Expr(e) => self.eval_const_i64(e, tvals),
                            TArg::Type(te) => {
                                if let BaseType::Named(q) = &te.base {
                                    let txt = q.text();
                                    let short = q.last();
                                    tvals
                                        .get(short)
                                        .copied()
                                        .or_else(|| self.enums.get(&txt).copied())
                                        .or_else(|| self.enums.get(short).copied())
                                } else {
                                    None
                                }
                            }
                        })
                        .or_else(|| def.as_ref().and_then(|e| self.eval_const_i64(e, &out_tv)))
                        .unwrap_or(0);
                    key_parts.push(v.to_string());
                    if !tp.name.is_empty() {
                        out_tv.insert(tp.name.clone(), v);
                    }
                }
                TParamKind::Template => {}
            }
        }
        (out_ts, out_tv, key_parts.join(","))
    }

    fn resolve_qname_type(&self, q: &QName, tsubs: &HashMap<String, Ty>, tvals: &HashMap<String, i64>) -> Result<Ty, String> {
        // Handle `metal::conditional<cond, T1, T2>::type` and `conditional_t<cond, T1, T2>`
        if q.segs.len() >= 2 && q.segs.last().unwrap().0 == "type" {
            let prev = &q.segs[q.segs.len() - 2];
            if prev.0 == "conditional" {
                if let Some(args) = prev.1.as_deref() {
                    if args.len() >= 3 {
                        let cond = match &args[0] {
                            TArg::Expr(e) => self.eval_const_i64(e, tvals).unwrap_or(0) != 0,
                            _ => false,
                        };
                        let chosen = if cond { &args[1] } else { &args[2] };
                        if let TArg::Type(te) = chosen {
                            return self.resolve_type_with_vals(te, tsubs, tvals);
                        }
                    }
                }
            }
        }
        // Qualified member type alias (`SamplerT::DataVec`, `sampler2D<T, A>::DataVec`)
        if q.segs.len() >= 2 {
            let prefix = QName { global: q.global, segs: q.segs[..q.segs.len() - 1].to_vec() };
            let mem = q.segs.last().unwrap().0.as_str();
            if let Ok(Ty::Struct(sname)) = self.resolve_qname_type(&prefix, tsubs, tvals) {
                if let Some(si) = self.structs.get(&sname) {
                    if let Some(at) = si.aliases.get(mem) {
                        return Ok(at.clone());
                    }
                }
            }
        }
        let seg = q.segs.last().unwrap();
        let name = seg.0.as_str();
        let full = q.text();
        let targs = seg.1.as_deref();
        if name == "conditional_t" {
            if let Some(args) = targs {
                if args.len() >= 3 {
                    let cond = match &args[0] {
                        TArg::Expr(e) => self.eval_const_i64(e, tvals).unwrap_or(0) != 0,
                        _ => false,
                    };
                    let chosen = if cond { &args[1] } else { &args[2] };
                    if let TArg::Type(te) = chosen {
                        return self.resolve_type_with_vals(te, tsubs, tvals);
                    }
                }
            }
        }

        if let Some(sub) = tsubs.get(name) {
            return Ok(sub.clone());
        }
        if let Some(t) = parse_builtin_type(name, targs, self, tsubs, tvals)? {
            return Ok(t);
        }
        if let Some((tparams, rhs)) = self.alias_templates.get(&full).or_else(|| self.alias_templates.get(name)) {
            let (new_ts, new_tv, _) = self.bind_tparams(tparams, targs, tsubs, tvals);
            return self.resolve_type_with_vals(rhs, &new_ts, &new_tv);
        }
        if let Some(alias) = self.aliases.get(&full).or_else(|| self.aliases.get(name)) {
            return self.resolve_type_with_vals(alias, tsubs, tvals);
        }
        if let Some(&sc) = self.enum_types.get(&full).or_else(|| self.enum_types.get(name)) {
            return Ok(Ty::Scalar(sc));
        }
        if let Some((tparams, _)) = self.struct_templates.get(&full).or_else(|| self.struct_templates.get(name)) {
            let tmpl_key = if self.struct_templates.contains_key(&full) { full.clone() } else { name.to_string() };
            let (new_ts, new_tv, key) = self.bind_tparams(tparams, targs, tsubs, tvals);
            let inst_name = format!("{tmpl_key}<{key}>");
            self.struct_inst_specs.borrow_mut().entry(inst_name.clone()).or_insert((tmpl_key, new_ts, new_tv));
            return Ok(Ty::Struct(inst_name));
        }
        if self.structs.contains_key(&full) {
            return Ok(Ty::Struct(full));
        }
        if self.structs.contains_key(name) {
            return Ok(Ty::Struct(name.to_string()));
        }
        if self.struct_decls.contains_key(&full) {
            return Ok(Ty::Struct(full));
        }
        if self.struct_decls.contains_key(name) {
            return Ok(Ty::Struct(name.to_string()));
        }
        // GLSL-style aliases used by Blender MaterialX (`vec2`, `vec3`, `vec4`, `mat3`, `mat4`)
        match name {
            "vec2" => return Ok(Ty::vec(Scalar::F32, 2)),
            "vec3" => return Ok(Ty::vec(Scalar::F32, 3)),
            "vec4" => return Ok(Ty::vec(Scalar::F32, 4)),
            "ivec2" => return Ok(Ty::vec(Scalar::I32, 2)),
            "ivec3" => return Ok(Ty::vec(Scalar::I32, 3)),
            "ivec4" => return Ok(Ty::vec(Scalar::I32, 4)),
            "uvec2" => return Ok(Ty::vec(Scalar::U32, 2)),
            "uvec3" => return Ok(Ty::vec(Scalar::U32, 3)),
            "uvec4" => return Ok(Ty::vec(Scalar::U32, 4)),
            "mat2" => return Ok(Ty::Mat(Scalar::F32, 2, 2)),
            "mat3" => return Ok(Ty::Mat(Scalar::F32, 3, 3)),
            "mat4" => return Ok(Ty::Mat(Scalar::F32, 4, 4)),
            _ => {}
        }
        Err(format!("unknown MSL type '{full}'"))
    }

    fn ensure_type_structs_resolved(&mut self, ty: &Ty) {
        match ty {
            Ty::Struct(sn) => {
                let _ = self.resolve_struct(sn, &HashMap::new());
            }
            Ty::Array(el, _) => self.ensure_type_structs_resolved(el),
            _ => {}
        }
    }

    pub fn resolve_struct(&mut self, name: &str, tsubs: &HashMap<String, Ty>) -> Result<StructInfo, String> {
        if let Some(s) = self.structs.get(name) {
            return Ok(s.clone());
        }
        if let Some(sd) = self.struct_decls.get(name).cloned() {
            let info = self.build_struct_info_with_vals(name, &sd, tsubs, &HashMap::new())?;
            self.structs.insert(name.to_string(), info.clone());
            return Ok(info);
        }
        let spec = self.struct_inst_specs.borrow().get(name).cloned();
        if let Some((tmpl_name, b_ts, b_tv)) = spec {
            if let Some((_, sd)) = self.struct_templates.get(&tmpl_name).cloned() {
                let info = self.build_struct_info_with_vals(name, &sd, &b_ts, &b_tv)?;
                self.structs.insert(name.to_string(), info.clone());
                return Ok(info);
            }
        }
        Err(format!("unknown struct '{name}'"))
    }

    fn build_struct_info_with_vals(
        &mut self,
        name: &str,
        sd: &StructDecl,
        tsubs: &HashMap<String, Ty>,
        tvals: &HashMap<String, i64>,
    ) -> Result<StructInfo, String> {
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        let mut method_tparams: Vec<Vec<TParam>> = Vec::new();
        let mut member_aliases: HashMap<String, Ty> = tsubs.clone();
        let mut eff_tsubs = tsubs.clone();
        let mut eff_tvals = tvals.clone();
        let mut saved_alias_tmpls: Vec<(String, Option<(Vec<TParam>, TypeExpr)>)> = Vec::new();
        let mut off = 0u32;
        let mut max_align = 1u32;

        // Pre-pass: resolve member type aliases (`using DataVec = vec<T, 4>;`, `template<...> using vec_or_scalar = ...;`)
        for m in &sd.members {
            if let Member::Item(it) = m {
                match it.as_ref() {
                    Item::Template(tp, inner) => {
                        if let Item::Alias(aname, aty) = inner.as_ref() {
                            let prev = self.alias_templates.insert(aname.clone(), (tp.clone(), aty.clone()));
                            saved_alias_tmpls.push((aname.clone(), prev));
                        }
                    }
                    Item::Alias(aname, aty) => {
                        if let Ok(resolved) = self.resolve_type_with_vals(aty, &eff_tsubs, tvals) {
                            member_aliases.insert(aname.clone(), resolved.clone());
                            eff_tsubs.insert(aname.clone(), resolved);
                        }
                    }
                    _ => {}
                }
            }
        }

        // Inherited base fields first.
        for base in &sd.bases {
            if let Ok(Ty::Struct(bname)) = self.resolve_type_with_vals(base, &eff_tsubs, tvals) {
                if let Ok(bi) = self.resolve_struct(&bname, &eff_tsubs) {
                    for mut f in bi.fields {
                        let a = self.align_of(&f.ty);
                        let sz = self.size_of(&f.ty);
                        off = align_up(off, a);
                        f.offset = off;
                        if !sd.union {
                            off += sz;
                        }
                        max_align = max_align.max(a);
                        fields.push(f);
                    }
                    methods.extend(bi.methods);
                    method_tparams.extend(bi.method_tparams);
                    for (ak, av) in bi.aliases {
                        member_aliases.entry(ak.clone()).or_insert_with(|| av.clone());
                        eff_tsubs.entry(ak).or_insert(av);
                    }
                    for (tk, tv) in bi.tvals {
                        eff_tvals.entry(tk).or_insert(tv);
                    }
                }
            }
        }

        for m in &sd.members {
            match m {
                Member::Field(vd, _) => {
                    if vd.is_static {
                        if let Some(init) = &vd.init {
                            if let Some(v) = self.eval_const_i64(init, &eff_tvals) {
                                eff_tvals.insert(vd.name.clone(), v);
                            }
                        }
                        continue;
                    }
                    let ty = self.resolve_type_with_vals(&vd.ty, &eff_tsubs, tvals).unwrap_or(Ty::Scalar(Scalar::U32));
                    self.ensure_type_structs_resolved(&ty);
                    let a = self.align_of(&ty);
                    let sz = self.size_of(&ty);
                    let foff = if sd.union { 0 } else { align_up(off, a) };
                    max_align = max_align.max(a);
                    if sd.union {
                        off = off.max(sz);
                    } else {
                        off = foff + sz;
                    }
                    fields.push(FieldInfo {
                        name: vd.name.clone(),
                        ty,
                        attrs: vd.attrs.clone(),
                        offset: foff,
                        default: vd.init.clone(),
                    });
                }
                Member::Anon(sub) => {
                    let si = self.build_struct_info_with_vals("__anon", sub, &eff_tsubs, tvals)?;
                    let base_off = if sd.union { 0 } else { align_up(off, si.align) };
                    max_align = max_align.max(si.align);
                    for mut f in si.fields {
                        f.offset += base_off;
                        fields.push(f);
                    }
                    if sd.union {
                        off = off.max(si.size);
                    } else {
                        off = base_off + si.size;
                    }
                }
                Member::Method(fd) => {
                    methods.push(fd.clone());
                    method_tparams.push(Vec::new());
                }
                Member::Item(it) => {
                    if let Item::Template(tparams, inner) = it.as_ref() {
                        if let Item::Func(fd) = inner.as_ref() {
                            let mut mtsubs = eff_tsubs.clone();
                            let mut mtvals = eff_tvals.clone();
                            let mut sfinae_ok = true;
                            for tp in tparams {
                                match &tp.kind {
                                    TParamKind::Type(Some(def)) => {
                                        if !tp.name.is_empty() {
                                            if let Ok(rt) = self.resolve_type_with_vals(def, &mtsubs, &mtvals) {
                                                mtsubs.insert(tp.name.clone(), rt);
                                            }
                                        }
                                    }
                                    TParamKind::Value(te, def) => {
                                        if let BaseType::Named(q) = &te.base {
                                            let seg = q.segs.last().unwrap();
                                            if seg.0 == "enable_if_t" || seg.0 == "enable_if" {
                                                if let Some(TArg::Expr(cond)) = seg.1.as_deref().and_then(|a| a.first()) {
                                                    if self.eval_const_i64_with_subs(cond, &mtsubs, &mtvals).unwrap_or(1) == 0 {
                                                        sfinae_ok = false;
                                                        break;
                                                    }
                                                }
                                                continue;
                                            }
                                        }
                                        if !tp.name.is_empty() {
                                            if let Some(e) = def {
                                                if let Some(v) = self.eval_const_i64_with_subs(e, &mtsubs, &mtvals) {
                                                    mtvals.insert(tp.name.clone(), v);
                                                }
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            if sfinae_ok {
                                methods.push(fd.clone());
                                method_tparams.push(tparams.clone());
                            }
                        }
                    }
                }
                Member::Access => {}
            }
        }
        for (k, prev) in saved_alias_tmpls.into_iter().rev() {
            if let Some(p) = prev {
                self.alias_templates.insert(k, p);
            } else {
                self.alias_templates.remove(&k);
            }
        }
        let size = align_up(off, max_align).max(1);
        Ok(StructInfo {
            name: name.to_string(),
            fields,
            methods,
            method_tparams,
            aliases: member_aliases,
            tvals: eff_tvals,
            size,
            align: max_align,
            union: sd.union,
        })
    }

    pub fn align_of(&self, ty: &Ty) -> u32 {
        match ty {
            Ty::Void => 1,
            Ty::Scalar(s) | Ty::Atomic(s) => s.bytes(),
            Ty::Vec(s, n, packed) => {
                if *packed { s.bytes() } else if *n == 3 { s.bytes() * 4 } else { s.bytes() * (*n as u32) }
            }
            Ty::Mat(s, _, rows) => {
                let col_n = if *rows == 3 { 4 } else { *rows as u32 };
                s.bytes() * col_n
            }
            Ty::Array(el, _) => self.align_of(el),
            Ty::Struct(name) => self.structs.get(name).map(|s| s.align).unwrap_or(4),
            Ty::Ptr(_, _) | Ty::Ref(_, _) | Ty::Texture { .. } | Ty::Sampler => 8,
        }
    }

    pub fn size_of(&self, ty: &Ty) -> u32 {
        match ty {
            Ty::Void => 0,
            Ty::Scalar(s) | Ty::Atomic(s) => s.bytes(),
            Ty::Vec(s, n, packed) => {
                if *packed { s.bytes() * (*n as u32) } else if *n == 3 { s.bytes() * 4 } else { s.bytes() * (*n as u32) }
            }
            Ty::Mat(s, cols, rows) => {
                let col_sz = if *rows == 3 { s.bytes() * 4 } else { s.bytes() * (*rows as u32) };
                col_sz * (*cols as u32)
            }
            Ty::Array(el, n) => {
                let stride = align_up(self.size_of(el), self.align_of(el));
                stride * n
            }
            Ty::Struct(name) => self.structs.get(name).map(|s| s.size).unwrap_or(4),
            Ty::Ptr(_, _) | Ty::Ref(_, _) | Ty::Texture { .. } | Ty::Sampler => 8,
        }
    }

    /// SPIR-V value type used in `Function` / `Private` / SSA registers.
    /// Note: pointers in `Device`/`Constant` are `u64` BDA addresses; textures & samplers are `u32` heap slots!
    fn spv_struct_field_ty(&self, b: &mut SpvBuilder, ty: &Ty) -> u32 {
        // Vulkan SPIR-V forbids Function/Workgroup OpTypePointer inside OpTypeStruct;
        // codegen tracks thread/threadgroup pointer fields out-of-band and stores a u32 placeholder.
        match ty {
            Ty::Ptr(Space::Thread | Space::Threadgroup, _) | Ty::Ref(Space::Thread | Space::Threadgroup, _) => {
                b.ty_int(32, 0)
            }
            _ => self.spv_ty(b, ty),
        }
    }

    pub fn spv_ty(&self, b: &mut SpvBuilder, ty: &Ty) -> u32 {
        match ty {
            Ty::Void => b.ty_void(),
            Ty::Scalar(s) | Ty::Atomic(s) => s.spv(b),
            Ty::Vec(s, n, _) => {
                let st = s.spv(b);
                b.ty_vec(st, *n as u32)
            }
            Ty::Mat(s, cols, rows) => {
                let st = s.spv(b);
                let col = b.ty_vec(st, *rows as u32);
                b.ty_mat(col, *cols as u32)
            }
            Ty::Array(el, n) => {
                let et = self.spv_ty(b, el);
                b.ty_array(et, *n, None)
            }
            Ty::Struct(name) => {
                if let Some(si) = self.structs.get(name) {
                    if si.fields.is_empty() {
                        let u32t = b.ty_int(32, 0);
                        b.ty_named_struct(name, &[u32t])
                    } else {
                        let mems: Vec<u32> = si.fields.iter().map(|f| self.spv_struct_field_ty(b, &f.ty)).collect();
                        b.ty_named_struct(name, &mems)
                    }
                } else {
                    b.ty_int(32, 0)
                }
            }
            Ty::Ptr(Space::Device | Space::Constant, _) | Ty::Ref(Space::Device | Space::Constant, _) => b.ty_int(64, 0),
            Ty::Ptr(_, inner) | Ty::Ref(_, inner) if inner.is_handle() => b.ty_int(32, 0),
            Ty::Ptr(Space::Threadgroup, inner) | Ty::Ref(Space::Threadgroup, inner) => {
                let it = self.spv_ty(b, inner);
                b.ty_ptr(SC_WORKGROUP, it)
            }
            Ty::Ptr(_, inner) | Ty::Ref(_, inner) => {
                let it = self.spv_ty(b, inner);
                b.ty_ptr(SC_FUNCTION, it)
            }
            Ty::Texture { .. } | Ty::Sampler => b.ty_int(32, 0),
        }
    }
}

pub fn align_up(v: u32, a: u32) -> u32 {
    let a = a.max(1);
    (v + a - 1) / a * a
}

fn parse_scalar_name(s: &str) -> Option<Scalar> {
    Some(match s {
        "bool" => Scalar::Bool,
        "char" | "int8_t" | "signed char" => Scalar::I8,
        "uchar" | "uint8_t" | "unsigned char" => Scalar::U8,
        "short" | "int16_t" => Scalar::I16,
        "ushort" | "uint16_t" | "unsigned short" => Scalar::U16,
        "int" | "int32_t" | "signed" | "signed int" => Scalar::I32,
        "uint" | "uint32_t" | "unsigned" | "unsigned int" => Scalar::U32,
        "long" | "int64_t" | "ptrdiff_t" | "intptr_t" => Scalar::I64,
        "ulong" | "uint64_t" | "size_t" | "uintptr_t" | "unsigned long" => Scalar::U64,
        "half" | "bfloat" => Scalar::F16,
        "float" => Scalar::F32,
        "double" => Scalar::F64,
        _ => return None,
    })
}

fn parse_tex_access(arg: &TArg, tvals: &HashMap<String, i64>) -> TexAccess {
    let from_i = |v: i64| match v {
        1 => TexAccess::Read,
        2 => TexAccess::Write,
        3 => TexAccess::ReadWrite,
        _ => TexAccess::Sample,
    };
    if let TArg::Type(te) = arg {
        if let BaseType::Named(q) = &te.base {
            let short = q.last();
            if let Some(&v) = tvals.get(short) {
                return from_i(v);
            }
            return match short {
                "read" => TexAccess::Read,
                "write" => TexAccess::Write,
                "read_write" => TexAccess::ReadWrite,
                _ => TexAccess::Sample,
            };
        }
    }
    if let TArg::Expr(Expr::Name(q)) = arg {
        let short = q.last();
        if let Some(&v) = tvals.get(short) {
            return from_i(v);
        }
        return match short {
            "read" => TexAccess::Read,
            "write" => TexAccess::Write,
            "read_write" => TexAccess::ReadWrite,
            _ => TexAccess::Sample,
        };
    }
    TexAccess::Sample
}

fn parse_builtin_type(
    name: &str,
    targs: Option<&[TArg]>,
    u: &Unit,
    tsubs: &HashMap<String, Ty>,
    tvals: &HashMap<String, i64>,
) -> Result<Option<Ty>, String> {
    if let Some(sc) = parse_scalar_name(name) {
        return Ok(Some(Ty::Scalar(sc)));
    }
    if name == "void" {
        return Ok(Some(Ty::Void));
    }
    if name == "sampler" || name == "sampler_t" {
        return Ok(Some(Ty::Sampler));
    }
    if matches!(name, "level" | "bias" | "min_lod_clamp") {
        return Ok(Some(Ty::Scalar(Scalar::F32)));
    }
    if matches!(name, "gradient2d" | "gradient3d" | "gradientcube") {
        return Ok(Some(Ty::vec(Scalar::F32, 4)));
    }
    if name == "atomic_int" {
        return Ok(Some(Ty::Atomic(Scalar::I32)));
    }
    if name == "atomic_uint" {
        return Ok(Some(Ty::Atomic(Scalar::U32)));
    }
    if name == "atomic_float" {
        return Ok(Some(Ty::Atomic(Scalar::F32)));
    }
    if name == "atomic_bool" {
        return Ok(Some(Ty::Atomic(Scalar::U32)));
    }
    if name == "atomic_long" {
        return Ok(Some(Ty::Atomic(Scalar::I64)));
    }
    if name == "atomic_ulong" {
        return Ok(Some(Ty::Atomic(Scalar::U64)));
    }
    if name == "atomic" || name == "_atomic" {
        let sc = targs
            .and_then(|a| a.first())
            .and_then(|a| if let TArg::Type(te) = a { u.resolve_type(te, tsubs).ok() } else { None })
            .and_then(|t| t.scalar())
            .unwrap_or(Scalar::U32);
        return Ok(Some(Ty::Atomic(sc)));
    }
    // `vec<T, N>` / `packed_vec<T, N>`
    if name == "vec" || name == "packed_vec" {
        let packed = name == "packed_vec";
        if let Some(args) = targs {
            if args.len() >= 2 {
                let sc = match &args[0] {
                    TArg::Type(te) => u.resolve_type(te, tsubs)?.scalar().unwrap_or(Scalar::F32),
                    _ => Scalar::F32,
                };
                let n = match &args[1] {
                    TArg::Expr(e) => u.eval_const_i64(e, tvals).unwrap_or(4) as u8,
                    _ => 4,
                };
                return Ok(Some(if n <= 1 { Ty::Scalar(sc) } else { Ty::Vec(sc, n, packed) }));
            }
        }
    }
    // `matrix<T, C, R>`
    if name == "matrix" {
        if let Some(args) = targs {
            if args.len() >= 3 {
                let sc = match &args[0] {
                    TArg::Type(te) => u.resolve_type(te, tsubs)?.scalar().unwrap_or(Scalar::F32),
                    _ => Scalar::F32,
                };
                let c = match &args[1] {
                    TArg::Expr(e) => u.eval_const_i64(e, tvals).unwrap_or(4) as u8,
                    _ => 4,
                };
                let r = match &args[2] {
                    TArg::Expr(e) => u.eval_const_i64(e, tvals).unwrap_or(4) as u8,
                    _ => 4,
                };
                return Ok(Some(Ty::Mat(sc, c, r)));
            }
        }
    }
    // `array<T, N>`
    if name == "array" {
        if let Some(args) = targs {
            if args.len() >= 2 {
                let el = match &args[0] {
                    TArg::Type(te) => u.resolve_type(te, tsubs)?,
                    _ => Ty::Scalar(Scalar::F32),
                };
                let n = match &args[1] {
                    TArg::Expr(e) => u.eval_const_i64(e, tvals).unwrap_or(1).max(1) as u32,
                    _ => 1,
                };
                return Ok(Some(Ty::Array(Box::new(el), n)));
            }
        }
    }
    // Texture types
    let tex_match = match name {
        "texture1d" => Some((TexDim::D1, false)),
        "texture1d_array" => Some((TexDim::D1Array, false)),
        "texture2d" => Some((TexDim::D2, false)),
        "texture2d_array" => Some((TexDim::D2Array, false)),
        "texture2d_ms" => Some((TexDim::D2MS, false)),
        "texture2d_ms_array" => Some((TexDim::D2MSArray, false)),
        "texture3d" => Some((TexDim::D3, false)),
        "texturecube" => Some((TexDim::Cube, false)),
        "texturecube_array" => Some((TexDim::CubeArray, false)),
        "texture_buffer" => Some((TexDim::Buffer, false)),
        "depth2d" => Some((TexDim::D2, true)),
        "depth2d_array" => Some((TexDim::D2Array, true)),
        "depth2d_ms" => Some((TexDim::D2MS, true)),
        "depth2d_ms_array" => Some((TexDim::D2MSArray, true)),
        "depthcube" => Some((TexDim::Cube, true)),
        "depthcube_array" => Some((TexDim::CubeArray, true)),
        _ => None,
    };
    if let Some((dim, depth)) = tex_match {
        let elem = targs
            .and_then(|a| a.first())
            .and_then(|a| if let TArg::Type(te) = a { u.resolve_type_with_vals(te, tsubs, tvals).ok() } else { None })
            .and_then(|t| t.scalar())
            .unwrap_or(Scalar::F32);
        let access = targs.and_then(|a| a.get(1)).map(|a| parse_tex_access(a, tvals)).unwrap_or(TexAccess::Sample);
        return Ok(Some(Ty::Texture { dim, elem, access, depth }));
    }

    // `packed_<scalar><2|3|4>`
    let (packed, rest) = match name.strip_prefix("packed_") {
        Some(r) => (true, r),
        None => (false, name),
    };
    // `<scalar><2|3|4>x<2|3|4>` (matrix)
    if !packed && rest.len() >= 4 {
        let bytes = rest.as_bytes();
        let n = bytes.len();
        if bytes[n - 2] == b'x' && bytes[n - 1].is_ascii_digit() && bytes[n - 3].is_ascii_digit() {
            let cols = bytes[n - 3] - b'0';
            let rows = bytes[n - 1] - b'0';
            if (2..=4).contains(&cols) && (2..=4).contains(&rows) {
                if let Some(sc) = parse_scalar_name(&rest[..n - 3]) {
                    return Ok(Some(Ty::Mat(sc, cols, rows)));
                }
            }
        }
    }
    // `<scalar><2|3|4>` (vector)
    if rest.len() >= 2 {
        let last = rest.as_bytes()[rest.len() - 1];
        if (b'2'..=b'4').contains(&last) {
            if let Some(sc) = parse_scalar_name(&rest[..rest.len() - 1]) {
                return Ok(Some(Ty::Vec(sc, last - b'0', packed)));
            }
        }
    }
    Ok(None)
}
