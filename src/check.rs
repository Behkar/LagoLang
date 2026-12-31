use crate::ast::*;
use std::collections::{BTreeSet, HashMap, HashSet};

const MAX_LENGTH: u64 = 8192;
const MAX_BYTES: u64 = 65536;

/// Variables that may have been moved. `None` means unreachable code.
type State = Option<BTreeSet<usize>>;

fn join(a: State, b: State) -> State {
    match (a, b) {
        (Some(mut a), Some(b)) => {
            a.extend(b);
            Some(a)
        }
        (a, None) => a,
        (None, b) => b,
    }
}

/// Forget variables declared at or after `mark`.
fn retain(state: &mut State, mark: usize) {
    if let Some(s) = state {
        s.retain(|id| *id < mark);
    }
}

fn fail<T>(line: usize, msg: impl std::fmt::Display) -> Result<T, String> {
    Err(format!("line {line}: {msg}"))
}

#[derive(Clone)]
struct Var {
    id: usize,
    ty: Type,
    mutable: bool,
    mode: Mode,
}

/// One step of a place such as `a.items[2]`.
#[derive(PartialEq)]
enum Proj {
    Field(String),
    Index(Option<u64>), // `None` if unknown
}

fn may_overlap(a: &[Proj], b: &[Proj]) -> bool {
    a.iter().zip(b).all(|pair| match pair {
        (Proj::Index(Some(x)), Proj::Index(Some(y))) => x == y,
        (Proj::Index(_), Proj::Index(_)) => true,
        (x, y) => x == y,
    })
}

fn root(e: &Expr) -> &str {
    match &e.kind {
        ExprKind::Var(name) => name,
        ExprKind::Field(base, _) | ExprKind::Index(base, _) => root(base),
        _ => "value",
    }
}

/// The value of a constant pattern.
fn literal(e: &Expr) -> Result<i128, String> {
    match &e.kind {
        ExprKind::Int(n) => Ok(*n as i128),
        ExprKind::Char(c) => Ok(*c as i128),
        ExprKind::Unary("-", inner) => match inner.kind {
            ExprKind::Int(n) => Ok(-(n as i128)),
            _ => fail(e.line, "a pattern must be a constant"),
        },
        _ => fail(e.line, "a pattern must be a constant"),
    }
}

struct Loop {
    breaks: State,
    continues: State,
}

struct Checker<'a> {
    program: &'a Program,
    scopes: Vec<HashMap<String, Var>>,
    state: State,
    loops: Vec<Loop>,
    frozen: Vec<usize>, // variables currently lent to a `match`
    ret: Option<Type>,
    next_id: usize,
}

/// Every type name must exist.
fn exists(p: &Program, ty: &Type, line: usize) -> Result<(), String> {
    match ty {
        Type::Array(t, _) | Type::Vec(t) => exists(p, t, line),
        Type::Tuple(ts) => ts.iter().try_for_each(|t| exists(p, t, line)),
        Type::Named(n) if p.find_struct(n).is_none() && p.find_enum(n).is_none() => {
            fail(line, format!("unknown type `{n}`"))
        }
        _ => Ok(()),
    }
}

/// Arrays and values must have a reasonable size.
fn sized(p: &Program, ty: &Type, line: usize) -> Result<(), String> {
    match ty {
        Type::Array(t, n) => {
            if *n == 0 || *n > MAX_LENGTH {
                return fail(line, format!("array length must be 1 to {MAX_LENGTH}"));
            }
            sized(p, t, line)?;
        }
        Type::Vec(t) => sized(p, t, line)?,
        Type::Tuple(ts) => ts.iter().try_for_each(|t| sized(p, t, line))?,
        _ => {}
    }
    if p.size(ty) > MAX_BYTES {
        return fail(line, format!("`{ty}` is too large"));
    }
    Ok(())
}

