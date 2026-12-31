use std::cell::OnceCell;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    Int(u8, bool), // bits, signed
    Size(bool),    // isize or usize
    Float(u8),
    Bool,
    Char,
    Str,
    String,
    Vec(Box<Type>),
    Tuple(Vec<Type>),
    Array(Box<Type>, u64),
    Named(String), // struct or enum
}

impl Type {
    pub const I64: Type = Type::Int(64, true);

    pub fn builtin(name: &str) -> Option<Type> {
        Some(match name {
            "i8" => Type::Int(8, true),
            "i16" => Type::Int(16, true),
            "i32" => Type::Int(32, true),
            "i64" => Type::I64,
            "u8" => Type::Int(8, false),
            "u16" => Type::Int(16, false),
            "u32" => Type::Int(32, false),
            "u64" => Type::Int(64, false),
            "isize" => Type::Size(true),
            "usize" => Type::Size(false),
            "f32" => Type::Float(32),
            "f64" => Type::Float(64),
            "bool" => Type::Bool,
            "char" => Type::Char,
            "str" => Type::Str,
            _ => return None,
        })
    }

    /// Bits and signedness of an integer type.
    pub fn int_info(&self) -> Option<(u8, bool)> {
        match self {
            Type::Int(bits, signed) => Some((*bits, *signed)),
            Type::Size(signed) => Some((64, *signed)),
            _ => None,
        }
    }

    pub fn is_int(&self) -> bool {
        self.int_info().is_some()
    }

    pub fn is_signed(&self) -> bool {
        matches!(self.int_info(), Some((_, true)))
    }

    pub fn is_number(&self) -> bool {
        self.is_int() || matches!(self, Type::Float(_))
    }

    /// These live in memory and are handled by address.
    pub fn is_aggregate(&self) -> bool {
        matches!(self, Type::Array(..) | Type::Tuple(_) | Type::Named(_))
    }

