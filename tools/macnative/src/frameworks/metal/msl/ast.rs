//! Syntax tree for the Metal Shading Language (the C++14 subset shaders use).

use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub struct Attr {
    pub name: String,
    pub args: Vec<Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TArg {
    Type(TypeExpr),
    Expr(Expr),
}

/// `a::b<T>::c` — each segment may carry template arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct QName {
    pub global: bool,
    pub segs: Vec<(String, Option<Vec<TArg>>)>,
}

impl QName {
    pub fn simple(n: &str) -> QName {
        QName { global: false, segs: vec![(n.to_string(), None)] }
    }
    pub fn last(&self) -> &str {
        &self.segs.last().unwrap().0
    }
    pub fn is_simple(&self) -> bool {
        !self.global && self.segs.len() == 1 && self.segs[0].1.is_none()
    }
    pub fn text(&self) -> String {
        self.segs.iter().map(|s| s.0.clone()).collect::<Vec<_>>().join("::")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Space {
    Thread,
    Device,
    Constant,
    Threadgroup,
    ThreadgroupImageblock,
    RayData,
    ObjectData,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decl {
    Ptr { space: Option<Space>, konst: bool },
    Ref { space: Option<Space>, rvalue: bool },
    Array(Option<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum BaseType {
    Named(QName),
    Decltype(Box<Expr>),
    Auto,
    Void,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeExpr {
    pub base: BaseType,
    pub konst: bool,
    pub space: Option<Space>,
    /// Declarator parts applied inside-out: `float* a[3]` = [Ptr, Array(3)].
    pub decl: Vec<Decl>,
    pub typename: bool,
}

impl TypeExpr {
    pub fn named(n: &str) -> TypeExpr {
        TypeExpr { base: BaseType::Named(QName::simple(n)), konst: false, space: None, decl: Vec::new(), typename: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Int(u64, String),
    Float(f64, String),
    Bool(bool),
    Char(u64),
    Str(String),
    Name(QName),
    This,
    Nullptr,
    Unary(&'static str, Box<Expr>),
    Post(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Assign(&'static str, Box<Expr>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Member(Box<Expr>, String, bool, Option<Vec<TArg>>),
    Index(Box<Expr>, Box<Expr>),
    /// C-style or static/reinterpret/const cast.
    Cast(Box<TypeExpr>, Box<Expr>, &'static str),
    /// `T(args)` functional cast / constructor call.
    Construct(Box<TypeExpr>, Vec<Expr>),
    /// `T{args}` or bare `{args}` (type None).
    Brace(Option<Box<TypeExpr>>, Vec<Expr>),
    /// Designated initializer `.field = value` inside braces.
    Designated(String, Box<Expr>),
    AsType(Box<TypeExpr>, Box<Expr>),
    SizeofType(Box<TypeExpr>),
    SizeofExpr(Box<Expr>),
    AlignofType(Box<TypeExpr>),
    /// `[&](...) { ... }` — captured by reference.
    Lambda(Rc<FuncDecl>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct VarDecl {
    pub ty: TypeExpr,
    pub name: String,
    pub init: Option<Expr>,
    pub attrs: Vec<Attr>,
    pub is_static: bool,
    pub constexpr: bool,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Block(Vec<Stmt>),
    Var(Vec<VarDecl>),
    Expr(Expr),
    If(Box<Stmt>, Option<Expr>, Box<Stmt>, Option<Box<Stmt>>, bool),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    For(Option<Box<Stmt>>, Option<Expr>, Option<Expr>, Box<Stmt>),
    Switch(Expr, Box<Stmt>),
    Case(Expr),
    Default,
    Break,
    Continue,
    Return(Option<Expr>),
    /// Local type declarations (struct / using) inside a function.
    Local(Rc<Item>),
    Empty,
    Line(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FnName {
    Ident(String),
    Operator(String),
    Conversion(TypeExpr),
    Ctor,
    Dtor,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub ty: TypeExpr,
    pub name: Option<String>,
    pub attrs: Vec<Attr>,
    pub default: Option<Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FuncDecl {
    pub name: FnName,
    pub ret: TypeExpr,
    pub params: Vec<Param>,
    pub variadic: bool,
    pub body: Option<Rc<Stmt>>,
    pub konst: bool,
    pub is_static: bool,
    pub constexpr: bool,
    pub stage: Option<String>,
    pub attrs: Vec<Attr>,
    pub ctor_inits: Vec<(String, Vec<Expr>)>,
    pub line: u32,
    /// Explicit template arguments on the declarator: `template<> int f<int>(...)`.
    pub spec_args: Option<Vec<TArg>>,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Member {
    Field(VarDecl, Option<Expr>),
    Method(Rc<FuncDecl>),
    Item(Rc<Item>),
    /// Anonymous struct/union whose fields are injected into the parent.
    Anon(Rc<StructDecl>),
    Access,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StructDecl {
    pub name: String,
    pub union: bool,
    pub bases: Vec<TypeExpr>,
    pub members: Vec<Member>,
    pub attrs: Vec<Attr>,
    pub spec_args: Option<Vec<TArg>>,
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumDecl {
    pub name: String,
    pub scoped: bool,
    pub base: Option<TypeExpr>,
    pub values: Vec<(String, Option<Expr>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TParamKind {
    Type(Option<TypeExpr>),
    Value(TypeExpr, Option<Expr>),
    /// `template<typename> class X` and packs are accepted for parsing only.
    Template,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TParam {
    pub name: String,
    pub kind: TParamKind,
    pub pack: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Namespace(String, Vec<Rc<Item>>),
    UsingNamespace(QName),
    UsingDecl(QName),
    Alias(String, TypeExpr),
    Struct(Rc<StructDecl>),
    Enum(Rc<EnumDecl>),
    Func(Rc<FuncDecl>),
    Var(Rc<VarDecl>),
    Template(Vec<TParam>, Rc<Item>),
    StaticAssert(Expr),
    Empty,
}