/// Reject types that contain themselves directly. `Vec` breaks the cycle.
fn finite(p: &Program, name: &str, seen: &mut Vec<String>) -> Result<(), String> {
    let (line, mut members): (usize, Vec<&Type>) = if let Some(s) = p.find_struct(name) {
        (s.line, s.fields.iter().map(|f| &f.1).collect())
    } else {
        let e = p.find_enum(name).expect("known type");
        (e.line, e.variants.iter().flat_map(|v| &v.1).collect())
    };
    if seen.iter().any(|s| s == name) {
        return fail(line, format!("type `{name}` contains itself"));
    }
    seen.push(name.to_string());
    while let Some(t) = members.pop() {
        match t {
            Type::Array(element, _) => members.push(element),
            Type::Tuple(ts) => members.extend(ts),
            Type::Named(n) => finite(p, n, seen)?,
            _ => {}
        }
    }
    seen.pop();
    Ok(())
}

fn declarations(p: &Program) -> Result<(), String> {
    let mut types = HashSet::new();
    let structs = p.structs.iter().map(|s| (&s.name, s.line));
    for (name, line) in structs.chain(p.enums.iter().map(|e| (&e.name, e.line))) {
        if name == "String" || name == "Vec" || !types.insert(name) {
            return fail(line, format!("type `{name}` is already defined"));
        }
    }
    for s in &p.structs {
        let mut fields = HashSet::new();
        for (f, t) in &s.fields {
            if !fields.insert(f) {
                return fail(s.line, format!("field `{f}` is defined twice"));
            }
            exists(p, t, s.line)?;
        }
    }
    for e in &p.enums {
        if e.variants.is_empty() {
            return fail(e.line, "an enum needs at least one variant");
        }
        let mut variants = HashSet::new();
        for (v, payload) in &e.variants {
            if !variants.insert(v) {
                return fail(e.line, format!("variant `{v}` is defined twice"));
            }
            for t in payload {
                exists(p, t, e.line)?;
            }
        }
    }
    for name in &types {
        finite(p, name, &mut Vec::new())?;
    }
    for s in &p.structs {
        for (_, t) in &s.fields {
            sized(p, t, s.line)?;
        }
        sized(p, &Type::Named(s.name.clone()), s.line)?;
    }
    for e in &p.enums {
        for t in e.variants.iter().flat_map(|v| &v.1) {
            sized(p, t, e.line)?;
        }
        sized(p, &Type::Named(e.name.clone()), e.line)?;
    }
    Ok(())
}

pub fn check(program: &Program) -> Result<(), String> {
    declarations(program)?;

    let mut names = HashSet::new();
    for f in &program.funcs {
        if f.name == "print" || f.name == "len" || !names.insert(&f.name) {
            return fail(f.line, format!("function `{}` is already defined", f.name));
        }
        for t in f.params.iter().map(|p| &p.2).chain(f.ret.iter()) {
            exists(program, t, f.line)?;
            sized(program, t, f.line)?;
        }
    }
    match program.funcs.iter().find(|f| f.name == "main") {
        Some(m) if m.params.is_empty() && m.ret.is_none() => {}
        _ => return Err("a `fc main()` with no parameters or result is required".into()),
    }

    for f in &program.funcs {
        let mut c = Checker {
            program,
            scopes: vec![HashMap::new()],
            state: Some(BTreeSet::new()),
            loops: Vec::new(),
            frozen: Vec::new(),
            ret: f.ret.clone(),
            next_id: 0,
        };
        for (name, mode, ty) in &f.params {
            if c.scopes[0].contains_key(name) {
                return fail(f.line, format!("parameter `{name}` is repeated"));
            }
            c.declare(name, ty.clone(), false, *mode);
        }
        c.block(&f.body)?;
        if f.ret.is_some() && c.state.is_some() {
            return fail(f.line, format!("`{}` does not return on every path", f.name));
        }
    }
    Ok(())
}

impl<'a> Checker<'a> {
    fn declare(&mut self, name: &str, ty: Type, mutable: bool, mode: Mode) {
        let var = Var { id: self.next_id, ty, mutable, mode };
        self.next_id += 1;
        self.scopes.last_mut().unwrap().insert(name.to_string(), var);
    }

    fn lookup(&self, name: &str, line: usize) -> Result<Var, String> {
        match self.scopes.iter().rev().find_map(|s| s.get(name)) {
            Some(v) => Ok(v.clone()),
            None => fail(line, format!("unknown variable `{name}`")),
        }
    }

    fn member(&self, ty: &Type, field: &str, line: usize) -> Result<Type, String> {
        match self.program.field(ty, field) {
            Some((_, t)) => Ok(t),
            None => fail(line, format!("`{ty}` has no field `{field}`")),
        }
    }

