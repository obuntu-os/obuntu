//! Recursive-descent parser for MSL. Type names are tracked in scopes so the
//! usual C++ declaration/expression ambiguities resolve the way clang does for
//! real shaders.

use super::ast::*;
use super::lex::{Tok, Token};
use std::collections::HashSet;
use std::rc::Rc;

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    types: Vec<HashSet<String>>,
    templates: Vec<HashSet<String>>,
    /// Struct names being defined (constructor detection).
    class_stack: Vec<String>,
}

type R<T> = Result<T, String>;

const SPACES: &[(&str, Space)] = &[
    ("thread", Space::Thread),
    ("device", Space::Device),
    ("constant", Space::Constant),
    ("threadgroup", Space::Threadgroup),
    ("threadgroup_imageblock", Space::ThreadgroupImageblock),
    ("ray_data", Space::RayData),
    ("object_data", Space::ObjectData),
];

pub fn space_of(s: &str) -> Option<Space> {
    SPACES.iter().find(|(n, _)| *n == s).map(|(_, v)| *v)
}

/// Names the MSL standard library declares as types.
pub fn builtin_type_names() -> HashSet<String> {
    let mut s = HashSet::new();
    let scalars = ["bool", "char", "uchar", "short", "ushort", "int", "uint", "long", "ulong", "half", "float", "double", "bfloat"];
    for sc in scalars {
        s.insert(sc.to_string());
        for n in 2..=4 {
            s.insert(format!("{sc}{n}"));
            s.insert(format!("packed_{sc}{n}"));
            if matches!(sc, "half" | "float" | "double" | "bfloat") {
                for m in 2..=4 {
                    s.insert(format!("{sc}{n}x{m}"));
                }
            }
        }
    }
    for t in [
        "int8_t", "uint8_t", "int16_t", "uint16_t", "int32_t", "uint32_t", "int64_t", "uint64_t", "size_t", "ptrdiff_t", "intptr_t", "uintptr_t", "unsigned", "signed",
        "sampler", "sampler_t", "atomic_int", "atomic_uint", "atomic_bool", "atomic_float", "atomic_long", "atomic_ulong",
        "mem_flags", "access", "address", "filter", "mip_filter", "coord", "compare_func", "border_color", "reduction", "max_anisotropy", "lod_clamp",
        "memory_order", "memory_scope", "level", "bias", "min_lod_clamp", "gradient2d", "gradient3d", "gradientcube", "lod_options",
        "texture1d", "texture1d_array", "texture2d", "texture2d_array", "texture2d_ms", "texture2d_ms_array", "texture3d", "texturecube", "texturecube_array", "texture_buffer",
        "depth2d", "depth2d_array", "depth2d_ms", "depth2d_ms_array", "depthcube", "depthcube_array",
        "vec", "matrix", "packed_vec", "array", "array_ref", "atomic", "_atomic", "simdgroup_matrix", "simdgroup_float8x8", "simdgroup_half8x8",
        "true_type", "false_type", "integral_constant", "conditional", "conditional_t", "enable_if", "enable_if_t", "is_same", "numeric_limits",
        "remove_cv", "remove_cv_t", "make_unsigned", "make_signed", "vec_elements", "pair", "nullptr_t", "decay", "decay_t", "remove_reference", "remove_reference_t",
        "is_floating_point", "is_integral", "is_scalar", "is_vector", "is_signed", "is_unsigned", "is_pointer", "is_arithmetic", "visible_function_table", "intersection_function_table",
        "MTLDispatchThreadgroupsIndirectArguments", "MTLDrawPrimitivesIndirectArguments", "MTLDrawIndexedPrimitivesIndirectArguments", "render_grid_origin", "uint2_t",
        "command_buffer", "compute_command", "render_command", "indirect_argument_buffer", "patch_control_point", "mesh", "texture_specifier",
        "vertex_id_t", "instance_id_t", "primitive_id_t", "imageblock", "raster_order_group",
        // GLSL/MaterialX vector & matrix aliases (Blender MaterialX shaders)
        "vec2", "vec3", "vec4", "ivec2", "ivec3", "ivec4", "uvec2", "uvec3", "uvec4", "bvec2", "bvec3", "bvec4",
        "mat2", "mat3", "mat4", "mat2x2", "mat3x3", "mat4x4",
    ] {
        s.insert(t.to_string());
    }
    s
}

