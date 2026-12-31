use crate::ast::*;
use crate::lexer::Tok;

const KEYWORDS: [&str; 22] = [
    "struct", "enum", "fc", "let", "mut", "if", "else", "while", "for", "in",
    "match", "return", "break", "continue", "true", "false", "borrow", "inout", "as", "mod",
    "loop", "until",
];

const LEVELS: [&[&str]; 9] = [
    &["||"],
    &["&&"],
    &["==", "!=", "<", "<=", ">", ">="],
    &["|"],
    &["^"],
    &["&"],
    &["<<", ">>"],
    &["+", "-"],
    &["*", "/", "%"],
];

struct Parser {
    toks: Vec<(Tok, usize)>,
    pos: usize,
    no_struct: bool, // true in `if`, `while`, `for` and `match` headers
}

pub fn parse(toks: Vec<(Tok, usize)>) -> Result<Program, String> {
    let mut p = Parser { toks, pos: 0, no_struct: false };
    let mut program = Program::default();
    while *p.peek() != Tok::Eof {
        if p.eat_word("struct") {
            program.structs.push(p.structure()?);
        } else if p.eat_word("enum") {
            program.enums.push(p.enumeration()?);
        } else if p.eat_word("fc") {
            program.funcs.push(p.function()?);
        } else {
            return p.error("expected `fc`, `struct` or `enum`");
        }
    }
    Ok(program)
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].0
    }

    fn line(&self) -> usize {
        self.toks[self.pos].1
    }

    fn error<T>(&self, msg: &str) -> Result<T, String> {
        Err(format!("line {}: {msg}, found {:?}", self.line(), self.peek()))
    }

    fn eat(&mut self, sym: &str) -> bool {
        let found = matches!(self.peek(), Tok::Sym(s) if *s == sym);
        if found {
            self.pos += 1;
        }
        found
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let found = matches!(self.peek(), Tok::Ident(s) if s == word);
        if found {
            self.pos += 1;
        }
        found
    }

    fn expect(&mut self, sym: &str) -> Result<(), String> {
        if self.eat(sym) { Ok(()) } else { self.error(&format!("expected `{sym}`")) }
    }

    /// `>` closing a type; `>>` counts as two of them.
    fn close_angle(&mut self) -> Result<(), String> {
        if matches!(self.peek(), Tok::Sym(">>")) {
            self.toks[self.pos].0 = Tok::Sym(">");
            return Ok(());
        }
        self.expect(">")
    }

    fn ident(&mut self) -> Result<String, String> {
        match self.peek().clone() {
            Tok::Ident(s) if !KEYWORDS.contains(&s.as_str()) && Type::builtin(&s).is_none() => {
                self.pos += 1;
                Ok(s)
            }
            _ => self.error("expected a name"),
        }
    }

    fn count(&mut self) -> Result<u64, String> {
        let Tok::Int(n) = *self.peek() else {
            return self.error("expected an array length");
        };
        self.pos += 1;
        Ok(n)
    }

    fn ty(&mut self) -> Result<Type, String> {
        if self.eat("(") {
            let items = self.list(")", Self::ty)?;
            if items.len() < 2 {
                return self.error("a tuple needs at least two types");
            }
            return Ok(Type::Tuple(items));
        }
        if self.eat("[") {
            let element = self.ty()?;
            self.expect(";")?;
            let n = self.count()?;
            self.expect("]")?;
            return Ok(Type::Array(Box::new(element), n));
        }
        if self.eat_word("Vec") {
            self.expect("<")?;
            let element = self.ty()?;
            self.close_angle()?;
            return Ok(Type::Vec(Box::new(element)));
        }
        if self.eat_word("String") {
            return Ok(Type::String);
        }
        if let Tok::Ident(s) = self.peek() {
            if let Some(t) = Type::builtin(s) {
                self.pos += 1;
                return Ok(t);
            }
        }
        Ok(Type::Named(self.ident()?))
    }

    fn mode(&mut self) -> Mode {
        if self.eat_word("borrow") {
            Mode::Borrow
        } else if self.eat_word("inout") {
            Mode::Inout
        } else {
            Mode::Value
        }
    }

    /// Comma-separated items up to `close`; a trailing comma is allowed.
    fn list<T>(
        &mut self,
        close: &str,
        mut item: impl FnMut(&mut Self) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        let mut items = Vec::new();
        while !self.eat(close) {
            items.push(item(self)?);
            if !self.eat(",") {
                self.expect(close)?;
                break;
            }
        }
        Ok(items)
    }

    fn structure(&mut self) -> Result<Struct, String> {
        let line = self.line();
        let name = self.ident()?;
        self.expect("{")?;
        let fields = self.list("}", |p| {
            let name = p.ident()?;
            p.expect(":")?;
            Ok((name, p.ty()?))
        })?;
        Ok(Struct { name, fields, line })
    }

    fn enumeration(&mut self) -> Result<Enum, String> {
        let line = self.line();
        let name = self.ident()?;
        self.expect("{")?;
        let variants = self.list("}", |p| {
            let name = p.ident()?;
            let payload = if p.eat("(") { p.list(")", Self::ty)? } else { Vec::new() };
            Ok((name, payload))
        })?;
        Ok(Enum { name, variants, line })
    }

    fn function(&mut self) -> Result<Func, String> {
        let line = self.line();
        let name = self.ident()?;
        self.expect("(")?;
        let params = self.list(")", |p| {
            let mode = p.mode();
            let name = p.ident()?;
            p.expect(":")?;
            Ok((name, mode, p.ty()?))
        })?;
        let ret = if self.eat("->") { Some(self.ty()?) } else { None };
        let body = self.block()?;
        Ok(Func { name, params, ret, body, line })
    }

    fn block(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect("{")?;
        let mut stmts = Vec::new();
        while !self.eat("}") {
            stmts.push(self.statement()?);
        }
        Ok(stmts)
    }

    /// Parse an expression with struct literals allowed or forbidden.
    fn with_structs(&mut self, allowed: bool) -> Result<Expr, String> {
        let old = std::mem::replace(&mut self.no_struct, !allowed);
        let e = self.expr(0);
        self.no_struct = old;
        e
    }

    fn statement(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        let kind = if self.eat_word("if") {
            return self.if_rest(line);
        } else if self.eat_word("while") {
            let cond = self.with_structs(false)?;
            return Ok(Stmt { kind: StmtKind::While(cond, self.block()?), line });
        } else if self.eat_word("loop") {                       // new
            let cond = Expr::new(ExprKind::Bool(true), line);   // new
            return Ok(Stmt { kind: StmtKind::While(cond, self.block()?), line }); // new
            
          //add until feature:  
                    } else if self.eat_word("until") {
            let cond = self.with_structs(false)?;
            let negated = Expr::new(ExprKind::Unary("!", Box::new(cond)), line);
            return Ok(Stmt { kind: StmtKind::While(negated, self.block()?), line });
            
        } else if self.eat_word("for") {
            let name = self.ident()?;
            if !self.eat_word("in") {
                return self.error("expected `in`");
            }
            let start = self.with_structs(false)?;
            self.expect("..")?;
            let end = self.with_structs(false)?;
            let body = self.block()?;
            return Ok(Stmt { kind: StmtKind::For(name, start, end, body), line });
        } else if self.eat_word("match") {
            return self.match_rest(line);
        } else if self.eat_word("let") {
            if self.eat("(") {
                let names = self.list(")", |p| {
                    let mutable = p.eat_word("mut");
                    Ok((p.ident()?, mutable))
                })?;
                self.expect("=")?;
                StmtKind::LetTuple(names, self.expr(0)?)
            } else {
                let mutable = self.eat_word("mut");
                let name = self.ident()?;
                let ty = if self.eat(":") { Some(self.ty()?) } else { None };
                self.expect("=")?;
                StmtKind::Let(name, mutable, ty, self.expr(0)?)
            }
        } else if self.eat_word("return") {
            if matches!(self.peek(), Tok::Sym(";")) {
                StmtKind::Return(None)
            } else {
                StmtKind::Return(Some(self.expr(0)?))
            }
        } else if self.eat_word("break") {
            StmtKind::Break
        } else if self.eat_word("continue") {
            StmtKind::Continue
        } else {
            let target = self.expr(0)?;
            let op = ["+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>"]
                .into_iter()
                .find(|op| self.eat(&format!("{op}=")));
            if op.is_some() || self.eat("=") {
                StmtKind::Assign(target, op, self.expr(0)?)
            } else if matches!(target.kind, ExprKind::Call(..) | ExprKind::Method(..)) {
                StmtKind::Call(target)
            } else {
                return self.error("expected an assignment or a call");
            }
        };
        self.expect(";")?;
        Ok(Stmt { kind, line })
    }

    fn if_rest(&mut self, line: usize) -> Result<Stmt, String> {
        let cond = self.with_structs(false)?;
        let then = self.block()?;
        let mut other = Vec::new();
        if self.eat_word("else") {
            let else_line = self.line();
            if self.eat_word("if") {
                other.push(self.if_rest(else_line)?);
            } else {
                other = self.block()?;
            }
        }
        Ok(Stmt { kind: StmtKind::If(cond, then, other), line })
    }

    fn match_rest(&mut self, line: usize) -> Result<Stmt, String> {
        let value = self.with_structs(false)?;
        self.expect("{")?;
        let mut arms = Vec::new();
        while !self.eat("}") {
            let line = self.line();
            let pattern = if self.eat_word("_") {
                Pattern::Wild
            } else if matches!(self.peek(), Tok::Int(_) | Tok::Char(_) | Tok::Sym("-")) {
                let mut values = Vec::new();
                loop {
                    let low = self.unary()?;
                    let high = if self.eat("..") { Some(self.unary()?) } else { None };
                    values.push((low, high));
                    if !self.eat("|") {
                        break;
                    }
                }
                Pattern::Values(values)
            } else {
                let name = self.ident()?;
                self.expect("::")?;
                let variant = self.ident()?;
                let bindings =
                    if self.eat("(") { self.list(")", Self::ident)? } else { Vec::new() };
                Pattern::Variant(name, variant, bindings)
            };
            self.expect("=>")?;
            let body = self.block()?;
            self.eat(",");
            arms.push(Arm { pattern, body, line });
        }
        Ok(Stmt { kind: StmtKind::Match(value, arms), line })
    }

    fn operator(&mut self, level: usize) -> Option<&'static str> {
        match *self.peek() {
            Tok::Sym(s) if LEVELS[level].contains(&s) => {
                self.pos += 1;
                Some(s)
            }
            _ => None,
        }
    }

    fn expr(&mut self, level: usize) -> Result<Expr, String> {
        if level == LEVELS.len() {
            let mut e = self.unary()?;
            while self.eat_word("as") {
                let line = e.line;
                e = Expr::new(ExprKind::Cast(Box::new(e), self.ty()?), line);
            }
            return Ok(e);
        }
        let mut left = self.expr(level + 1)?;
        while let Some(op) = self.operator(level) {
            let line = left.line;
            let right = self.expr(level + 1)?;
            left = Expr::new(ExprKind::Binary(op, Box::new(left), Box::new(right)), line);
            if level == 2 {
                break; // comparisons do not chain
            }
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        let line = self.line();
        for op in ["-", "!"] {
            if self.eat(op) {
                let inner = Box::new(self.unary()?);
                return Ok(Expr::new(ExprKind::Unary(op, inner), line));
            }
        }
        let mut e = self.primary()?;
        loop {
            let line = self.line();
            if self.eat(".") {
                let kind = if let Tok::Int(n) = *self.peek() {
                    self.pos += 1;
                    ExprKind::Field(Box::new(e), n.to_string())
                } else {
                    let name = self.ident()?;
                    if self.eat("(") {
                        let args = self.list(")", |p| p.with_structs(true))?;
                        ExprKind::Method(Box::new(e), name, args)
                    } else {
                        ExprKind::Field(Box::new(e), name)
                    }
                };
                e = Expr::new(kind, line);
            } else if self.eat("[") {
                let index = self.with_structs(true)?;
                self.expect("]")?;
                e = Expr::new(ExprKind::Index(Box::new(e), Box::new(index)), line);
            } else {
                return Ok(e);
            }
        }
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let line = self.line();
        if self.eat("(") {
            let first = self.with_structs(true)?;
            if !self.eat(",") {
                self.expect(")")?;
                return Ok(first);
            }
            let mut items = vec![first];
            items.extend(self.list(")", |p| p.with_structs(true))?);
            if items.len() < 2 {
                return self.error("a tuple needs at least two values");
            }
            return Ok(Expr::new(ExprKind::Tuple(items), line));
        }
        if self.eat("[") {
            return self.array(line);
        }
        let literal = match self.peek() {
            Tok::Int(n) => Some(ExprKind::Int(*n)),
            Tok::Float(x) => Some(ExprKind::Float(*x)),
            Tok::Char(c) => Some(ExprKind::Char(*c)),
            Tok::Str(s) => Some(ExprKind::Str(s.clone())),
            Tok::Ident(s) if s == "true" => Some(ExprKind::Bool(true)),
            Tok::Ident(s) if s == "false" => Some(ExprKind::Bool(false)),
            _ => None,
        };
        if let Some(kind) = literal {
            self.pos += 1;
            return Ok(Expr::new(kind, line));
        }

        let name = self.ident()?;
        let kind = if self.eat("::") {
            let variant = self.ident()?;
            let args = if self.eat("(") {
                self.list(")", |p| p.with_structs(true))?
            } else {
                Vec::new()
            };
            ExprKind::Variant(name, variant, args)
        } else if self.eat("(") {
            let args = self.list(")", |p| {
                let mode = p.mode();
                Ok((mode, p.with_structs(true)?))
            })?;
            ExprKind::Call(name, args)
        } else if !self.no_struct && self.eat("{") {
            let fields = self.list("}", |p| {
                let field = p.ident()?;
                p.expect(":")?;
                Ok((field, p.expr(0)?))
            })?;
            ExprKind::Struct(name, fields)
        } else {
            ExprKind::Var(name)
        };
        Ok(Expr::new(kind, line))
    }

    /// `[a, b, c]` or `[value; count]`, after the `[`.
    fn array(&mut self, line: usize) -> Result<Expr, String> {
        let first = self.with_structs(true)?;
        if self.eat(";") {
            let n = self.count()?;
            self.expect("]")?;
            return Ok(Expr::new(ExprKind::Repeat(Box::new(first), n), line));
        }
        let mut items = vec![first];
        if self.eat(",") {
            items.extend(self.list("]", |p| p.with_structs(true))?);
        } else {
            self.expect("]")?;
        }
        Ok(Expr::new(ExprKind::Array(items), line))
    }
}