    pub fn is_copy(&self) -> bool {
        match self {
            Type::Array(t, _) => t.is_copy(),
            Type::Tuple(ts) => ts.iter().all(Type::is_copy),
            Type::Named(_) | Type::String | Type::Vec(_) => false,
            _ => true,
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Type::Int(bits, signed) => write!(f, "{}{bits}", if *signed { "i" } else { "u" }),
            Type::Size(signed) => write!(f, "{}size", if *signed { "i" } else { "u" }),
            Type::Float(bits) => write!(f, "f{bits}"),
            Type::Bool => write!(f, "bool"),
            Type::Char => write!(f, "char"),
            Type::Str => write!(f, "str"),
            Type::String => write!(f, "String"),
            Type::Vec(t) => write!(f, "Vec<{t}>"),
            Type::Tuple(ts) => {
                let names: Vec<String> = ts.iter().map(Type::to_string).collect();
                write!(f, "({})", names.join(", "))
            }
            Type::Array(t, n) => write!(f, "[{t}; {n}]"),
            Type::Named(n) => write!(f, "{n}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Value,
    Borrow,
    Inout,
}

pub struct Expr {
    pub kind: ExprKind,
    pub line: usize,
    pub ty: OnceCell<Type>, // filled in by the checker
}

impl Expr {
    pub fn new(kind: ExprKind, line: usize) -> Expr {
        Expr { kind, line, ty: OnceCell::new() }
    }

    pub fn ty(&self) -> &Type {
        self.ty.get().expect("checked expression")
    }

    pub fn is_place(&self) -> bool {
        match &self.kind {
            ExprKind::Var(_) => true,
            ExprKind::Field(base, _) | ExprKind::Index(base, _) => base.is_place(),
            _ => false,
        }
    }

    pub fn is_literal(&self) -> bool {
        match &self.kind {
            ExprKind::Int(_) | ExprKind::Float(_) => true,
            ExprKind::Unary("-", inner) => inner.is_literal(),
            _ => false,
        }
    }

    /// Can evaluating this modify a variable?
    pub fn mutates(&self) -> bool {
        match &self.kind {
            ExprKind::Call(_, args) => {
                args.iter().any(|(m, a)| *m == Mode::Inout || a.mutates())
            }
            ExprKind::Method(base, name, args) => {
                matches!(name.as_str(), "push" | "push_str" | "pop")
                    || base.mutates()
                    || args.iter().any(Expr::mutates)
            }
            ExprKind::Field(a, _)
            | ExprKind::Unary(_, a)
            | ExprKind::Cast(a, _)
            | ExprKind::Repeat(a, _) => a.mutates(),
            ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => a.mutates() || b.mutates(),
            ExprKind::Struct(_, fields) => fields.iter().any(|f| f.1.mutates()),
            ExprKind::Variant(_, _, items)
            | ExprKind::Array(items)
            | ExprKind::Tuple(items) => items.iter().any(Expr::mutates),
            _ => false,
        }
    }
}

pub enum ExprKind {
    Int(u64),
    Float(f64),
    Bool(bool),
    Char(char),
    Str(String),
    Var(String),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Unary(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Cast(Box<Expr>, Type),
    Call(String, Vec<(Mode, Expr)>),
    Method(Box<Expr>, String, Vec<Expr>),
    Struct(String, Vec<(String, Expr)>),
    Variant(String, String, Vec<Expr>),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    Repeat(Box<Expr>, u64),
}

pub enum Pattern {
    Wild,
    Variant(String, String, Vec<String>),
    Values(Vec<(Expr, Option<Expr>)>), // value, or range start and end
}

pub struct Arm {
    pub pattern: Pattern,
    pub body: Vec<Stmt>,
    pub line: usize,
}

pub struct Stmt {
    pub kind: StmtKind,
    pub line: usize,
}

pub enum StmtKind {
    Let(String, bool, Option<Type>, Expr),
    LetTuple(Vec<(String, bool)>, Expr),
    Assign(Expr, Option<&'static str>, Expr),
    Call(Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    For(String, Expr, Expr, Vec<Stmt>),
    Match(Expr, Vec<Arm>),
    Return(Option<Expr>),
    Break,
    Continue,
}

pub struct Struct {
    pub name: String,
    pub fields: Vec<(String, Type)>,
    pub line: usize,
}

pub struct Enum {
    pub name: String,
    pub variants: Vec<(String, Vec<Type>)>,
    pub line: usize,
}

pub struct Func {
    pub name: String,
    pub params: Vec<(String, Mode, Type)>,
    pub ret: Option<Type>,
    pub body: Vec<Stmt>,
    pub line: usize,
}

#[derive(Default)]
pub struct Program {
    pub structs: Vec<Struct>,
    pub enums: Vec<Enum>,
    pub funcs: Vec<Func>,
}

impl Program {
    pub fn find_struct(&self, name: &str) -> Option<&Struct> {
        self.structs.iter().find(|s| s.name == name)
    }

    pub fn find_enum(&self, name: &str) -> Option<&Enum> {
        self.enums.iter().find(|e| e.name == name)
    }

    /// Size in bytes. Every scalar takes 8 bytes. An enum is a tag plus payload.
    pub fn size(&self, ty: &Type) -> u64 {
        let sum = |types: &mut dyn Iterator<Item = &Type>| {
            types.fold(0u64, |total, t| total.saturating_add(self.size(t)))
        };
        match ty {
            Type::Array(t, n) => self.size(t).saturating_mul(*n),
            Type::Tuple(ts) => sum(&mut ts.iter()),
            Type::Named(n) => {
                if let Some(s) = self.find_struct(n) {
                    sum(&mut s.fields.iter().map(|f| &f.1))
                } else {
                    let e = self.find_enum(n).expect("checked type");
                    let largest = e.variants.iter().map(|v| sum(&mut v.1.iter())).max();
                    largest.unwrap_or(0).saturating_add(8)
                }
            }
            _ => 8,
        }
    }

    /// Fields of a struct or tuple.
    pub fn members(&self, ty: &Type) -> Vec<(String, Type)> {
        match ty {
            Type::Named(n) => self.find_struct(n).map(|s| s.fields.clone()).unwrap_or_default(),
            Type::Tuple(ts) => {
                ts.iter().enumerate().map(|(i, t)| (i.to_string(), t.clone())).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Offset and type of a field.
    pub fn field(&self, ty: &Type, name: &str) -> Option<(u64, Type)> {
        let mut offset = 0;
        for (field, t) in self.members(ty) {
            if field == name {
                return Some((offset, t));
            }
            offset += self.size(&t);
        }
        None
    }

    /// Does this type own heap memory?
    pub fn needs_drop(&self, ty: &Type) -> bool {
        match ty {
            Type::String | Type::Vec(_) => true,
            Type::Array(t, _) => self.needs_drop(t),
            Type::Named(n) if self.find_enum(n).is_some() => {
                let e = self.find_enum(n).expect("enum");
                e.variants.iter().flat_map(|v| &v.1).any(|t| self.needs_drop(t))
            }
            _ => self.members(ty).iter().any(|m| self.needs_drop(&m.1)),
        }
    }

    /// Tag number and payload types of an enum variant.
    pub fn variant(&self, name: &str, variant: &str) -> Option<(usize, &[Type])> {
        let variants = &self.find_enum(name)?.variants;
        let index = variants.iter().position(|v| v.0 == variant)?;
        Some((index, variants[index].1.as_slice()))
    }
}