    /// Check `[index]` applied to `ty`. Returns the element type and constant index.
    fn element(&mut self, ty: &Type, index: &Expr) -> Result<(Type, Option<u64>), String> {
        let (element, length) = match ty {
            Type::Array(t, n) => (t, Some(*n)),
            Type::Vec(t) => (t, None),
            _ => return fail(index.line, format!("cannot index `{ty}`")),
        };
        let before = self.state.clone();
        let found = self.expr(index, None)?;
        if !found.is_int() {
            return fail(index.line, "an index must be an integer");
        }
        if index.mutates() || self.state != before {
            return fail(index.line, "an index cannot move or modify a value");
        }
        let constant = match (&index.kind, length) {
            (ExprKind::Int(i), Some(n)) if *i >= n => {
                return fail(index.line, "index is out of bounds");
            }
            (ExprKind::Int(i), Some(_)) => Some(*i),
            _ => None,
        };
        Ok(((**element).clone(), constant))
    }

    /// The type of a place, without checking anything. Used as a hint.
    fn peek(&self, e: &Expr) -> Option<Type> {
        match &e.kind {
            ExprKind::Var(name) => self.lookup(name, e.line).ok().map(|v| v.ty),
            ExprKind::Field(base, f) => Some(self.program.field(&self.peek(base)?, f)?.1),
            ExprKind::Index(base, _) => match self.peek(base)? {
                Type::Array(t, _) | Type::Vec(t) => Some(*t),
                _ => None,
            },
            _ => None,
        }
    }

    fn walk(&mut self, e: &Expr) -> Result<(Var, Type, Vec<Proj>), String> {
        let found = match &e.kind {
            ExprKind::Var(name) => {
                let var = self.lookup(name, e.line)?;
                let ty = var.ty.clone();
                (var, ty, Vec::new())
            }
            ExprKind::Field(base, field) => {
                let (var, ty, mut path) = self.walk(base)?;
                let ty = self.member(&ty, field, e.line)?;
                path.push(Proj::Field(field.clone()));
                (var, ty, path)
            }
            ExprKind::Index(base, index) => {
                let (var, ty, mut path) = self.walk(base)?;
                let (ty, constant) = self.element(&ty, index)?;
                path.push(Proj::Index(constant));
                (var, ty, path)
            }
            _ => return fail(e.line, "expected a variable, field or element"),
        };
        let _ = e.ty.set(found.1.clone());
        Ok(found)
    }

    /// Resolve a place and make sure its variable has not been moved.
    fn place(&mut self, e: &Expr) -> Result<(Var, Type, Vec<Proj>), String> {
        let found = self.walk(e)?;
        if self.state.as_ref().is_some_and(|m| m.contains(&found.0.id)) {
            return fail(e.line, format!("`{}` was moved and cannot be used", root(e)));
        }
        Ok(found)
    }

    /// Check an expression that is only read, never moved.
    fn inspect(&mut self, e: &Expr, want: Option<&Type>) -> Result<Type, String> {
        if e.is_place() {
            Ok(self.place(e)?.1)
        } else {
            self.expr(e, want)
        }
    }

    fn writable(&self, e: &Expr) -> Result<(), String> {
        let name = root(e);
        let var = self.lookup(name, e.line)?;
        if self.frozen.contains(&var.id) {
            return fail(e.line, format!("`{name}` cannot change while it is being matched"));
        }
        if var.mutable || var.mode == Mode::Inout {
            Ok(())
        } else {
            fail(e.line, format!("`{name}` is not mutable; use `let mut` or `inout`"))
        }
    }

    fn require(&mut self, e: &Expr, want: &Type) -> Result<(), String> {
        let found = self.expr(e, Some(want))?;
        if found == *want {
            Ok(())
        } else {
            fail(e.line, format!("expected `{want}`, found `{found}`"))
        }
    }

    /// Two operands that must have the same type. Neither is moved.
    fn pair(&mut self, a: &Expr, b: &Expr, hint: Option<&Type>) -> Result<Type, String> {
        // Let the non-literal side decide the type.
        let (first, second) = if a.is_literal() && !b.is_literal() { (b, a) } else { (a, b) };
        let ty = self.inspect(first, hint)?;
        let other = self.inspect(second, Some(&ty))?;
        if other != ty {
            return fail(a.line, format!("mismatched types `{ty}` and `{other}`"));
        }
        Ok(ty)
    }