pub fn builtin_templates() -> HashSet<String> {
    [
        "vec", "matrix", "packed_vec", "array", "array_ref", "atomic", "_atomic", "texture1d", "texture1d_array", "texture2d", "texture2d_array", "texture2d_ms", "texture2d_ms_array",
        "texture3d", "texturecube", "texturecube_array", "texture_buffer", "depth2d", "depth2d_array", "depth2d_ms", "depth2d_ms_array", "depthcube", "depthcube_array",
        "conditional", "conditional_t", "enable_if", "enable_if_t", "is_same", "numeric_limits", "integral_constant", "remove_cv", "remove_cv_t", "make_unsigned", "make_signed",
        "as_type", "static_cast", "reinterpret_cast", "const_cast", "vec_elements", "decay", "decay_t", "remove_reference", "remove_reference_t", "is_floating_point", "is_integral",
        "is_scalar", "is_vector", "is_signed", "is_unsigned", "is_pointer", "is_arithmetic", "simdgroup_matrix", "pair", "imageblock", "raster_order_group",
        "is_same_v", "is_floating_point_v", "is_integral_v", "is_scalar_v", "is_vector_v", "is_signed_v", "is_unsigned_v", "is_pointer_v", "is_arithmetic_v",
        "is_const_v", "is_volatile_v", "is_reference_v", "is_void_v", "is_array_v", "is_enum_v", "is_class_v", "is_trivially_copyable_v",
        "visible_function_table", "intersection_function_table", "patch_control_point", "mesh", "simd_shuffle", "quad_shuffle", "simd_broadcast",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

impl Parser {
    pub fn new(toks: Vec<Token>) -> Parser {
        Parser { toks, pos: 0, types: vec![builtin_type_names()], templates: vec![builtin_templates()], class_stack: Vec::new() }
    }

    fn peek(&self) -> &Token {
        &self.toks[self.pos.min(self.toks.len() - 1)]
    }
    fn peek_at(&self, n: usize) -> &Token {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)]
    }
    fn next(&mut self) -> Token {
        let t = self.peek().clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn is(&self, p: &str) -> bool {
        self.peek().is(p)
    }
    fn is_id(&self, s: &str) -> bool {
        self.peek().ident() == Some(s)
    }
    fn eat(&mut self, p: &str) -> bool {
        if self.is(p) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn eat_id(&mut self, s: &str) -> bool {
        if self.is_id(s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn err<T>(&self, msg: &str) -> R<T> {
        let t = self.peek();
        Err(format!("program_source:{}: error: {msg} (near '{}')", t.line, super::lex::tok_text(t)))
    }
    fn expect(&mut self, p: &str) -> R<()> {
        if self.eat(p) {
            return Ok(());
        }
        // `>>` closing two template argument lists.
        if p == ">" && self.is(">>") {
            self.toks[self.pos].t = Tok::Punct(">");
            return Ok(());
        }
        if p == ">" && self.is(">=") {
            self.toks[self.pos].t = Tok::Punct("=");
            return Ok(());
        }
        if p == ">" && self.is(">>=") {
            self.toks[self.pos].t = Tok::Punct(">=");
            return Ok(());
        }
        self.err(&format!("expected '{p}'"))
    }
    fn ident(&mut self) -> R<String> {
        match self.next().t {
            Tok::Ident(s) => Ok(s),
            _ => {
                self.pos -= 1;
                self.err("expected identifier")
            }
        }
    }

    pub fn add_type(&mut self, n: &str) {
        self.types.last_mut().unwrap().insert(n.to_string());
    }
    fn add_template(&mut self, n: &str) {
        self.templates.last_mut().unwrap().insert(n.to_string());
    }
    fn is_type_name(&self, n: &str) -> bool {
        self.types.iter().any(|s| s.contains(n))
    }
    fn is_template_name(&self, n: &str) -> bool {
        self.templates.iter().any(|s| s.contains(n))
    }
    fn push_scope(&mut self) {
        self.types.push(HashSet::new());
        self.templates.push(HashSet::new());
    }
    fn pop_scope(&mut self) {
        self.types.pop();
        self.templates.pop();
    }

    // ------------------------------------------------------------ items

    pub fn parse_unit(&mut self) -> R<Vec<Rc<Item>>> {
        let mut out = Vec::new();
        while !matches!(self.peek().t, Tok::Eof) {
            out.extend(self.item()?);
        }
        Ok(out)
    }

    fn attrs(&mut self) -> R<Vec<Attr>> {
        let mut out = Vec::new();
        loop {
            if self.is("[") && self.peek_at(1).is("[") {
                self.pos += 2;
                loop {
                    if self.is("]") {
                        break;
                    }
                    let mut name = self.ident()?;
                    while self.eat("::") {
                        name = format!("{name}::{}", self.ident()?);
                    }
                    let mut args = Vec::new();
                    if self.eat("(") {
                        while !self.is(")") {
                            args.push(self.assign_expr()?);
                            if !self.eat(",") {
                                break;
                            }
                        }
                        self.expect(")")?;
                    }
                    out.push(Attr { name, args });
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect("]")?;
                self.expect("]")?;
            } else if self.is_id("__attribute__") {
                self.pos += 1;
                self.skip_parens()?;
            } else if self.is_id("alignas") {
                self.pos += 1;
                self.expect("(")?;
                let e = self.assign_or_type_expr()?;
                self.expect(")")?;
                out.push(Attr { name: "alignas".into(), args: vec![e] });
            } else {
                break;
            }
        }
        Ok(out)
    }

    fn assign_or_type_expr(&mut self) -> R<Expr> {
        if self.starts_type() {
            let save = self.pos;
            if let Ok(t) = self.type_id() {
                if self.is(")") {
                    return Ok(Expr::SizeofType(Box::new(t)));
                }
            }
            self.pos = save;
        }
        self.assign_expr()
    }

    fn skip_parens(&mut self) -> R<()> {
        self.expect("(")?;
        let mut d = 1;
        while d > 0 {
            let t = self.next();
            if t.is("(") {
                d += 1;
            } else if t.is(")") {
                d -= 1;
            } else if matches!(t.t, Tok::Eof) {
                return self.err("unbalanced parentheses");
            }
        }
        Ok(())
    }

    fn item(&mut self) -> R<Vec<Rc<Item>>> {
        let line = self.peek().line;
        let _ = line;
        if self.eat(";") {
            return Ok(Vec::new());
        }
        if self.is_id("namespace") {
            self.pos += 1;
            let name = if let Tok::Ident(_) = self.peek().t { self.ident()? } else { String::new() };
            if self.eat("=") {
                let target = self.qname(false)?;
                self.expect(";")?;
                return Ok(vec![Rc::new(Item::UsingNamespace(QName { global: target.global, segs: target.segs }))]);
            }
            let mut name = name;
            while self.eat("::") {
                name = format!("{name}::{}", self.ident()?);
            }
            self.expect("{")?;
            let mut items = Vec::new();
            while !self.is("}") {
                if matches!(self.peek().t, Tok::Eof) {
                    return self.err("unterminated namespace");
                }
                items.extend(self.item()?);
            }
            self.expect("}")?;
            // a::b { } nests.
            let parts: Vec<&str> = name.split("::").collect();
            let mut item = Item::Namespace(parts.last().unwrap().to_string(), items);
            for p in parts.iter().rev().skip(1) {
                item = Item::Namespace(p.to_string(), vec![Rc::new(item)]);
            }
            return Ok(vec![Rc::new(item)]);
        }
        if self.is_id("using") {
            self.pos += 1;
            if self.eat_id("namespace") {
                let q = self.qname(false)?;
                self.expect(";")?;
                return Ok(vec![Rc::new(Item::UsingNamespace(q))]);
            }
            if let (Tok::Ident(n), true) = (self.peek().t.clone(), self.peek_at(1).is("=")) {
                self.pos += 2;
                self.attrs()?;
                let t = self.type_id()?;
                self.expect(";")?;
                self.add_type(&n);
                return Ok(vec![Rc::new(Item::Alias(n, t))]);
            }
            self.eat_id("typename");
            let q = self.qname(false)?;
            self.expect(";")?;
            let last = q.last().to_string();
            if self.is_type_name(&last) || true {
                // `using metal::foo;` brings a name (type or function) into scope.
            }
            return Ok(vec![Rc::new(Item::UsingDecl(q))]);
        }
        if self.is_id("typedef") {
            self.pos += 1;
            let (base, extra) = self.decl_specifiers_with_struct()?;
            let mut out: Vec<Rc<Item>> = extra;
            loop {
                let (t, name) = self.declarator(base.clone())?;
                let Some(name) = name else { return self.err("typedef needs a name") };
                self.add_type(&name);
                out.push(Rc::new(Item::Alias(name, t)));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(";")?;
            return Ok(out);
        }
        if self.is_id("template") {
            self.pos += 1;
            if !self.is("<") {
                // Explicit instantiation `template struct X<int>;` — nothing to emit.
                while !self.eat(";") {
                    self.next();
                }
                return Ok(Vec::new());
            }
            self.expect("<")?;
            self.push_scope();
            let mut params = Vec::new();
            while !self.is(">") && !self.is(">>") {
                params.push(self.tparam()?);
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(">")?;
            let inner = self.item();
            self.pop_scope();
            let inner = inner?;
            let mut out = Vec::new();
            for it in inner {
                // Record template names in the enclosing scope.
                match &*it {
                    Item::Struct(s) => {
                        self.add_type(&s.name);
                        self.add_template(&s.name);
                    }
                    Item::Func(f) => {
                        if let FnName::Ident(n) = &f.name {
                            self.add_template(n);
                        }
                    }
                    Item::Alias(n, _) => {
                        self.add_type(n);
                        self.add_template(n);
                    }
                    Item::Var(v) => self.add_template(&v.name),
                    _ => {}
                }
                out.push(Rc::new(Item::Template(params.clone(), it)));
            }
            return Ok(out);
        }
        if self.is_id("static_assert") {
            self.pos += 1;
            self.expect("(")?;
            let e = self.assign_expr()?;
            while !self.is(")") {
                self.next();
            }
            self.expect(")")?;
            self.expect(";")?;
            return Ok(vec![Rc::new(Item::StaticAssert(e))]);
        }
        if self.is_id("extern") && matches!(self.peek_at(1).t, Tok::Str(_)) {
            self.pos += 2;
            if self.eat("{") {
                let mut items = Vec::new();
                while !self.eat("}") {
                    items.extend(self.item()?);
                }
                return Ok(items);
            }
            return self.item();
        }
        // struct / enum definitions, possibly with declarators.
        let attrs0 = self.attrs()?;
        if (self.is_id("struct") || self.is_id("class") || self.is_id("union")) && self.struct_def_follows() {
            let s = self.struct_decl(attrs0)?;
            let mut out = vec![Rc::new(Item::Struct(s.clone()))];
            if self.eat(";") {
                return Ok(out);
            }
            // `struct X { } x;`
            let base = TypeExpr::named(&s.name);
            out.extend(self.var_list(base, Vec::new(), false, false)?);
            return Ok(out);
        }
        if self.is_id("enum") && self.enum_def_follows() {
            let e = self.enum_decl()?;
            let mut out = vec![Rc::new(Item::Enum(e.clone()))];
            if !self.eat(";") {
                out.extend(self.var_list(TypeExpr::named(&e.name), Vec::new(), false, false)?);
            }
            return Ok(out);
        }
        if (self.is_id("struct") || self.is_id("class") || self.is_id("union")) && self.peek_at(2).is(";") {
            self.pos += 1;
            let n = self.ident()?;
            self.expect(";")?;
            self.add_type(&n);
            return Ok(Vec::new());
        }
        self.declaration(attrs0)
    }

    fn struct_def_follows(&self) -> bool {
        // struct Name {   struct Name : base {   struct {   struct Name<args> {
        let mut i = 1;
        while self.peek_at(i).is("[") {
            // attributes
            let mut d = 0;
            loop {
                let t = self.peek_at(i);
                if t.is("[") {
                    d += 1;
                } else if t.is("]") {
                    d -= 1;
                    if d == 0 {
                        i += 1;
                        break;
                    }
                }
                if matches!(t.t, Tok::Eof) {
                    return false;
                }
                i += 1;
            }
        }
        if self.peek_at(i).is("{") {
            return true;
        }
        if self.peek_at(i).ident().is_some() {
            let mut j = i + 1;
            if self.peek_at(j).is("<") {
                let mut d = 0;
                loop {
                    let t = self.peek_at(j);
                    if t.is("<") {
                        d += 1;
                    } else if t.is(">") {
                        d -= 1;
                    } else if t.is(">>") {
                        d -= 2;
                    }
                    j += 1;
                    if d <= 0 || matches!(t.t, Tok::Eof) {
                        break;
                    }
                }
            }
            if self.peek_at(j).ident() == Some("final") {
                j += 1;
            }
            return self.peek_at(j).is("{") || self.peek_at(j).is(":");
        }
        false
    }

    fn enum_def_follows(&self) -> bool {
        let mut i = 1;
        if matches!(self.peek_at(i).ident(), Some("class") | Some("struct")) {
            i += 1;
        }
        if self.peek_at(i).ident().is_some() {
            i += 1;
        }
        self.peek_at(i).is("{") || self.peek_at(i).is(":")
    }

    fn tparam(&mut self) -> R<TParam> {
        if self.is_id("template") {
            self.pos += 1;
            self.expect("<")?;
            let mut d = 1;
            while d > 0 {
                let t = self.next();
                if t.is("<") {
                    d += 1;
                } else if t.is(">") {
                    d -= 1;
                } else if t.is(">>") {
                    d -= 2;
                }
            }
            self.eat_id("class");
            self.eat_id("typename");
            let name = if let Tok::Ident(_) = self.peek().t { self.ident()? } else { String::new() };
            self.add_type(&name);
            self.add_template(&name);
            return Ok(TParam { name, kind: TParamKind::Template, pack: false });
        }
        if (self.is_id("typename") || self.is_id("class")) && (self.peek_at(1).ident().is_some() || self.peek_at(1).is("...") || self.peek_at(1).is(",") || self.peek_at(1).is(">") || self.peek_at(1).is("=")) {
            // Could still be `typename T::x N` (value param of dependent type).
            let save = self.pos;
            self.pos += 1;
            let pack = self.eat("...");
            let name = if let Tok::Ident(_) = self.peek().t { self.ident()? } else { String::new() };
            if self.is("::") {
                self.pos = save;
            } else {
                self.add_type(&name);
                let def = if self.eat("=") { Some(self.type_id()?) } else { None };
                return Ok(TParam { name, kind: TParamKind::Type(def), pack });
            }
        }
        let attrs = self.attrs()?;
        let _ = attrs;
        let base = self.decl_specifiers()?;
        let pack = self.eat("...");
        let (t, name) = self.declarator(base)?;
        let def = if self.eat("=") { Some(self.cond_expr_noangle()?) } else { None };
        Ok(TParam { name: name.unwrap_or_default(), kind: TParamKind::Value(t, def), pack })
    }

    fn struct_decl(&mut self, mut attrs: Vec<Attr>) -> R<Rc<StructDecl>> {
        let kw = self.ident()?;
        attrs.extend(self.attrs()?);
        let mut name = String::new();
        let mut spec_args = None;
        if let Tok::Ident(_) = self.peek().t {
            name = self.ident()?;
            if self.is("<") {
                self.pos += 1;
                spec_args = Some(self.targs()?);
            }
        }
        self.eat_id("final");
        if !name.is_empty() {
            self.add_type(&name);
        }
        let mut bases = Vec::new();
        if self.eat(":") {
            loop {
                self.eat_id("public");
                self.eat_id("private");
                self.eat_id("protected");
                self.eat_id("virtual");
                bases.push(self.type_id()?);
                if !self.eat(",") {
                    break;
                }
            }
        }
        self.expect("{")?;
        self.class_stack.push(name.clone());
        self.push_scope();
        let members = self.members(&name);
        self.pop_scope();
        self.class_stack.pop();
        let members = members?;
        self.expect("}")?;
        Ok(Rc::new(StructDecl { name, union: kw == "union", bases, members, attrs, spec_args, complete: true }))
    }

    fn members(&mut self, cname: &str) -> R<Vec<Member>> {
        let mut out = Vec::new();
        while !self.is("}") {
            if matches!(self.peek().t, Tok::Eof) {
                return self.err("unterminated struct");
            }
            if self.eat(";") {
                continue;
            }
            if (self.is_id("public") || self.is_id("private") || self.is_id("protected")) && self.peek_at(1).is(":") {
                self.pos += 2;
                out.push(Member::Access);
                continue;
            }
            if self.is_id("friend") {
                // Skip friend declarations.
                let mut d = 0;
                loop {
                    let t = self.next();
                    if t.is("{") {
                        d += 1;
                    } else if t.is("}") {
                        d -= 1;
                        if d == 0 {
                            break;
                        }
                    } else if t.is(";") && d == 0 {
                        break;
                    }
                }
                continue;
            }
            // Anonymous struct / union.
            if (self.is_id("struct") || self.is_id("union")) && self.peek_at(1).is("{") {
                let s = self.struct_decl(Vec::new())?;
                if self.eat(";") {
                    out.push(Member::Anon(s));
                } else {
                    let base = TypeExpr::named(&s.name);
                    out.push(Member::Item(Rc::new(Item::Struct(s))));
                    for v in self.var_list(base, Vec::new(), false, false)? {
                        if let Item::Var(v) = &*v {
                            out.push(Member::Field((**v).clone(), None));
                        }
                    }
                }
                continue;
            }
            if self.is_id("using") || self.is_id("typedef") || self.is_id("template") || self.is_id("static_assert") || self.is_id("enum")
                || ((self.is_id("struct") || self.is_id("class") || self.is_id("union")) && self.struct_def_follows())
            {
                let is_template = self.is_id("template");
                let items = self.item()?;
                for it in items {
                    if is_template {
                        if let Item::Template(_, inner) = &*it {
                            if let Item::Func(f) = &**inner {
                                if let FnName::Ident(n) = &f.name {
                                    self.add_template(n);
                                }
                            }
                        }
                    }
                    match &*it {
                        Item::Var(v) => out.push(Member::Field((**v).clone(), None)),
                        _ => out.push(Member::Item(it)),
                    }
                }
                continue;
            }
            let attrs = self.attrs()?;
            // Constructor / destructor.
            let mut is_explicit = false;
            loop {
                if self.eat_id("explicit") {
                    is_explicit = true;
                } else if self.is_id("constexpr") || self.is_id("inline") || self.is_id("static") || self.is_id("virtual") || self.is_id("METAL_FUNC") {
                    break;
                } else {
                    break;
                }
            }
            let _ = is_explicit;
            let save = self.pos;
            let mut constexpr = false;
            let mut inline = false;
            loop {
                if self.eat_id("constexpr") {
                    constexpr = true;
                } else if self.eat_id("inline") || self.eat_id("METAL_FUNC") {
                    inline = true;
                } else if self.eat_id("explicit") {
                } else {
                    break;
                }
            }
            let _ = inline;
            if self.is_id(cname) && self.peek_at(1).is("(") || (self.is("~") && self.peek_at(1).ident() == Some(cname)) {
                let dtor = self.eat("~");
                self.pos += 1;
                let line = self.peek().line;
                let (params, variadic) = self.params()?;
                self.eat_id("const");
                self.eat_id("thread");
                self.eat_id("device");
                self.eat_id("constant");
                self.eat_id("threadgroup");
                let mut inits = Vec::new();
                if self.eat(":") {
                    loop {
                        let n = self.ident()?;
                        let mut targs_skip = false;
                        if self.is("<") && self.is_template_name(&n) {
                            self.pos += 1;
                            self.targs()?;
                            targs_skip = true;
                        }
                        let _ = targs_skip;
                        let args = if self.eat("(") {
                            let a = self.args(")")?;
                            a
                        } else if self.eat("{") {
                            let a = self.args("}")?;
                            vec![Expr::Brace(None, a)]
                        } else {
                            return self.err("expected member initializer");
                        };
                        inits.push((n, args));
                        if !self.eat(",") {
                            break;
                        }
                    }
                }
                let mut body = None;
                let mut deleted = false;
                if self.eat("=") {
                    if self.eat_id("delete") {
                        deleted = true;
                    } else {
                        self.eat_id("default");
                    }
                    self.expect(";")?;
                } else if self.is("{") {
                    body = Some(Rc::new(self.block()?));
                } else {
                    self.expect(";")?;
                }
                let f = FuncDecl {
                    name: if dtor { FnName::Dtor } else { FnName::Ctor },
                    ret: TypeExpr { base: BaseType::Void, konst: false, space: None, decl: Vec::new(), typename: false },
                    params,
                    variadic,
                    body,
                    konst: false,
                    is_static: false,
                    constexpr,
                    stage: None,
                    attrs: attrs.clone(),
                    ctor_inits: inits,
                    line,
                    spec_args: None,
                    deleted,
                };
                out.push(Member::Method(Rc::new(f)));
                continue;
            }
            self.pos = save;
            let items = self.declaration(attrs)?;
            for it in items {
                match &*it {
                    Item::Var(v) => out.push(Member::Field((**v).clone(), None)),
                    Item::Func(f) => out.push(Member::Method(f.clone())),
                    _ => out.push(Member::Item(it)),
                }
            }
        }
        Ok(out)
    }

    fn enum_decl(&mut self) -> R<Rc<EnumDecl>> {
        self.pos += 1;
        let scoped = self.eat_id("class") || self.eat_id("struct");
        let name = if let Tok::Ident(_) = self.peek().t { self.ident()? } else { String::new() };
        if !name.is_empty() {
            self.add_type(&name);
        }
        let base = if self.eat(":") { Some(self.type_id()?) } else { None };
        let mut values = Vec::new();
        if self.eat("{") {
            while !self.is("}") {
                let n = self.ident()?;
                self.attrs()?;
                let v = if self.eat("=") { Some(self.cond_expr()?) } else { None };
                values.push((n, v));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("}")?;
        }
        Ok(Rc::new(EnumDecl { name, scoped, base, values }))
    }

    /// decl-specifiers then a list of declarators (functions or variables).
    fn declaration(&mut self, mut attrs: Vec<Attr>) -> R<Vec<Rc<Item>>> {
        let line = self.peek().line;
        let mut stage = None;
        let mut is_static = false;
        let mut constexpr = false;
        loop {
            attrs.extend(self.attrs()?);
            if let Some(s) = self.peek().ident() {
                match s {
                    "vertex" | "fragment" | "kernel" | "compute" | "mesh" | "object" | "visible" | "intersection" | "stitchable" if !self.peek_at(1).is("(") && !self.peek_at(1).is("=") && !self.peek_at(1).is(";") && !self.peek_at(1).is(",") => {
                        let s = s.to_string();
                        self.pos += 1;
                        // `[[patch(quad, 4)]]` etc. may follow.
                        if s != "visible" && s != "stitchable" {
                            stage = Some(if s == "compute" { "kernel".to_string() } else { s });
                        }
                        continue;
                    }
                    "static" => {
                        self.pos += 1;
                        is_static = true;
                        continue;
                    }
                    "constexpr" | "consteval" => {
                        self.pos += 1;
                        constexpr = true;
                        continue;
                    }
                    "inline" | "METAL_FUNC" | "__inline__" | "extern" | "virtual" | "explicit" | "mutable" | "__attribute__" | "noinline" | "always_inline" | "register" => {
                        if s == "__attribute__" {
                            self.pos += 1;
                            self.skip_parens()?;
                        } else {
                            self.pos += 1;
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            break;
        }
        for a in &attrs {
            match a.name.as_str() {
                "kernel" | "vertex" | "fragment" | "mesh" | "object" => stage = Some(a.name.clone()),
                _ => {}
            }
        }
        // Conversion operator: `operator T() const`.
        if self.is_id("operator") {
            self.pos += 1;
            let t = self.type_id_no_decl_ptrs()?;
            return Ok(vec![Rc::new(Item::Func(Rc::new(self.function_rest(FnName::Conversion(t.clone()), t, attrs, stage, is_static, constexpr, line, None)?)))]);
        }
        let base = self.decl_specifiers_with_flags(&mut is_static, &mut constexpr)?;
        attrs.extend(self.attrs()?);
        // Function or variable(s).
        let save = self.pos;
        let (t, name, opname, spec_args, inner_attrs) = self.declarator_fn(base.clone())?;
        if self.is("(") && (opname.is_some() || name.is_some()) && self.looks_like_params() {
            attrs.extend(inner_attrs);
            let fname = match opname {
                Some(o) => FnName::Operator(o),
                None => FnName::Ident(name.unwrap()),
            };
            let f = self.function_rest(fname, t, attrs, stage, is_static, constexpr, line, spec_args)?;
            return Ok(vec![Rc::new(Item::Func(Rc::new(f)))]);
        }
        self.pos = save;
        self.var_list(base, attrs, is_static, constexpr)
    }

    /// After `name` and before `(`: distinguish a parameter list from a constructor-style
    /// initializer `T x(1, 2);` by checking whether the first token starts a type.
    fn looks_like_params(&self) -> bool {
        let t = self.peek_at(1);
        if t.is(")") || t.is("[") {
            return true;
        }
        if let Some(n) = t.ident() {
            if self.is_type_name(n) || space_of(n).is_some() || matches!(n, "const" | "typename" | "volatile" | "struct" | "unsigned" | "signed" | "auto" | "metal" | "void" | "class" | "enum") {
                return true;
            }
            // Qualified type `ns::T`.
            if self.peek_at(2).is("::") {
                return true;
            }
        }
        false
    }

    fn function_rest(&mut self, name: FnName, ret: TypeExpr, mut attrs: Vec<Attr>, stage: Option<String>, is_static: bool, constexpr: bool, line: u32, spec_args: Option<Vec<TArg>>) -> R<FuncDecl> {
        let (params, variadic) = self.params()?;
        let mut konst = false;
        loop {
            if self.eat_id("const") {
                konst = true;
            } else if let Some(s) = self.peek().ident().and_then(space_of) {
                let _ = s;
                self.pos += 1;
            } else if self.eat_id("volatile") || self.eat_id("noexcept") || self.eat_id("override") || self.eat_id("final") {
            } else if self.eat("&") || self.eat("&&") {
            } else {
                break;
            }
        }
        attrs.extend(self.attrs()?);
        let mut ret = ret;
        if self.eat("->") {
            ret = self.type_id()?;
        }
        let mut body = None;
        let mut deleted = false;
        if self.eat("=") {
            if self.eat_id("delete") {
                deleted = true;
            } else {
                self.eat_id("default");
                self.eat_id("0");
            }
            self.expect(";")?;
        } else if self.is("{") {
            self.push_scope();
            for p in &params {
                let _ = p;
            }
            let b = self.block();
            self.pop_scope();
            body = Some(Rc::new(b?));
        } else {
            self.expect(";")?;
        }
        Ok(FuncDecl { name, ret, params, variadic, body, konst, is_static, constexpr, stage, attrs, ctor_inits: Vec::new(), line, spec_args, deleted })
    }

    fn params(&mut self) -> R<(Vec<Param>, bool)> {
        self.expect("(")?;
        let mut out = Vec::new();
        let mut variadic = false;
        if self.is_id("void") && self.peek_at(1).is(")") {
            self.pos += 2;
            return Ok((out, false));
        }
        while !self.is(")") {
            if self.eat("...") {
                variadic = true;
                break;
            }
            let mut attrs = self.attrs()?;
            let base = self.decl_specifiers()?;
            self.eat("...");
            let (t, name, inner_attrs) = self.declarator_with_attrs(base)?;
            attrs.extend(inner_attrs);
            attrs.extend(self.attrs()?);
            let default = if self.eat("=") { Some(self.assign_expr()?) } else { None };
            out.push(Param { ty: t, name, attrs, default });
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        Ok((out, variadic))
    }

    fn var_list(&mut self, base: TypeExpr, attrs: Vec<Attr>, is_static: bool, constexpr: bool) -> R<Vec<Rc<Item>>> {
        let mut out = Vec::new();
        loop {
            let line = self.peek().line;
            let (t, name, inner_attrs) = self.declarator_with_attrs(base.clone())?;
            let mut a = attrs.clone();
            a.extend(inner_attrs);
            a.extend(self.attrs()?);
            let name = name.unwrap_or_default();
            let init = if self.eat("=") {
                Some(self.init_expr()?)
            } else if self.is("{") {
                self.pos += 1;
                Some(Expr::Brace(None, self.args("}")?))
            } else if self.is("(") {
                self.pos += 1;
                let args = self.args(")")?;
                Some(Expr::Construct(Box::new(t.clone()), args))
            } else if self.is(":") {
                // bit-field width
                self.pos += 1;
                let w = self.cond_expr()?;
                a.push(Attr { name: "bitfield".into(), args: vec![w] });
                None
            } else {
                None
            };
            out.push(Rc::new(Item::Var(Rc::new(VarDecl { ty: t, name, init, attrs: a, is_static, constexpr, line }))));
            if !self.eat(",") {
                break;
            }
        }
        self.expect(";")?;
        Ok(out)
    }

    fn init_expr(&mut self) -> R<Expr> {
        if self.is("{") {
            self.pos += 1;
            return Ok(Expr::Brace(None, self.args("}")?));
        }
        self.assign_expr()
    }

    fn decl_specifiers_with_struct(&mut self) -> R<(TypeExpr, Vec<Rc<Item>>)> {
        if (self.is_id("struct") || self.is_id("union") || self.is_id("class")) && self.struct_def_follows() {
            let s = self.struct_decl(Vec::new())?;
            let name = if s.name.is_empty() { format!("__anon_struct_{}", self.pos) } else { s.name.clone() };
            let s = if s.name.is_empty() { Rc::new(StructDecl { name: name.clone(), ..(*s).clone() }) } else { s };
            self.add_type(&name);
            return Ok((TypeExpr::named(&name), vec![Rc::new(Item::Struct(s))]));
        }
        if self.is_id("enum") && self.enum_def_follows() {
            let e = self.enum_decl()?;
            return Ok((TypeExpr::named(&e.name), vec![Rc::new(Item::Enum(e))]));
        }
        Ok((self.decl_specifiers()?, Vec::new()))
    }

    /// const/volatile/address space/typename + base type name.
    fn decl_specifiers(&mut self) -> R<TypeExpr> {
        let mut is_static = false;
        let mut constexpr = false;
        self.decl_specifiers_with_flags(&mut is_static, &mut constexpr)
    }

    fn decl_specifiers_with_flags(&mut self, is_static: &mut bool, constexpr: &mut bool) -> R<TypeExpr> {
        let mut konst = false;
        let mut space = None;
        let mut typename = false;
        let mut base = None;
        let mut unsigned: Option<bool> = None;
        let mut longs = 0;
        loop {
            let Some(s) = self.peek().ident().map(|s| s.to_string()) else { break };
            match s.as_str() {
                "const" => {
                    self.pos += 1;
                    konst = true;
                }
                "static" => {
                    self.pos += 1;
                    *is_static = true;
                }
                "constexpr" | "consteval" => {
                    self.pos += 1;
                    *constexpr = true;
                }
                "volatile" | "inline" | "mutable" | "register" | "METAL_FUNC" => {
                    self.pos += 1;
                }
                "typename" | "struct" | "class" | "enum" | "union" => {
                    self.pos += 1;
                    typename = true;
                }
                "unsigned" => {
                    self.pos += 1;
                    unsigned = Some(true);
                }
                "signed" => {
                    self.pos += 1;
                    unsigned = Some(false);
                }
                "long" if base.is_none() => {
                    self.pos += 1;
                    longs += 1;
                }
                "short" if base.is_none() && unsigned.is_some() => {
                    self.pos += 1;
                    base = Some(BaseType::Named(QName::simple(if unsigned == Some(true) { "ushort" } else { "short" })));
                }
                "char" if base.is_none() && unsigned.is_some() => {
                    self.pos += 1;
                    base = Some(BaseType::Named(QName::simple(if unsigned == Some(true) { "uchar" } else { "char" })));
                }
                "int" if base.is_none() && (unsigned.is_some() || longs > 0) => {
                    self.pos += 1;
                }
                _ if space_of(&s).is_some() && !self.peek_at(1).is("::") => {
                    self.pos += 1;
                    space = space_of(&s);
                }
                _ if base.is_none() => {
                    if s == "void" {
                        self.pos += 1;
                        base = Some(BaseType::Void);
                    } else if s == "auto" {
                        self.pos += 1;
                        base = Some(BaseType::Auto);
                    } else if s == "decltype" {
                        self.pos += 1;
                        self.expect("(")?;
                        let e = self.expr()?;
                        self.expect(")")?;
                        base = Some(BaseType::Decltype(Box::new(e)));
                    } else {
                        let q = self.qname(true)?;
                        base = Some(BaseType::Named(q));
                    }
                }
                _ => break,
            }
            if self.is("::") && base.is_none() {
                let q = self.qname(true)?;
                base = Some(BaseType::Named(q));
            }
        }
        if base.is_none() && self.is("::") {
            base = Some(BaseType::Named(self.qname(true)?));
        }
        let base = match base {
            Some(b) => b,
            None if unsigned.is_some() || longs > 0 => {
                let n = match (unsigned, longs) {
                    (Some(true), 0) => "uint",
                    (_, 0) => "int",
                    (Some(true), _) => "ulong",
                    _ => "long",
                };
                BaseType::Named(QName::simple(n))
            }
            None => return self.err("expected a type"),
        };
        let base = match (&base, unsigned, longs) {
            (BaseType::Named(q), Some(true), _) if q.is_simple() && matches!(q.last(), "int" | "uint") => BaseType::Named(QName::simple(if longs > 0 { "ulong" } else { "uint" })),
            (BaseType::Named(q), _, l) if l > 0 && q.is_simple() && q.last() == "double" => BaseType::Named(QName::simple("double")),
            _ => base,
        };
        // Trailing const / address space after the type: `float const`, `T const device*`.
        loop {
            if self.eat_id("const") {
                konst = true;
            } else if self.eat_id("volatile") {
            } else if let Some(sp) = self.peek().ident().and_then(space_of) {
                if self.peek_at(1).is("::") {
                    break;
                }
                self.pos += 1;
                space = Some(sp);
            } else {
                break;
            }
        }
        Ok(TypeExpr { base, konst, space, decl: Vec::new(), typename })
    }

    /// Pointer/reference/array declarator with an optional name.
    fn declarator(&mut self, base: TypeExpr) -> R<(TypeExpr, Option<String>)> {
        let (t, n, _) = self.declarator_with_attrs(base)?;
        Ok((t, n))
    }

    fn declarator_with_attrs(&mut self, base: TypeExpr) -> R<(TypeExpr, Option<String>, Vec<Attr>)> {
        let (t, n, op, _, inner_attrs) = self.declarator_fn(base)?;
        if op.is_some() {
            return self.err("unexpected operator");
        }
        Ok((t, n, inner_attrs))
    }

    fn declarator_fn(&mut self, mut t: TypeExpr) -> R<(TypeExpr, Option<String>, Option<String>, Option<Vec<TArg>>, Vec<Attr>)> {
        let mut ptrs = Vec::new();
        loop {
            if self.eat("*") {
                let mut konst = false;
                let mut space = None;
                loop {
                    if self.eat_id("const") {
                        konst = true;
                    } else if self.eat_id("volatile") || self.eat_id("restrict") || self.eat_id("__restrict") {
                    } else if let Some(sp) = self.peek().ident().and_then(space_of) {
                        self.pos += 1;
                        space = Some(sp);
                    } else {
                        break;
                    }
                }
                let _ = space;
                ptrs.push(Decl::Ptr { space: None, konst });
            } else if self.eat("&") {
                ptrs.push(Decl::Ref { space: None, rvalue: false });
            } else if self.eat("&&") {
                ptrs.push(Decl::Ref { space: None, rvalue: true });
            } else if self.is_id("const") || self.is_id("volatile") {
                self.pos += 1;
            } else {
                break;
            }
        }
        // Parenthesized declarator `(*name)` / `(&name)[4]` / `(&pos [[buffer(0)]])[]`.
        let mut inner_ptrs = Vec::new();
        let mut inner_attrs = Vec::new();
        let mut name = None;
        let mut op = None;
        let mut spec = None;
        if self.is("(") && (self.peek_at(1).is("*") || self.peek_at(1).is("&")) {
            self.pos += 1;
            while self.eat("*") {
                inner_ptrs.push(Decl::Ptr { space: None, konst: false });
            }
            while self.eat("&") {
                inner_ptrs.push(Decl::Ref { space: None, rvalue: false });
            }
            if let Tok::Ident(_) = self.peek().t {
                name = Some(self.ident()?);
            }
            inner_attrs.extend(self.attrs()?);
            self.expect(")")?;
        } else if self.is_id("operator") {
            self.pos += 1;
            let o = if self.eat("(") {
                self.expect(")")?;
                "()".to_string()
            } else if self.eat("[") {
                self.expect("]")?;
                "[]".to_string()
            } else {
                match self.next().t {
                    Tok::Punct(p) => p.to_string(),
                    Tok::Ident(s) => s,
                    _ => return self.err("bad operator"),
                }
            };
            op = Some(o);
        } else if let Tok::Ident(n) = &self.peek().t {
            let n = n.clone();
            if !matches!(n.as_str(), "const" | "override" | "final") {
                self.pos += 1;
                name = Some(n.clone());
                // `Name::method` out-of-class definitions keep the last part.
                while self.is("::") {
                    self.pos += 1;
                    if self.is_id("operator") {
                        self.pos += 1;
                        op = Some(match self.next().t {
                            Tok::Punct(p) => p.to_string(),
                            _ => return self.err("bad operator"),
                        });
                        name = None;
                        break;
                    }
                    name = Some(self.ident()?);
                }
                // Explicit specialization `f<int>(...)`.
                if self.is("<") && name.as_ref().map(|n| self.is_template_name(n)).unwrap_or(false) {
                    self.pos += 1;
                    spec = Some(self.targs()?);
                }
            }
        }
        let mut arrays = Vec::new();
        loop {
            // attributes between name and array/params, e.g. `float x [[position]]`.
            if self.is("[") && !self.peek_at(1).is("[") {
                self.pos += 1;
                if self.eat("]") {
                    arrays.push(Decl::Array(None));
                } else {
                    let e = self.cond_expr()?;
                    self.expect("]")?;
                    arrays.push(Decl::Array(Some(e)));
                }
            } else {
                break;
            }
        }
        // Declarators: base, then pointers, then inner pointers, arrays outermost
        // for `T* a[3]` (array of pointers); `T (*a)[3]` is pointer to array.
        if inner_ptrs.is_empty() {
            t.decl.extend(ptrs);
            t.decl.extend(arrays.into_iter().rev());
        } else {
            t.decl.extend(ptrs);
            t.decl.extend(arrays.into_iter().rev());
            t.decl.extend(inner_ptrs);
        }
        Ok((t, name, op, spec, inner_attrs))
    }

    /// Type-id (no declarator name): `const device float*`.
    pub fn type_id(&mut self) -> R<TypeExpr> {
        let base = self.decl_specifiers()?;
        let (t, _) = self.abstract_declarator(base)?;
        Ok(t)
    }

    fn type_id_no_decl_ptrs(&mut self) -> R<TypeExpr> {
        let base = self.decl_specifiers()?;
        let mut t = base;
        loop {
            if self.eat("*") {
                t.decl.push(Decl::Ptr { space: None, konst: false });
            } else if self.eat("&") {
                t.decl.push(Decl::Ref { space: None, rvalue: false });
            } else {
                break;
            }
        }
        Ok(t)
    }

    fn abstract_declarator(&mut self, mut t: TypeExpr) -> R<(TypeExpr, ())> {
        loop {
            if self.eat("*") {
                let mut konst = false;
                loop {
                    if self.eat_id("const") {
                        konst = true;
                    } else if self.peek().ident().and_then(space_of).is_some() || self.is_id("volatile") || self.is_id("restrict") {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                t.decl.push(Decl::Ptr { space: None, konst });
            } else if self.eat("&") {
                t.decl.push(Decl::Ref { space: None, rvalue: false });
            } else if self.eat("&&") {
                t.decl.push(Decl::Ref { space: None, rvalue: true });
            } else if self.is("[") && !self.peek_at(1).is("[") {
                self.pos += 1;
                if self.eat("]") {
                    t.decl.push(Decl::Array(None));
                } else {
                    let e = self.cond_expr()?;
                    self.expect("]")?;
                    t.decl.push(Decl::Array(Some(e)));
                }
            } else if self.is("(") && (self.peek_at(1).is("*") || self.peek_at(1).is("&") || self.peek_at(1).is("&&")) {
                // Parenthesized abstract declarator: `(*)`, `(&)[]`, `(&)[4]`.
                self.pos += 1;
                let mut inner_ptrs = Vec::new();
                loop {
                    if self.eat("*") {
                        let mut konst = false;
                        loop {
                            if self.eat_id("const") {
                                konst = true;
                            } else if self.peek().ident().and_then(space_of).is_some()
                                || self.is_id("volatile")
                                || self.is_id("restrict")
                            {
                                self.pos += 1;
                            } else {
                                break;
                            }
                        }
                        inner_ptrs.push(Decl::Ptr { space: None, konst });
                    } else if self.eat("&") {
                        inner_ptrs.push(Decl::Ref { space: None, rvalue: false });
                    } else if self.eat("&&") {
                        inner_ptrs.push(Decl::Ref { space: None, rvalue: true });
                    } else if self.eat_id("const") || self.eat_id("volatile") {
                    } else {
                        break;
                    }
                }
                self.expect(")")?;
                let mut arrays = Vec::new();
                while self.is("[") && !self.peek_at(1).is("[") {
                    self.pos += 1;
                    if self.eat("]") {
                        arrays.push(Decl::Array(None));
                    } else {
                        let e = self.cond_expr()?;
                        self.expect("]")?;
                        arrays.push(Decl::Array(Some(e)));
                    }
                }
                t.decl.extend(arrays.into_iter().rev());
                t.decl.extend(inner_ptrs);
            } else {
                break;
            }
        }
        Ok((t, ()))
    }

    /// Possibly-qualified name with template arguments on segments that name templates.
    fn qname(&mut self, in_type: bool) -> R<QName> {
        let global = self.eat("::");
        let mut segs = Vec::new();
        loop {
            self.eat_id("template");
            let n = self.ident()?;
            let mut targs = None;
            if self.is("<") && (self.is_template_name(&n) || (in_type && !segs.is_empty() && self.angle_closes())) {
                self.pos += 1;
                targs = Some(self.targs()?);
            }
            segs.push((n, targs));
            if self.is("::") && (self.peek_at(1).ident().is_some() || self.peek_at(1).ident() == Some("template")) {
                self.pos += 1;
                continue;
            }
            break;
        }
        Ok(QName { global, segs })
    }

    fn angle_closes(&self) -> bool {
        let mut d = 0i32;
        let mut i = 0;
        loop {
            let t = self.peek_at(i);
            if t.is("<") {
                d += 1;
            } else if t.is(">") {
                d -= 1;
                if d == 0 {
                    return true;
                }
            } else if t.is(">>") {
                d -= 2;
                if d <= 0 {
                    return true;
                }
            } else if t.is(";") || t.is("{") || t.is("}") || matches!(t.t, Tok::Eof) {
                return false;
            }
            i += 1;
        }
    }

    /// Template argument list after `<`, through the closing `>`.
    fn targs(&mut self) -> R<Vec<TArg>> {
        let mut out = Vec::new();
        while !self.is(">") && !self.is(">>") && !self.is(">=") && !self.is(">>=") {
            if self.starts_type_arg() {
                let save = self.pos;
                match self.type_id() {
                    Ok(t) if self.is(",") || self.is(">") || self.is(">>") || self.is("...") => {
                        self.eat("...");
                        out.push(TArg::Type(t));
                    }
                    _ => {
                        self.pos = save;
                        out.push(TArg::Expr(self.cond_expr_noangle()?));
                    }
                }
            } else {
                out.push(TArg::Expr(self.cond_expr_noangle()?));
                self.eat("...");
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect(">")?;
        Ok(out)
    }

    fn starts_type_arg(&self) -> bool {
        self.starts_type()
    }

    /// Does the current token begin a type?
    fn starts_type(&self) -> bool {
        let t = self.peek();
        match t.ident() {
            Some(n) => {
                if matches!(n, "const" | "volatile" | "typename" | "struct" | "unsigned" | "signed" | "void" | "auto" | "decltype" | "enum" | "class" | "union") {
                    return true;
                }
                if space_of(n).is_some() && !self.peek_at(1).is("::") {
                    return true;
                }
                if self.is_type_name(n) {
                    // `float4(...)` is still a type at the start.
                    return true;
                }
                // ns::Type
                if self.peek_at(1).is("::") {
                    let mut i = 0;
                    while self.peek_at(i + 1).is("::") && self.peek_at(i + 2).ident().is_some() {
                        i += 2;
                    }
                    if let Some(last) = self.peek_at(i).ident() {
                        return self.is_type_name(last);
                    }
                }
                false
            }
            None => t.is("::") && self.peek_at(1).ident().map(|n| self.is_type_name(n)).unwrap_or(false),
        }
    }

    // ------------------------------------------------------------ statements

    pub fn block(&mut self) -> R<Stmt> {
        self.expect("{")?;
        self.push_scope();
        let mut out = Vec::new();
        while !self.is("}") {
            if matches!(self.peek().t, Tok::Eof) {
                self.pop_scope();
                return self.err("unterminated block");
            }
            match self.stmt() {
                Ok(s) => out.push(s),
                Err(e) => {
                    self.pop_scope();
                    return Err(e);
                }
            }
        }
        self.pop_scope();
        self.expect("}")?;
        Ok(Stmt::Block(out))
    }

    fn stmt(&mut self) -> R<Stmt> {
        let line = self.peek().line;
        let s = self.stmt_inner()?;
        if matches!(s, Stmt::Expr(_) | Stmt::Var(_) | Stmt::Return(_)) {
            return Ok(Stmt::Block(vec![Stmt::Line(line), s]));
        }
        Ok(s)
    }

    fn stmt_inner(&mut self) -> R<Stmt> {
        if self.is("{") {
            return self.block();
        }
        if self.eat(";") {
            return Ok(Stmt::Empty);
        }
        self.attrs()?;
        if let Some(kw) = self.peek().ident().map(|s| s.to_string()) {
            match kw.as_str() {
                "if" => {
                    self.pos += 1;
                    let constexpr = self.eat_id("constexpr");
                    self.expect("(")?;
                    self.push_scope();
                    let (init, cond) = self.condition()?;
                    self.expect(")")?;
                    let then = self.stmt()?;
                    let els = if self.eat_id("else") { Some(Box::new(self.stmt()?)) } else { None };
                    self.pop_scope();
                    return Ok(Stmt::If(Box::new(init), cond, Box::new(then), els, constexpr));
                }
                "while" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    let b = self.stmt()?;
                    return Ok(Stmt::While(c, Box::new(b)));
                }
                "do" => {
                    self.pos += 1;
                    let b = self.stmt()?;
                    if !self.eat_id("while") {
                        return self.err("expected 'while'");
                    }
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    self.expect(";")?;
                    return Ok(Stmt::DoWhile(Box::new(b), c));
                }
                "for" => {
                    self.pos += 1;
                    self.expect("(")?;
                    self.push_scope();
                    let init = if self.eat(";") {
                        None
                    } else {
                        let s = self.simple_stmt()?;
                        self.expect(";")?;
                        Some(Box::new(s))
                    };
                    let cond = if self.is(";") { None } else { Some(self.expr()?) };
                    self.expect(";")?;
                    let step = if self.is(")") { None } else { Some(self.expr()?) };
                    self.expect(")")?;
                    let body = self.stmt();
                    self.pop_scope();
                    return Ok(Stmt::For(init, cond, step, Box::new(body?)));
                }
                "switch" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    let b = self.stmt()?;
                    return Ok(Stmt::Switch(c, Box::new(b)));
                }
                "case" => {
                    self.pos += 1;
                    let e = self.cond_expr()?;
                    self.expect(":")?;
                    return Ok(Stmt::Case(e));
                }
                "default" if self.peek_at(1).is(":") => {
                    self.pos += 2;
                    return Ok(Stmt::Default);
                }
                "break" => {
                    self.pos += 1;
                    self.expect(";")?;
                    return Ok(Stmt::Break);
                }
                "continue" => {
                    self.pos += 1;
                    self.expect(";")?;
                    return Ok(Stmt::Continue);
                }
                "return" => {
                    self.pos += 1;
                    if self.eat(";") {
                        return Ok(Stmt::Return(None));
                    }
                    let e = if self.is("{") { self.init_expr()? } else { self.expr()? };
                    self.expect(";")?;
                    return Ok(Stmt::Return(Some(e)));
                }
                "using" | "typedef" | "static_assert" | "template" | "namespace" => {
                    let items = self.item()?;
                    let mut out = Vec::new();
                    for it in items {
                        out.push(Stmt::Local(it));
                    }
                    return Ok(Stmt::Block(out));
                }
                "struct" | "union" | "class" | "enum" if (kw == "enum" && self.enum_def_follows()) || (kw != "enum" && self.struct_def_follows()) => {
                    let items = self.item()?;
                    let mut out = Vec::new();
                    for it in items {
                        match &*it {
                            Item::Var(v) => out.push(Stmt::Var(vec![(**v).clone()])),
                            _ => out.push(Stmt::Local(it)),
                        }
                    }
                    return Ok(Stmt::Block(out));
                }
                _ => {}
            }
        }
        let s = self.simple_stmt()?;
        self.expect(";")?;
        Ok(s)
    }

    /// `if (T x = e)` / `if (init; cond)` / `if (e)`.
    fn condition(&mut self) -> R<(Stmt, Option<Expr>)> {
        if self.is_decl_start() {
            let s = self.simple_stmt()?;
            if self.eat(";") {
                let c = self.expr()?;
                return Ok((s, Some(c)));
            }
            if let Stmt::Var(v) = &s {
                let name = v[0].name.clone();
                return Ok((s, Some(Expr::Name(QName::simple(&name)))));
            }
            return Ok((Stmt::Empty, None));
        }
        let e = self.expr()?;
        Ok((Stmt::Empty, Some(e)))
    }

    fn is_decl_start(&self) -> bool {
        let t = self.peek();
        let Some(n) = t.ident() else { return t.is("::") && self.qualified_decl_follows(1) };
        if matches!(n, "const" | "constexpr" | "static" | "typename" | "auto" | "unsigned" | "signed" | "volatile" | "struct" | "decltype" | "register" | "thread_local") {
            return true;
        }
        if space_of(n).is_some() && !self.peek_at(1).is("::") && !self.peek_at(1).is("(") {
            return true;
        }
        if self.is_type_name(n) {
            let nx = self.peek_at(1);
            if nx.ident().is_some() {
                return true;
            }
            if nx.is("*") || nx.is("&") || nx.is("&&") {
                return true;
            }
            if nx.is("<") && self.is_template_name(n) {
                return self.after_template_is_decl(1);
            }
            if nx.is("::") {
                return self.qualified_decl_follows(0);
            }
            if nx.is("[") && self.peek_at(2).is("[") {
                return true;
            }
            return false;
        }
        if self.peek_at(1).is("::") || (self.peek_at(1).is("<") && self.is_template_name(n)) {
            return self.qualified_decl_follows(0);
        }
        false
    }

    fn after_template_is_decl(&self, start: usize) -> bool {
        // Skip balanced <...> then look for an identifier or */& + identifier.
        let mut i = start;
        let mut d = 0i32;
        loop {
            let t = self.peek_at(i);
            if t.is("<") {
                d += 1;
            } else if t.is(">") {
                d -= 1;
            } else if t.is(">>") {
                d -= 2;
            } else if t.is(";") || matches!(t.t, Tok::Eof) {
                return false;
            }
            i += 1;
            if d <= 0 {
                break;
            }
        }
        while self.peek_at(i).is("::") {
            i += 2;
            if self.peek_at(i).is("<") {
                let mut d = 0;
                loop {
                    let t = self.peek_at(i);
                    if t.is("<") {
                        d += 1;
                    } else if t.is(">") {
                        d -= 1;
                    } else if t.is(">>") {
                        d -= 2;
                    }
                    i += 1;
                    if d <= 0 {
                        break;
                    }
                }
            }
        }
        let t = self.peek_at(i);
        if t.ident().is_some() {
            return true;
        }
        if (t.is("*") || t.is("&")) && self.peek_at(i + 1).ident().is_some() {
            return true;
        }
        false
    }

    /// `a::b::c<..> name` declares; `a::b(...)` calls.
    fn qualified_decl_follows(&self, start: usize) -> bool {
        let mut i = start;
        if self.peek_at(i).is("::") {
            i += 1;
        }
        loop {
            if self.peek_at(i).ident() == Some("template") {
                i += 1;
            }
            if self.peek_at(i).ident().is_none() {
                return false;
            }
            let name = self.peek_at(i).ident().unwrap().to_string();
            i += 1;
            if self.peek_at(i).is("<") && (self.is_template_name(&name) || self.peek_at(i + 1).ident().map(|n| self.is_type_name(n)).unwrap_or(false)) {
                let mut d = 0i32;
                loop {
                    let t = self.peek_at(i);
                    if t.is("<") {
                        d += 1;
                    } else if t.is(">") {
                        d -= 1;
                    } else if t.is(">>") {
                        d -= 2;
                    } else if t.is(";") || matches!(t.t, Tok::Eof) {
                        return false;
                    }
                    i += 1;
                    if d <= 0 {
                        break;
                    }
                }
            }
            if self.peek_at(i).is("::") {
                i += 1;
                continue;
            }
            break;
        }
        let t = self.peek_at(i);
        if t.ident().is_some() && !matches!(t.ident(), Some("and" | "or")) {
            return true;
        }
        if (t.is("*") || t.is("&")) && self.peek_at(i + 1).ident().is_some() && !self.peek_at(i + 2).is("(") {
            // `ns::T * p` declares; `ns::x * y` multiplies — a statement of the latter has no effect.
            return true;
        }
        false
    }

    fn simple_stmt(&mut self) -> R<Stmt> {
        if self.is_decl_start() {
            let line = self.peek().line;
            let mut is_static = false;
            let mut constexpr = false;
            loop {
                if self.eat_id("static") {
                    is_static = true;
                } else if self.eat_id("constexpr") {
                    constexpr = true;
                } else if self.eat_id("register") || self.eat_id("thread_local") {
                } else {
                    break;
                }
            }
            let base = self.decl_specifiers()?;
            let mut out = Vec::new();
            loop {
                let (t, name) = self.declarator(base.clone())?;
                let attrs = self.attrs()?;
                let name = match name {
                    Some(n) => n,
                    None => return self.err("expected a variable name"),
                };
                let init = if self.eat("=") {
                    Some(self.init_expr()?)
                } else if self.is("{") {
                    self.pos += 1;
                    Some(Expr::Brace(None, self.args("}")?))
                } else if self.is("(") {
                    self.pos += 1;
                    let a = self.args(")")?;
                    Some(Expr::Construct(Box::new(t.clone()), a))
                } else {
                    None
                };
                out.push(VarDecl { ty: t, name, init, attrs, is_static, constexpr, line });
                if !self.eat(",") {
                    break;
                }
            }
            return Ok(Stmt::Var(out));
        }
        Ok(Stmt::Expr(self.expr()?))
    }

    // ------------------------------------------------------------ expressions

    pub fn expr(&mut self) -> R<Expr> {
        let mut e = self.assign_expr()?;
        while self.eat(",") {
            let r = self.assign_expr()?;
            e = Expr::Comma(Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn args(&mut self, close: &str) -> R<Vec<Expr>> {
        let mut out = Vec::new();
        while !self.is(close) {
            if close == "}" && self.is(".") {
                self.pos += 1;
                let n = self.ident()?;
                self.expect("=")?;
                let v = self.init_expr()?;
                out.push(Expr::Designated(n, Box::new(v)));
            } else if self.is("{") {
                out.push(self.init_expr()?);
            } else {
                out.push(self.assign_expr()?);
            }
            self.eat("...");
            if !self.eat(",") {
                break;
            }
        }
        self.expect(close)?;
        Ok(out)
    }

    pub fn assign_expr(&mut self) -> R<Expr> {
        self.assign_expr_ex(false)
    }

    fn assign_expr_ex(&mut self, noangle: bool) -> R<Expr> {
        let lhs = self.cond_ex(noangle)?;
        if let Tok::Punct(p) = self.peek().t {
            if matches!(p, "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=") {
                self.pos += 1;
                let rhs = if self.is("{") { self.init_expr()? } else { self.assign_expr_ex(noangle)? };
                return Ok(Expr::Assign(p, Box::new(lhs), Box::new(rhs)));
            }
        }
        Ok(lhs)
    }

    pub fn cond_expr(&mut self) -> R<Expr> {
        self.cond_ex(false)
    }
    fn cond_expr_noangle(&mut self) -> R<Expr> {
        self.cond_ex(true)
    }

    fn cond_ex(&mut self, noangle: bool) -> R<Expr> {
        let c = self.binary(0, noangle)?;
        if self.eat("?") {
            let a = self.assign_expr_ex(false)?;
            self.expect(":")?;
            let b = self.assign_expr_ex(noangle)?;
            return Ok(Expr::Cond(Box::new(c), Box::new(a), Box::new(b)));
        }
        Ok(c)
    }

    fn binop_prec(&self, noangle: bool) -> Option<(&'static str, u32)> {
        let t = self.peek();
        let p = match &t.t {
            Tok::Punct(p) => *p,
            Tok::Ident(s) if s == "and" => "&&",
            Tok::Ident(s) if s == "or" => "||",
            _ => return None,
        };
        let prec = match p {
            "||" => 1,
            "&&" => 2,
            "|" => 3,
            "^" => 4,
            "&" => 5,
            "==" | "!=" => 6,
            "<" | "<=" | ">=" => 7,
            ">" if !noangle => 7,
            "<<" => 8,
            ">>" if !noangle => 8,
            "+" | "-" => 9,
            "*" | "/" | "%" => 10,
            _ => return None,
        };
        Some((p, prec))
    }

    fn binary(&mut self, min: u32, noangle: bool) -> R<Expr> {
        let mut lhs = self.unary()?;
        while let Some((op, prec)) = self.binop_prec(noangle) {
            if prec < min {
                break;
            }
            self.pos += 1;
            let rhs = self.binary(prec + 1, noangle)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> R<Expr> {
        if let Tok::Punct(p) = self.peek().t {
            match p {
                "-" | "+" | "!" | "~" | "*" | "&" => {
                    self.pos += 1;
                    let e = self.unary()?;
                    return Ok(Expr::Unary(p, Box::new(e)));
                }
                "++" | "--" => {
                    self.pos += 1;
                    let e = self.unary()?;
                    return Ok(Expr::Unary(p, Box::new(e)));
                }
                "(" => {
                    // C-style cast?
                    let save = self.pos;
                    self.pos += 1;
                    if self.starts_type() && !self.qualified_value_follows() {
                        if let Ok(t) = self.type_id() {
                            if self.eat(")") {
                                let starts_operand = match &self.peek().t {
                                    Tok::Punct(q) => matches!(*q, "(" | "-" | "+" | "!" | "~" | "*" | "&" | "{" | "++" | "--" | "::"),
                                    Tok::Eof => false,
                                    _ => true,
                                };
                                if starts_operand {
                                    let e = self.unary()?;
                                    return Ok(Expr::Cast(Box::new(t), Box::new(e), "c"));
                                }
                            }
                        }
                    }
                    self.pos = save;
                }
                _ => {}
            }
        }
        if self.eat_id("not") {
            let e = self.unary()?;
            return Ok(Expr::Unary("!", Box::new(e)));
        }
        if self.is_id("sizeof") || self.is_id("alignof") || self.is_id("__alignof__") {
            let is_align = !self.is_id("sizeof");
            self.pos += 1;
            if self.is("(") {
                let save = self.pos;
                self.pos += 1;
                if self.starts_type() {
                    if let Ok(t) = self.type_id() {
                        if self.eat(")") {
                            return Ok(if is_align { Expr::AlignofType(Box::new(t)) } else { Expr::SizeofType(Box::new(t)) });
                        }
                    }
                }
                self.pos = save;
            }
            let e = self.unary()?;
            return Ok(Expr::SizeofExpr(Box::new(e)));
        }
        self.postfix()
    }

    /// `(x::y)` where y is a value, not a type.
    fn qualified_value_follows(&self) -> bool {
        false
    }

    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.eat("(") {
                let a = self.args(")")?;
                e = Expr::Call(Box::new(e), a);
            } else if self.is("[") && !self.peek_at(1).is("[") {
                self.pos += 1;
                let i = self.expr()?;
                self.expect("]")?;
                e = Expr::Index(Box::new(e), Box::new(i));
            } else if self.is(".") || self.is("->") {
                let arrow = self.next().is("->");
                self.eat_id("template");
                let name = if self.is("~") {
                    self.pos += 1;
                    format!("~{}", self.ident()?)
                } else if self.is_id("operator") {
                    self.pos += 1;
                    match self.next().t {
                        Tok::Punct(p) => format!("operator{p}"),
                        _ => return self.err("bad operator"),
                    }
                } else {
                    self.ident()?
                };
                let targs = if self.is("<") && self.is_template_name(&name) {
                    self.pos += 1;
                    Some(self.targs()?)
                } else {
                    None
                };
                e = Expr::Member(Box::new(e), name, arrow, targs);
            } else if self.is("++") || self.is("--") {
                let op = if self.next().is("++") { "++" } else { "--" };
                e = Expr::Post(op, Box::new(e));
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn primary(&mut self) -> R<Expr> {
        let t = self.peek().clone();
        match &t.t {
            Tok::Int(v, s) => {
                self.pos += 1;
                Ok(Expr::Int(*v, s.clone()))
            }
            Tok::Float(v, s) => {
                self.pos += 1;
                Ok(Expr::Float(*v, s.clone()))
            }
            Tok::Char(v) => {
                self.pos += 1;
                Ok(Expr::Char(*v))
            }
            Tok::Str(s) => {
                self.pos += 1;
                let mut s = s.clone();
                while let Tok::Str(more) = &self.peek().t {
                    s.push_str(more);
                    self.pos += 1;
                }
                Ok(Expr::Str(s))
            }
            Tok::Punct("(") => {
                self.pos += 1;
                let e = self.expr()?;
                self.expect(")")?;
                Ok(e)
            }
            Tok::Punct("{") => self.init_expr(),
            Tok::Punct("[") => self.lambda(),
            Tok::Ident(n) => {
                let n = n.clone();
                match n.as_str() {
                    "true" => {
                        self.pos += 1;
                        return Ok(Expr::Bool(true));
                    }
                    "false" => {
                        self.pos += 1;
                        return Ok(Expr::Bool(false));
                    }
                    "nullptr" | "NULL" => {
                        self.pos += 1;
                        return Ok(Expr::Nullptr);
                    }
                    "this" => {
                        self.pos += 1;
                        return Ok(Expr::This);
                    }
                    "static_cast" | "reinterpret_cast" | "const_cast" | "as_type" | "bit_cast" => {
                        self.pos += 1;
                        self.expect("<")?;
                        let ty = self.type_id()?;
                        self.expect(">")?;
                        self.expect("(")?;
                        let e = self.expr()?;
                        self.expect(")")?;
                        return Ok(match n.as_str() {
                            "as_type" | "bit_cast" => Expr::AsType(Box::new(ty), Box::new(e)),
                            "static_cast" => Expr::Cast(Box::new(ty), Box::new(e), "static"),
                            "reinterpret_cast" => Expr::Cast(Box::new(ty), Box::new(e), "reinterpret"),
                            _ => Expr::Cast(Box::new(ty), Box::new(e), "const"),
                        });
                    }
                    _ => {}
                }
                // Type-led expressions: T(args), T{args}.
                if self.starts_type() && !matches!(n.as_str(), "const" | "volatile") {
                    let save = self.pos;
                    if let Ok(ty) = self.decl_specifiers() {
                        let mut ty = ty;
                        // `vec<float, 4>(...)`, `float4(...)`, `metal::float4{...}`.
                        if self.eat("(") {
                            let a = self.args(")")?;
                            ty.decl.clear();
                            return Ok(Expr::Construct(Box::new(ty), a));
                        }
                        if self.is("{") {
                            self.pos += 1;
                            let a = self.args("}")?;
                            return Ok(Expr::Brace(Some(Box::new(ty)), a));
                        }
                        // A qualified name that turned out to be a value (`T::value`, enum `E::a`).
                        if let BaseType::Named(q) = &ty.base {
                            if !ty.konst && ty.space.is_none() {
                                return Ok(Expr::Name(q.clone()));
                            }
                        }
                    }
                    self.pos = save;
                }
                if n == "typename" {
                    self.pos += 1;
                    let q = self.qname(true)?;
                    if self.eat("(") {
                        let a = self.args(")")?;
                        return Ok(Expr::Construct(Box::new(TypeExpr { base: BaseType::Named(q), konst: false, space: None, decl: Vec::new(), typename: true }), a));
                    }
                    if self.eat("{") {
                        let a = self.args("}")?;
                        return Ok(Expr::Brace(Some(Box::new(TypeExpr { base: BaseType::Named(q), konst: false, space: None, decl: Vec::new(), typename: true })), a));
                    }
                    return Ok(Expr::Name(q));
                }
                let q = self.qname(false)?;
                Ok(Expr::Name(q))
            }
            Tok::Punct("::") => {
                let q = self.qname(false)?;
                Ok(Expr::Name(q))
            }
            _ => self.err("expected an expression"),
        }
    }

    fn lambda(&mut self) -> R<Expr> {
        let line = self.peek().line;
        self.expect("[")?;
        while !self.eat("]") {
            self.next();
        }
        let (params, variadic) = if self.is("(") { self.params()? } else { (Vec::new(), false) };
        self.eat_id("mutable");
        let ret = if self.eat("->") { self.type_id()? } else { TypeExpr { base: BaseType::Auto, konst: false, space: None, decl: Vec::new(), typename: false } };
        let body = self.block()?;
        Ok(Expr::Lambda(Rc::new(FuncDecl {
            name: FnName::Ident("__lambda".into()),
            ret,
            params,
            variadic,
            body: Some(Rc::new(body)),
            konst: false,
            is_static: false,
            constexpr: false,
            stage: None,
            attrs: Vec::new(),
            ctor_inits: Vec::new(),
            line,
            spec_args: None,
            deleted: false,
        })))
    }
}