    fn arithmetic(&self, op: &str, ty: &Type, line: usize) -> Result<(), String> {
        let ok = match op {
            "+" | "-" | "*" | "/" => ty.is_number(),
            _ => ty.is_int(),
        };
        if ok { Ok(()) } else { fail(line, format!("`{op}` cannot be used on `{ty}`")) }
    }

    fn integer(&self, n: u64, negative: bool, want: Option<&Type>, line: usize) -> Result<Type, String> {
        let ty = want.filter(|t| t.is_int()).cloned().unwrap_or(Type::I64);
        let (bits, signed) = ty.int_info().expect("integer");
        let max = match (signed, negative) {
            (true, false) => u64::MAX >> (65 - bits),
            (true, true) => 1u64 << (bits - 1),
            (false, false) => u64::MAX >> (64 - bits),
            (false, true) => return fail(line, format!("`{ty}` cannot be negative")),
        };
        if n > max {
            return fail(line, format!("number does not fit in `{ty}`"));
        }
        Ok(ty)
    }

    fn length(&self, ty: &Type, line: usize) -> Result<Type, String> {
        match ty {
            Type::Array(..) | Type::Str | Type::String | Type::Vec(_) => Ok(Type::Size(false)),
            _ => fail(line, format!("`{ty}` has no length")),
        }
    }

    /// Check an expression used by value. `want` guides literal types.
    fn expr(&mut self, e: &Expr, want: Option<&Type>) -> Result<Type, String> {
        let line = e.line;
        let program = self.program;
        let ty = match &e.kind {
            ExprKind::Int(n) => self.integer(*n, false, want, line)?,
            ExprKind::Float(_) => match want {
                Some(Type::Float(bits)) => Type::Float(*bits),
                _ => Type::Float(64),
            },
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Char(_) => Type::Char,
            ExprKind::Str(_) => Type::Str,
            ExprKind::Var(name) => {
                let (var, ty, _) = self.place(e)?;
                if !ty.is_copy() {
                    if var.mode != Mode::Value {
                        return fail(line, format!("cannot move out of borrowed `{name}`"));
                    }
                    if self.frozen.contains(&var.id) {
                        return fail(line, format!("cannot move `{name}` while it is matched"));
                    }
                    if let Some(m) = &mut self.state {
                        m.insert(var.id);
                    }
                }
                ty
            }
            ExprKind::Field(..) | ExprKind::Index(..) if e.is_place() => {
                let ty = self.place(e)?.1;
                if !ty.is_copy() {
                    return fail(line, "cannot move out of a field or element; try `.clone()`");
                }
                ty
            }
            // A field or element of a temporary value.
            ExprKind::Field(base, field) => {
                let base = self.expr(base, None)?;
                let ty = self.member(&base, field, line)?;
                if !ty.is_copy() {
                    return fail(line, "store the temporary in a variable first");
                }
                ty
            }
            ExprKind::Index(base, index) => {
                let base = self.expr(base, None)?;
                let ty = self.element(&base, index)?.0;
                if !ty.is_copy() {
                    return fail(line, "store the temporary in a variable first");
                }
                ty
            }
            ExprKind::Unary("!", inner) => {
                let ty = self.expr(inner, want)?;
                if ty != Type::Bool && !ty.is_int() {
                    return fail(line, format!("`!` cannot be used on `{ty}`"));
                }
                ty
            }
            ExprKind::Unary(_, inner) => {
                if let ExprKind::Int(n) = inner.kind {
                    let ty = self.integer(n, true, want, line)?;
                    let _ = inner.ty.set(ty.clone());
                    ty
                } else {
                    let ty = self.expr(inner, want)?;
                    if !ty.is_signed() && !matches!(ty, Type::Float(_)) {
                        return fail(line, format!("cannot negate `{ty}`"));
                    }
                    ty
                }
            }
            ExprKind::Binary(op, a, b) => match *op {
                "&&" | "||" => {
                    self.require(a, &Type::Bool)?;
                    let skipped = self.state.clone();
                    self.require(b, &Type::Bool)?;
                    self.state = join(skipped, self.state.take());
                    Type::Bool
                }
                "==" | "!=" => {
                    let before = self.state.clone();
                    let ty = self.pair(a, b, None)?;
                    if ty.is_aggregate() || matches!(ty, Type::Vec(_)) {
                        return fail(line, format!("`{ty}` values cannot be compared"));
                    }
                    if !ty.is_copy() && (a.mutates() || b.mutates() || self.state != before) {
                        return fail(line, "this comparison cannot move or modify a value");
                    }
                    Type::Bool
                }
                "<" | "<=" | ">" | ">=" => {
                    let ty = self.pair(a, b, None)?;
                    if !ty.is_number() && ty != Type::Char {
                        return fail(line, format!("`{ty}` values cannot be ordered"));
                    }
                    Type::Bool
                }
                _ => {
                    let ty = self.pair(a, b, want)?;
                    self.arithmetic(op, &ty, line)?;
                    ty
                }
            },
            ExprKind::Cast(inner, to) => {
                let from = self.expr(inner, None)?;
                let allowed = (from.is_number() && to.is_number())
                    || (matches!(from, Type::Bool | Type::Char) && to.is_int())
                    || (from == Type::Int(8, false) && *to == Type::Char)
                    || (from == *to && from.is_copy());
                if !allowed {
                    return fail(line, format!("cannot convert `{from}` to `{to}`"));
                }
                to.clone()
            }
            ExprKind::Call(name, args) => match self.call(name, args, line)? {
                Some(t) => t,
                None => return fail(line, format!("`{name}` returns no value")),
            },
            ExprKind::Method(base, name, args) => match self.method(base, name, args, line)? {
                Some(t) => t,
                None => return fail(line, format!("`{name}` returns no value")),
            },
            ExprKind::Struct(name, fields) => {
                let Some(s) = program.find_struct(name) else {
                    return fail(line, format!("unknown struct `{name}`"));
                };
                let mut seen = HashSet::new();
                for (field, value) in fields {
                    let ty = self.member(&Type::Named(name.clone()), field, line)?;
                    if !seen.insert(field) {
                        return fail(line, format!("field `{field}` is set twice"));
                    }
                    self.require(value, &ty)?;
                }
                if seen.len() != s.fields.len() {
                    return fail(line, format!("missing fields in `{name}`"));
                }
                Type::Named(name.clone())
            }
            ExprKind::Variant(name, variant, args) if name == "String" => {
                match (variant.as_str(), args.len()) {
                    ("new", 0) => {}
                    ("from", 1) => self.require(&args[0], &Type::Str)?,
                    _ => return fail(line, "use `String::new()` or `String::from(str)`"),
                }
                Type::String
            }
            ExprKind::Variant(name, variant, args) if name == "Vec" => match want {
                Some(t @ Type::Vec(_)) if variant == "new" && args.is_empty() => t.clone(),
                _ => return fail(line, "write `let v: Vec<T> = Vec::new();`"),
            },
            ExprKind::Variant(name, variant, args) => {
                let Some((_, payload)) = program.variant(name, variant) else {
                    return fail(line, format!("unknown variant `{name}::{variant}`"));
                };
                if args.len() != payload.len() {
                    return fail(line, format!("`{variant}` expects {} values", payload.len()));
                }
                for (arg, ty) in args.iter().zip(payload) {
                    self.require(arg, ty)?;
                }
                Type::Named(name.clone())
            }
            ExprKind::Tuple(items) => {
                let mut types = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    let hint = match want {
                        Some(Type::Tuple(ts)) => ts.get(i),
                        _ => None,
                    };
                    types.push(self.expr(item, hint)?);
                }
                let ty = Type::Tuple(types);
                sized(program, &ty, line)?;
                ty
            }
            ExprKind::Array(items) => {
                let hint = match want {
                    Some(Type::Array(t, _)) => Some((**t).clone()),
                    _ => None,
                };
                let first = self.expr(&items[0], hint.as_ref())?;
                for item in &items[1..] {
                    self.require(item, &first)?;
                }
                let ty = Type::Array(Box::new(first), items.len() as u64);
                sized(program, &ty, line)?;
                ty
            }
            ExprKind::Repeat(value, n) => {
                let hint = match want {
                    Some(Type::Array(t, _)) => Some((**t).clone()),
                    _ => None,
                };
                let element = self.expr(value, hint.as_ref())?;
                if !element.is_copy() {
                    return fail(line, format!("`{element}` cannot be repeated"));
                }
                let ty = Type::Array(Box::new(element), *n);
                sized(program, &ty, line)?;
                ty
            }
        };
        let _ = e.ty.set(ty.clone());
        Ok(ty)
    }

    fn method(
        &mut self,
        receiver: &Expr,
        name: &str,
        args: &[Expr],
        line: usize,
    ) -> Result<Option<Type>, String> {
        let count = if matches!(name, "push" | "push_str") { 1 } else { 0 };
        if args.len() != count {
            return fail(line, format!("`{name}` expects {count} arguments"));
        }
        if name == "len" {
            let ty = self.inspect(receiver, None)?;
            return Ok(Some(self.length(&ty, line)?));
        }
        if name == "clone" {
            let ty = self.inspect(receiver, None)?;
            return match &ty {
                Type::String => Ok(Some(ty.clone())),
                Type::Vec(t) if !self.program.needs_drop(t) => Ok(Some(ty.clone())),
                _ => fail(line, format!("`{ty}` cannot be cloned")),
            };
        }

        if !receiver.is_place() {
            return fail(line, format!("`{name}` needs a variable, field or element"));
        }
        let Some(kind) = self.peek(receiver) else {
            self.place(receiver)?; // reports the underlying error
            return fail(line, "invalid receiver");
        };
        // Arguments are evaluated before the receiver is accessed.
        let result = match (name, &kind) {
            ("push", Type::Vec(t)) => {
                self.require(&args[0], t)?;
                None
            }
            ("push", Type::String) => {
                self.require(&args[0], &Type::Char)?;
                None
            }
            ("push_str", Type::String) => {
                if args[0].is_place() && root(&args[0]) == root(receiver) {
                    return fail(line, "cannot append a value to itself; use `.clone()`");
                }
                let ty = self.inspect(&args[0], None)?;
                if ty != Type::Str && ty != Type::String {
                    return fail(line, "`push_str` needs a `str` or `String`");
                }
                None
            }
            ("pop", Type::Vec(t)) => Some((**t).clone()),
            _ => return fail(line, format!("`{kind}` has no method `{name}`")),
        };
        self.place(receiver)?;
        self.writable(receiver)?;
        Ok(result)
    }

    fn call(&mut self, name: &str, args: &[(Mode, Expr)], line: usize) -> Result<Option<Type>, String> {
        if name == "print" || name == "len" {
            let [(Mode::Value, value)] = args else {
                return fail(line, format!("`{name}` takes one plain argument"));
            };
            let ty = self.inspect(value, None)?;
            if name == "len" {
                return Ok(Some(self.length(&ty, line)?));
            }
            if ty.is_aggregate() || matches!(ty, Type::Vec(_)) {
                return fail(line, format!("`print` cannot print `{ty}`"));
            }
            return Ok(None);
        }

        let program = self.program;
        let Some(f) = program.funcs.iter().find(|f| f.name == name) else {
            return fail(line, format!("unknown function `{name}`"));
        };
        if f.params.len() != args.len() {
            return fail(line, format!("`{name}` expects {} arguments", f.params.len()));
        }

        // First evaluate the arguments that are not borrowed places.
        for ((mode, arg), (param, want_mode, ty)) in args.iter().zip(&f.params) {
            if mode != want_mode {
                return fail(line, format!("argument `{param}` must be passed as {want_mode:?}"));
            }
            if *mode == Mode::Inout && !arg.is_place() {
                return fail(line, "`inout` needs a variable, field or element");
            }
            if *mode == Mode::Value || !arg.is_place() {
                self.require(arg, ty)?;
            }
        }

        // Then start the accesses and enforce exclusivity.
        let mut active: Vec<(usize, Vec<Proj>, Mode)> = Vec::new();
        for ((mode, arg), (_, _, ty)) in args.iter().zip(&f.params) {
            if *mode == Mode::Value || !arg.is_place() {
                continue;
            }
            let (var, found, path) = self.place(arg)?;
            if found != *ty {
                return fail(line, format!("expected `{ty}`, found `{found}`"));
            }
            if *mode == Mode::Inout {
                self.writable(arg)?;
            }
            let conflict = active.iter().any(|(id, other, other_mode)| {
                *id == var.id
                    && may_overlap(&path, other)
                    && (*mode == Mode::Inout || *other_mode == Mode::Inout)
            });
            if conflict {
                return fail(line, format!("conflicting access to `{}`", root(arg)));
            }
            active.push((var.id, path, *mode));
        }
        Ok(f.ret.clone())
    }

    fn block(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        let mark = self.next_id;
        self.scopes.push(HashMap::new());
        for s in stmts {
            self.statement(s)?;
        }
        self.scopes.pop();
        retain(&mut self.state, mark);
        Ok(())
    }

    /// Check a loop. `cond` is `None` for `for` loops.
    fn repeat(&mut self, cond: Option<&Expr>, body: &[Stmt]) -> Result<(), String> {
        let mark = self.next_id;
        let mut entry = self.state.clone();
        // Repeat until the set of moved variables stops growing.
        loop {
            self.state = entry.clone();
            if let Some(c) = cond {
                self.require(c, &Type::Bool)?;
            }
            let after_cond = self.state.clone();
            self.loops.push(Loop { breaks: None, continues: None });
            self.block(body)?;
            let l = self.loops.pop().unwrap();
            let mut back = join(self.state.take(), l.continues);
            retain(&mut back, mark);
            let next = join(entry.clone(), back);
            if next == entry {
                let forever = matches!(cond, Some(Expr { kind: ExprKind::Bool(true), .. }));
                let exit = if forever { None } else { after_cond };
                self.state = join(exit, l.breaks);
                retain(&mut self.state, mark);
                return Ok(());
            }
            entry = next;
        }
    }

    fn matching(&mut self, value: &Expr, arms: &[Arm], line: usize) -> Result<(), String> {
        let program = self.program;
        let ty = self.inspect(value, None)?;
        let enumeration = match &ty {
            Type::Named(n) => program.find_enum(n),
            _ => None,
        };
        if enumeration.is_none() && !ty.is_int() && ty != Type::Char {
            return fail(line, format!("cannot `match` on `{ty}`"));
        }

        let before = self.state.clone();
        let mut after = None;
        let mut covered = HashSet::new();
        let mut ranges: Vec<(i128, i128)> = Vec::new();
        let mut wildcard = false;
        for arm in arms {
            if wildcard {
                return fail(arm.line, "no arm may follow `_`");
            }
            self.state = before.clone();
            let mark = self.next_id;
            let frozen = self.frozen.len();
            self.scopes.push(HashMap::new());
            match &arm.pattern {
                Pattern::Wild => wildcard = true,
                Pattern::Values(values) => {
                    if enumeration.is_some() {
                        return fail(arm.line, format!("expected a variant of `{ty}`"));
                    }
                    for (low, high) in values {
                        let start = literal(low)?;
                        self.require(low, &ty)?;
                        let end = match high {
                            Some(h) => {
                                let end = literal(h)?;
                                self.require(h, &ty)?;
                                end
                            }
                            None => start + 1,
                        };
                        if start >= end {
                            return fail(arm.line, "this range is empty");
                        }
                        if ranges.iter().any(|r| start < r.1 && r.0 < end) {
                            return fail(arm.line, "this value is already matched");
                        }
                        ranges.push((start, end));
                    }
                }
                Pattern::Variant(name, variant, bindings) => {
                    let types = match program.variant(name, variant) {
                        Some((_, types)) if enumeration.is_some_and(|e| e.name == *name) => types,
                        _ => return fail(arm.line, format!("`{variant}` is not in `{ty}`")),
                    };
                    if !covered.insert(variant) {
                        return fail(arm.line, format!("`{variant}` is matched twice"));
                    }
                    if types.len() != bindings.len() {
                        return fail(arm.line, format!("`{variant}` holds {} values", types.len()));
                    }
                    // Non-copy bindings borrow from the matched value.
                    if value.is_place() && types.iter().any(|t| !t.is_copy()) {
                        let id = self.lookup(root(value), arm.line)?.id;
                        self.frozen.push(id);
                    }
                    let mut names = HashSet::new();
                    for (binding, t) in bindings.iter().zip(types) {
                        if binding != "_" && !names.insert(binding) {
                            return fail(arm.line, format!("`{binding}` is bound twice"));
                        }
                        let mode = if t.is_copy() { Mode::Value } else { Mode::Borrow };
                        self.declare(binding, t.clone(), false, mode);
                    }
                }
            }
            self.block(&arm.body)?;
            self.scopes.pop();
            self.frozen.truncate(frozen);
            retain(&mut self.state, mark);
            after = join(after, self.state.take());
        }
        let complete = enumeration.is_some_and(|e| covered.len() == e.variants.len());
        if !wildcard && !complete {
            return fail(line, format!("`match` does not cover every `{ty}`"));
        }
        self.state = after;
        Ok(())
    }

    fn statement(&mut self, s: &Stmt) -> Result<(), String> {
        let line = s.line;
        match &s.kind {
            StmtKind::Let(name, mutable, ty, value) => {
                if let Some(t) = ty {
                    exists(self.program, t, line)?;
                    sized(self.program, t, line)?;
                    self.require(value, t)?;
                } else {
                    self.expr(value, None)?;
                }
                self.declare(name, value.ty().clone(), *mutable, Mode::Value);
            }
            StmtKind::LetTuple(names, value) => {
                let ty = self.expr(value, None)?;
                let types = match &ty {
                    Type::Tuple(ts) if ts.len() == names.len() => ts.clone(),
                    _ => return fail(line, format!("`{ty}` does not match this pattern")),
                };
                let mut seen = HashSet::new();
                for ((name, mutable), t) in names.iter().zip(types) {
                    if name != "_" && !seen.insert(name) {
                        return fail(line, format!("`{name}` is bound twice"));
                    }
                    self.declare(name, t, *mutable, Mode::Value);
                }
            }
            StmtKind::Assign(target, op, value) => {
                if !target.is_place() {
                    return fail(line, "cannot assign to this expression");
                }
                match self.peek(target) {
                    Some(want) => self.require(value, &want)?,
                    None => {
                        self.expr(value, None)?;
                    }
                }
                self.writable(target)?;
                // Assigning a whole variable initializes it again.
                if let (None, ExprKind::Var(name)) = (op, &target.kind) {
                    let var = self.lookup(name, line)?;
                    if let Some(m) = &mut self.state {
                        m.remove(&var.id);
                    }
                }
                let ty = self.place(target)?.1;
                if let Some(op) = op {
                    self.arithmetic(op, &ty, line)?;
                }
            }
            StmtKind::Call(e) => {
                let result = match &e.kind {
                    ExprKind::Call(name, args) => self.call(name, args, e.line)?,
                    ExprKind::Method(base, name, args) => {
                        self.method(base, name, args, e.line)?
                    }
                    _ => None,
                };
                if let Some(t) = result {
                    let _ = e.ty.set(t);
                }
            }
            StmtKind::If(cond, then, other) => {
                self.require(cond, &Type::Bool)?;
                let before = self.state.clone();
                self.block(then)?;
                let after_then = std::mem::replace(&mut self.state, before);
                self.block(other)?;
                self.state = join(after_then, self.state.take());
            }
            StmtKind::While(cond, body) => self.repeat(Some(cond), body)?,
            StmtKind::For(name, start, end, body) => {
                let ty = self.pair(start, end, None)?;
                if !ty.is_int() {
                    return fail(line, "a range needs integers");
                }
                self.scopes.push(HashMap::new());
                self.declare(name, ty, false, Mode::Value);
                self.repeat(None, body)?;
                self.scopes.pop();
            }
            StmtKind::Match(value, arms) => self.matching(value, arms, line)?,
            StmtKind::Return(value) => {
                match (value, self.ret.clone()) {
                    (Some(e), Some(want)) => self.require(e, &want)?,
                    (None, None) => {}
                    _ => return fail(line, "wrong return type"),
                }
                self.state = None;
            }
            StmtKind::Break | StmtKind::Continue => {
                let state = self.state.take();
                let Some(l) = self.loops.last_mut() else {
                    return fail(line, "`break` or `continue` outside a loop");
                };
                if matches!(s.kind, StmtKind::Break) {
                    l.breaks = join(l.breaks.take(), state);
                } else {
                    l.continues = join(l.continues.take(), state);
                }
            }
        }
        Ok(())
    }
}
