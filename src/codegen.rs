use crate::ast::*;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    types, AbiParam, Block, InstBuilder, MemFlags, Signature, StackSlotData, StackSlotKind,
    TrapCode, Value,
};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{DataDescription, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use std::collections::HashMap;

// Lago only targets 64-bit machines, so pointers are I64.
const PTR: types::Type = types::I64;

const OVERFLOW: i64 = 0;
const DIVIDE: i64 = 1;
const BOUNDS: i64 = 2;
const SHIFT: i64 = 3;

/// Runtime functions: name, number of arguments, has a result.
const RUNTIME: &[(&str, usize, bool)] = &[
    ("print_int", 1, false),
    ("print_uint", 1, false),
    ("print_float", 2, false),
    ("print_bool", 1, false),
    ("print_char", 1, false),
    ("print_str", 1, false),
    ("print_string", 1, false),
    ("str_eq", 2, true),
    ("panic", 2, false),
    ("string_new", 0, true),
    ("string_from", 1, true),
    ("string_clone", 1, true),
    ("string_len", 1, true),
    ("string_eq", 2, true),
    ("string_push", 2, false),
    ("string_push_str", 2, false),
    ("string_append", 2, false),
    ("string_free", 1, false),
    ("vec_new", 1, true),
    ("vec_push", 1, true),
    ("vec_pop", 2, true),
    ("vec_at", 3, true),
    ("vec_len", 1, true),
    ("vec_clone", 1, true),
    ("vec_free", 1, false),
];

fn clif(ty: &Type) -> types::Type {
    match ty {
        Type::Int(8, _) | Type::Bool => types::I8,
        Type::Int(16, _) => types::I16,
        Type::Int(32, _) | Type::Char => types::I32,
        Type::Float(32) => types::F32,
        Type::Float(_) => types::F64,
        _ => types::I64,
    }
}

fn err<E: std::fmt::Display>(e: E) -> String {
    format!("code generation failed: {e}")
}

fn signature(module: &ObjectModule, f: &Func) -> Signature {
    let mut sig = module.make_signature();
    match &f.ret {
        Some(t) if t.is_aggregate() => sig.params.push(AbiParam::new(PTR)), // result pointer
        Some(t) => sig.returns.push(AbiParam::new(clif(t))),
        None => {}
    }
    for (_, mode, ty) in &f.params {
        let t = if *mode == Mode::Value { clif(ty) } else { PTR };
        sig.params.push(AbiParam::new(t));
    }
    sig
}

fn drop_signature(module: &ObjectModule) -> Signature {
    let mut sig = module.make_signature();
    sig.params.push(AbiParam::new(PTR));
    sig
}

/// One drop function is generated for each type that needs it.
#[derive(Default)]
struct Drops {
    ids: HashMap<String, FuncId>,
    queue: Vec<(FuncId, Type)>,
}

pub fn compile(program: &Program) -> Result<Vec<u8>, String> {
    let mut flags = settings::builder();
    flags.set("is_pic", "true").map_err(err)?;
    // Large stack frames must not skip over the guard page.
    flags.set("enable_probestack", "true").map_err(err)?;
    flags.set("probestack_strategy", "inline").map_err(err)?;
    let isa = cranelift_native::builder()
        .map_err(err)?
        .finish(settings::Flags::new(flags))
        .map_err(err)?;
    let builder = ObjectBuilder::new(isa, "lago", cranelift_module::default_libcall_names())
        .map_err(err)?;
    let mut module = ObjectModule::new(builder);

    let mut funcs = HashMap::new();
    for &(name, count, returns) in RUNTIME {
        let mut sig = module.make_signature();
        sig.params = vec![AbiParam::new(types::I64); count];
        if name == "print_float" {
            sig.params[0] = AbiParam::new(types::F64);
        }
        if returns {
            sig.returns.push(AbiParam::new(types::I64));
        }
        let id = module
            .declare_function(&format!("lago_{name}"), Linkage::Import, &sig)
            .map_err(err)?;
        funcs.insert(format!("${name}"), id); // `$` cannot clash with user names
    }
    for f in &program.funcs {
        let symbol = if f.name == "main" { "lago_main".into() } else { format!("lg_{}", f.name) };
        let sig = signature(&module, f);
        let id = module.declare_function(&symbol, Linkage::Export, &sig).map_err(err)?;
        funcs.insert(f.name.clone(), id);
    }

    let mut drops = Drops::default();
    let mut fbctx = FunctionBuilderContext::new();
    for f in &program.funcs {
        let sig = signature(&module, f);
        let id = funcs[&f.name];
        define(program, &mut module, &funcs, &mut drops, &mut fbctx, id, sig, |g, values| {
            let mut values = values.into_iter();
            if f.ret.as_ref().is_some_and(Type::is_aggregate) {
                g.out = values.next();
            }
            for ((name, mode, ty), value) in f.params.iter().zip(values) {
                // Scalars passed by value need an address of their own.
                let addr = if *mode == Mode::Value && !ty.is_aggregate() {
                    g.spill(value, ty)
                } else {
                    value
                };
                g.bind(name, addr, ty.clone());
                if *mode == Mode::Value {
                    g.own(addr, ty);
                }
            }
            if !g.block(&f.body) {
                if f.ret.is_none() {
                    g.drop_from(0);
                    g.b.ins().return_(&[]);
                } else {
                    g.b.ins().trap(TrapCode::unwrap_user(1)); // unreachable
                }
            }
        })?;
    }

    // Generating one drop function may require others.
    while let Some((id, ty)) = drops.queue.pop() {
        let sig = drop_signature(&module);
        define(program, &mut module, &funcs, &mut drops, &mut fbctx, id, sig, |g, values| {
            g.drop_body(values[0], &ty);
            g.b.ins().return_(&[]);
        })?;
    }
    module.finish().emit().map_err(err)
}

#[allow(clippy::too_many_arguments)]
fn define(
    program: &Program,
    module: &mut ObjectModule,
    funcs: &HashMap<String, FuncId>,
    drops: &mut Drops,
    fbctx: &mut FunctionBuilderContext,
    id: FuncId,
    sig: Signature,
    body: impl FnOnce(&mut Gen, Vec<Value>),
) -> Result<(), String> {
    let mut ctx = module.make_context();
    ctx.func.signature = sig;
    let mut b = FunctionBuilder::new(&mut ctx.func, fbctx);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let values = b.block_params(entry).to_vec();

    let mut g = Gen {
        b,
        module: &mut *module,
        program,
        funcs,
        drops,
        scopes: vec![HashMap::new()],
        owned: vec![Vec::new()],
        loops: Vec::new(),
        out: None,
    };
    body(&mut g, values);
    g.b.seal_all_blocks();
    g.b.finalize();
    module.define_function(id, &mut ctx).map_err(err)?;
    Ok(())
}

struct Gen<'a> {
    b: FunctionBuilder<'a>,
    module: &'a mut ObjectModule,
    program: &'a Program,
    funcs: &'a HashMap<String, FuncId>,
    drops: &'a mut Drops,
    scopes: Vec<HashMap<String, (Value, Type)>>,
    owned: Vec<Vec<(Value, Type)>>, // values to drop, per scope
    loops: Vec<(Block, Block, usize)>, // continue target, break target, scope depth
    out: Option<Value>,
}

impl Gen<'_> {
    // ----- memory -----

    fn temp(&mut self, ty: &Type) -> Value {
        let size = self.program.size(ty).max(8) as u32;
        let data = StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3);
        let slot = self.b.create_sized_stack_slot(data);
        self.b.ins().stack_addr(PTR, slot, 0)
    }

    fn load(&mut self, addr: Value, ty: &Type) -> Value {
        if ty.is_aggregate() {
            let copy = self.temp(ty);
            self.store(copy, addr, ty);
            copy
        } else {
            self.b.ins().load(clif(ty), MemFlags::trusted(), addr, 0)
        }
    }

    /// For aggregates, `value` is the address to copy from.
    fn store(&mut self, addr: Value, value: Value, ty: &Type) {
        if ty.is_aggregate() {
            for offset in (0..self.program.size(ty) as i32).step_by(8) {
                let word = self.b.ins().load(types::I64, MemFlags::trusted(), value, offset);
                self.b.ins().store(MemFlags::trusted(), word, addr, offset);
            }
        } else {
            self.b.ins().store(MemFlags::trusted(), value, addr, 0);
        }
    }

    /// Clear a moved-from place, so that dropping it later does nothing.
    fn zero(&mut self, addr: Value, ty: &Type) {
        let zero = self.b.ins().iconst(types::I64, 0);
        for offset in (0..self.program.size(ty) as i32).step_by(8) {
            self.b.ins().store(MemFlags::trusted(), zero, addr, offset);
        }
    }

    fn spill(&mut self, value: Value, ty: &Type) -> Value {
        let addr = self.temp(ty);
        self.store(addr, value, ty);
        addr
    }

    fn offset(&mut self, addr: Value, bytes: u64) -> Value {
        self.b.ins().iadd_imm(addr, bytes as i64)
    }

    /// The address of a variable, field or element.
    fn place(&mut self, e: &Expr) -> (Value, Type) {
        match &e.kind {
            ExprKind::Var(name) => self
                .scopes
                .iter()
                .rev()
                .find_map(|s| s.get(name))
                .expect("checked variable")
                .clone(),
            ExprKind::Field(base, field) => {
                let (addr, ty) = self.place(base);
                let (offset, t) = self.program.field(&ty, field).expect("checked field");
                (self.offset(addr, offset), t)
            }
            ExprKind::Index(base, index) => {
                let (addr, ty) = self.place(base);
                self.element(addr, &ty, index)
            }
            _ => unreachable!("not a place"),
        }
    }

    fn element(&mut self, addr: Value, ty: &Type, index: &Expr) -> (Value, Type) {
        let i = self.expr(index);
        let i = self.widen(i, index.ty());
        match ty {
            Type::Array(element, n) => {
                // Unsigned comparison also catches negative indexes.
                let outside =
                    self.b.ins().icmp_imm(IntCC::UnsignedGreaterThanOrEqual, i, *n as i64);
                self.panic_if(outside, BOUNDS, index.line);
                let size = self.program.size(element) as i64;
                let offset = self.b.ins().imul_imm(i, size);
                (self.b.ins().iadd(addr, offset), (**element).clone())
            }
            Type::Vec(element) => {
                let header = self.b.ins().load(PTR, MemFlags::trusted(), addr, 0);
                let line = self.b.ins().iconst(types::I64, index.line as i64);
                let at = self.runtime("$vec_at", &[header, i, line]).expect("address");
                (at, (**element).clone())
            }
            _ => unreachable!("not indexable"),
        }
    }

    /// Like `place`, but temporaries are stored too. The flag marks a temporary.
    fn view(&mut self, e: &Expr) -> (Value, Type, bool) {
        if e.is_place() {
            let (addr, ty) = self.place(e);
            return (addr, ty, false);
        }
        let v = self.expr(e);
        let ty = e.ty().clone();
        let addr = if ty.is_aggregate() { v } else { self.spill(v, &ty) };
        (addr, ty, true)
    }

    /// Read a value without moving it. Pass the second result to `release`.
    fn read(&mut self, e: &Expr) -> (Value, Option<(Value, Type)>) {
        let (addr, ty, temporary) = self.view(e);
        let v = if ty.is_aggregate() {
            addr
        } else {
            self.b.ins().load(clif(&ty), MemFlags::trusted(), addr, 0)
        };
        (v, temporary.then_some((addr, ty)))
    }

    // ----- drops -----

    fn release(&mut self, temporary: Option<(Value, Type)>) {
        if let Some((addr, ty)) = temporary {
            self.drop_value(addr, &ty);
        }
    }

    fn own(&mut self, addr: Value, ty: &Type) {
        if self.program.needs_drop(ty) {
            self.owned.last_mut().unwrap().push((addr, ty.clone()));
        }
    }

    /// Drop everything owned by scopes at `depth` and deeper, newest first.
    fn drop_from(&mut self, depth: usize) {
        let values: Vec<_> = self.owned[depth..].iter().flatten().cloned().collect();
        for (addr, ty) in values.into_iter().rev() {
            self.drop_value(addr, &ty);
        }
    }

    fn drop_value(&mut self, addr: Value, ty: &Type) {
        if !self.program.needs_drop(ty) {
            return;
        }
        let key = ty.to_string();
        let id = match self.drops.ids.get(&key) {
            Some(id) => *id,
            None => {
                let name = format!("lgdrop_{}", self.drops.ids.len());
                let sig = drop_signature(self.module);
                let id = self
                    .module
                    .declare_function(&name, Linkage::Local, &sig)
                    .expect("drop function");
                self.drops.ids.insert(key, id);
                self.drops.queue.push((id, ty.clone()));
                id
            }
        };
        self.call_id(id, &[addr]);
    }

    /// Run `body` for every index below `count`.
    fn each(&mut self, count: Value, mut body: impl FnMut(&mut Self, Value)) {
        let counter = self.temp(&Type::I64);
        self.zero(counter, &Type::I64);
        let head = self.b.create_block();
        let inside = self.b.create_block();
        let exit = self.b.create_block();
        self.b.ins().jump(head, &[]);
        self.b.switch_to_block(head);
        let i = self.load(counter, &Type::I64);
        let more = self.b.ins().icmp(IntCC::UnsignedLessThan, i, count);
        self.b.ins().brif(more, inside, &[], exit, &[]);
        self.b.switch_to_block(inside);
        body(self, i);
        let next = self.b.ins().iadd_imm(i, 1);
        self.store(counter, next, &Type::I64);
        self.b.ins().jump(head, &[]);
        self.b.switch_to_block(exit);
    }

    fn drop_body(&mut self, addr: Value, ty: &Type) {
        let program = self.program;
        match ty {
            Type::String => {
                let header = self.b.ins().load(PTR, MemFlags::trusted(), addr, 0);
                self.runtime("$string_free", &[header]);
            }
            Type::Vec(element) => {
                let header = self.b.ins().load(PTR, MemFlags::trusted(), addr, 0);
                if program.needs_drop(element) {
                    let count = self.runtime("$vec_len", &[header]).expect("length");
                    self.each(count, |g, i| {
                        let line = g.b.ins().iconst(types::I64, 0);
                        let at = g.runtime("$vec_at", &[header, i, line]).expect("address");
                        g.drop_value(at, element);
                    });
                }
                self.runtime("$vec_free", &[header]);
            }
            Type::Array(element, n) => {
                let count = self.b.ins().iconst(types::I64, *n as i64);
                let size = program.size(element) as i64;
                self.each(count, |g, i| {
                    let offset = g.b.ins().imul_imm(i, size);
                    let at = g.b.ins().iadd(addr, offset);
                    g.drop_value(at, element);
                });
            }
            Type::Named(n) if program.find_enum(n).is_some() => {
                let tag = self.load(addr, &Type::I64);
                let variants = &program.find_enum(n).expect("enum").variants;
                for (index, (_, payload)) in variants.iter().enumerate() {
                    if !payload.iter().any(|t| program.needs_drop(t)) {
                        continue;
                    }
                    let yes = self.b.create_block();
                    let next = self.b.create_block();
                    let hit = self.b.ins().icmp_imm(IntCC::Equal, tag, index as i64);
                    self.b.ins().brif(hit, yes, &[], next, &[]);
                    self.b.switch_to_block(yes);
                    let mut offset = 8;
                    for t in payload {
                        let at = self.offset(addr, offset);
                        self.drop_value(at, t);
                        offset += program.size(t);
                    }
                    self.b.ins().jump(next, &[]);
                    self.b.switch_to_block(next);
                }
            }
            _ => {
                let mut offset = 0;
                for (_, t) in program.members(ty) {
                    let at = self.offset(addr, offset);
                    self.drop_value(at, &t);
                    offset += program.size(&t);
                }
            }
        }
    }

    // ----- integers -----

    /// Extend any integer-like value to 64 bits.
    fn widen(&mut self, v: Value, ty: &Type) -> Value {
        if clif(ty) == types::I64 {
            v
        } else if ty.is_signed() {
            self.b.ins().sextend(types::I64, v)
        } else {
            self.b.ins().uextend(types::I64, v)
        }
    }

    fn narrow(&mut self, v: Value, ty: &Type) -> Value {
        if clif(ty) == types::I64 {
            v
        } else {
            self.b.ins().ireduce(clif(ty), v)
        }
    }

    fn constant(&mut self, n: u64, ty: &Type) -> Value {
        let v = self.b.ins().iconst(types::I64, n as i64);
        self.narrow(v, ty)
    }

    fn call_id(&mut self, id: FuncId, args: &[Value]) -> Option<Value> {
        let f = self.module.declare_func_in_func(id, self.b.func);
        let call = self.b.ins().call(f, args);
        self.b.inst_results(call).first().copied()
    }

    fn runtime(&mut self, name: &str, args: &[Value]) -> Option<Value> {
        let id = self.funcs[name];
        self.call_id(id, args)
    }

    fn panic_if(&mut self, cond: Value, code: i64, line: usize) {
        let bad = self.b.create_block();
        let ok = self.b.create_block();
        self.b.ins().brif(cond, bad, &[], ok, &[]);
        self.b.switch_to_block(bad);
        let code = self.b.ins().iconst(types::I64, code);
        let line = self.b.ins().iconst(types::I64, line as i64);
        self.runtime("$panic", &[code, line]);
        self.b.ins().trap(TrapCode::unwrap_user(1));
        self.b.switch_to_block(ok);
    }

    fn arithmetic(&mut self, op: &str, x: Value, y: Value, ty: &Type, line: usize) -> Value {
        let Some((bits, signed)) = ty.int_info() else {
            return match op {
                "+" => self.b.ins().fadd(x, y),
                "-" => self.b.ins().fsub(x, y),
                "*" => self.b.ins().fmul(x, y),
                _ => self.b.ins().fdiv(x, y),
            };
        };
        let x = self.widen(x, ty);
        let y = self.widen(y, ty);
        let shift = 64 - bits as u32;

        let result = match op {
            "&" => self.b.ins().band(x, y),
            "|" => self.b.ins().bor(x, y),
            "^" => self.b.ins().bxor(x, y),
            "<<" | ">>" => {
                let too_far = self.b.ins().icmp_imm(
                    IntCC::UnsignedGreaterThanOrEqual,
                    y,
                    bits as i64,
                );
                self.panic_if(too_far, SHIFT, line);
                if op == "<<" {
                    self.b.ins().ishl(x, y)
                } else if signed {
                    self.b.ins().sshr(x, y)
                } else {
                    self.b.ins().ushr(x, y)
                }
            }
            "/" | "%" => {
                let zero = self.b.ins().icmp_imm(IntCC::Equal, y, 0);
                self.panic_if(zero, DIVIDE, line);
                if signed {
                    let min = self.b.ins().icmp_imm(IntCC::Equal, x, i64::MIN >> shift);
                    let neg = self.b.ins().icmp_imm(IntCC::Equal, y, -1);
                    let overflow = self.b.ins().band(min, neg);
                    self.panic_if(overflow, OVERFLOW, line);
                }
                match (op, signed) {
                    ("/", true) => self.b.ins().sdiv(x, y),
                    ("/", false) => self.b.ins().udiv(x, y),
                    (_, true) => self.b.ins().srem(x, y),
                    (_, false) => self.b.ins().urem(x, y),
                }
            }
            _ if bits == 64 => {
                let (result, overflow) = match (op, signed) {
                    ("+", true) => self.b.ins().sadd_overflow(x, y),
                    ("-", true) => self.b.ins().ssub_overflow(x, y),
                    ("*", true) => self.b.ins().smul_overflow(x, y),
                    ("+", false) => self.b.ins().uadd_overflow(x, y),
                    ("-", false) => self.b.ins().usub_overflow(x, y),
                    _ => self.b.ins().umul_overflow(x, y),
                };
                self.panic_if(overflow, OVERFLOW, line);
                result
            }
            // Narrow types: compute in 64 bits, then check the range.
            _ => {
                let r = match op {
                    "+" => self.b.ins().iadd(x, y),
                    "-" => self.b.ins().isub(x, y),
                    _ => self.b.ins().imul(x, y),
                };
                let outside = if signed {
                    let low = self.b.ins().icmp_imm(IntCC::SignedLessThan, r, i64::MIN >> shift);
                    let high = self.b.ins().icmp_imm(IntCC::SignedGreaterThan, r, i64::MAX >> shift);
                    self.b.ins().bor(low, high)
                } else {
                    let max = (u64::MAX >> shift) as i64;
                    self.b.ins().icmp_imm(IntCC::UnsignedGreaterThan, r, max)
                };
                self.panic_if(outside, OVERFLOW, line);
                r
            }
        };
        self.narrow(result, ty)
    }

    fn compare(&mut self, op: &str, x: Value, y: Value, ty: &Type) -> Value {
        if let Type::Float(_) = ty {
            let cc = match op {
                "==" => FloatCC::Equal,
                "!=" => FloatCC::NotEqual,
                "<" => FloatCC::LessThan,
                "<=" => FloatCC::LessThanOrEqual,
                ">" => FloatCC::GreaterThan,
                _ => FloatCC::GreaterThanOrEqual,
            };
            return self.b.ins().fcmp(cc, x, y);
        }
        if matches!(ty, Type::Str | Type::String) {
            let name = if *ty == Type::Str { "$str_eq" } else { "$string_eq" };
            let same = self.runtime(name, &[x, y]).expect("result");
            let cc = if op == "==" { IntCC::NotEqual } else { IntCC::Equal };
            return self.b.ins().icmp_imm(cc, same, 0);
        }
        let cc = match (op, ty.is_signed()) {
            ("==", _) => IntCC::Equal,
            ("!=", _) => IntCC::NotEqual,
            ("<", true) => IntCC::SignedLessThan,
            ("<=", true) => IntCC::SignedLessThanOrEqual,
            (">", true) => IntCC::SignedGreaterThan,
            (">=", true) => IntCC::SignedGreaterThanOrEqual,
            ("<", false) => IntCC::UnsignedLessThan,
            ("<=", false) => IntCC::UnsignedLessThanOrEqual,
            (">", false) => IntCC::UnsignedGreaterThan,
            _ => IntCC::UnsignedGreaterThanOrEqual,
        };
        self.b.ins().icmp(cc, x, y)
    }

    fn cast(&mut self, v: Value, from: &Type, to: &Type) -> Value {
        match (from, to) {
            (Type::Float(a), Type::Float(b)) => {
                if a < b {
                    self.b.ins().fpromote(types::F64, v)
                } else if a > b {
                    self.b.ins().fdemote(types::F32, v)
                } else {
                    v
                }
            }
            // Float to integer saturates; NaN becomes 0.
            (Type::Float(_), _) => {
                let (bits, signed) = to.int_info().expect("integer");
                let shift = 64 - bits as u32;
                let result = if signed {
                    let mut r = self.b.ins().fcvt_to_sint_sat(types::I64, v);
                    for (cc, limit) in [
                        (IntCC::SignedLessThan, i64::MIN >> shift),
                        (IntCC::SignedGreaterThan, i64::MAX >> shift),
                    ] {
                        let outside = self.b.ins().icmp_imm(cc, r, limit);
                        let limit = self.b.ins().iconst(types::I64, limit);
                        r = self.b.ins().select(outside, limit, r);
                    }
                    r
                } else {
                    let r = self.b.ins().fcvt_to_uint_sat(types::I64, v);
                    let max = (u64::MAX >> shift) as i64;
                    let outside = self.b.ins().icmp_imm(IntCC::UnsignedGreaterThan, r, max);
                    let max = self.b.ins().iconst(types::I64, max);
                    self.b.ins().select(outside, max, r)
                };
                self.narrow(result, to)
            }
            (_, Type::Float(_)) => {
                let wide = self.widen(v, from);
                if from.is_signed() {
                    self.b.ins().fcvt_from_sint(clif(to), wide)
                } else {
                    self.b.ins().fcvt_from_uint(clif(to), wide)
                }
            }
            _ if from == to => v,
            _ => {
                let wide = self.widen(v, from);
                self.narrow(wide, to)
            }
        }
    }

    // ----- expressions -----

    fn string(&mut self, text: &str) -> Value {
        // Layout: 8-byte length, then the bytes.
        let mut bytes = (text.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(text.as_bytes());
        let data = self.module.declare_anonymous_data(false, false).expect("data");
        let mut desc = DataDescription::new();
        desc.define(bytes.into_boxed_slice());
        desc.set_align(8);
        self.module.define_data(data, &desc).expect("data");
        let global = self.module.declare_data_in_func(data, self.b.func);
        self.b.ins().symbol_value(PTR, global)
    }

    /// Store values one after another, starting at `offset`.
    fn fill(&mut self, addr: Value, mut offset: u64, items: &[Expr]) {
        for item in items {
            let v = self.expr(item);
            let at = self.offset(addr, offset);
            self.store(at, v, item.ty());
            offset += self.program.size(item.ty());
        }
    }

    /// Returns a scalar, or the address of a fresh copy for aggregates.
    fn expr(&mut self, e: &Expr) -> Value {
        let ty = e.ty().clone();
        match &e.kind {
            ExprKind::Int(n) => self.constant(*n, &ty),
            ExprKind::Float(x) => {
                if ty == Type::Float(32) {
                    self.b.ins().f32const(*x as f32)
                } else {
                    self.b.ins().f64const(*x)
                }
            }
            ExprKind::Bool(v) => self.constant(*v as u64, &ty),
            ExprKind::Char(c) => self.constant(*c as u64, &ty),
            ExprKind::Str(text) => self.string(text),
            ExprKind::Var(_) | ExprKind::Field(..) | ExprKind::Index(..) if e.is_place() => {
                let (addr, ty) = self.place(e);
                let v = self.load(addr, &ty);
                if !ty.is_copy() {
                    self.zero(addr, &ty); // moved
                }
                v
            }
            ExprKind::Var(_) => unreachable!("variables are places"),
            ExprKind::Field(base, field) => {
                let (addr, base_ty, temporary) = self.view(base);
                let (offset, t) = self.program.field(&base_ty, field).expect("checked field");
                let at = self.offset(addr, offset);
                let v = self.load(at, &t);
                self.release(temporary.then_some((addr, base_ty)));
                v
            }
            ExprKind::Index(base, index) => {
                let (addr, base_ty, temporary) = self.view(base);
                let (at, t) = self.element(addr, &base_ty, index);
                let v = self.load(at, &t);
                self.release(temporary.then_some((addr, base_ty)));
                v
            }
            ExprKind::Unary("!", inner) => {
                let v = self.expr(inner);
                if ty == Type::Bool {
                    self.b.ins().icmp_imm(IntCC::Equal, v, 0)
                } else {
                    self.b.ins().bnot(v)
                }
            }
            ExprKind::Unary(_, inner) => {
                if let ExprKind::Int(n) = inner.kind {
                    return self.constant(n.wrapping_neg(), &ty);
                }
                let v = self.expr(inner);
                let Some((bits, _)) = ty.int_info() else { return self.b.ins().fneg(v) };
                let wide = self.widen(v, &ty);
                let min = i64::MIN >> (64 - bits as u32);
                let overflow = self.b.ins().icmp_imm(IntCC::Equal, wide, min);
                self.panic_if(overflow, OVERFLOW, e.line);
                self.b.ins().ineg(v)
            }
            ExprKind::Binary(op @ ("&&" | "||"), a, b) => {
                let left = self.expr(a);
                let result = self.spill(left, &Type::Bool);
                let more = self.b.create_block();
                let end = self.b.create_block();
                if *op == "&&" {
                    self.b.ins().brif(left, more, &[], end, &[]);
                } else {
                    self.b.ins().brif(left, end, &[], more, &[]);
                }
                self.b.switch_to_block(more);
                let right = self.expr(b);
                self.store(result, right, &Type::Bool);
                self.b.ins().jump(end, &[]);
                self.b.switch_to_block(end);
                self.load(result, &Type::Bool)
            }
            ExprKind::Binary(op @ ("==" | "!=" | "<" | "<=" | ">" | ">="), a, b) => {
                let (x, first) = self.read(a);
                let (y, second) = self.read(b);
                let result = self.compare(op, x, y, a.ty());
                self.release(first);
                self.release(second);
                result
            }
            ExprKind::Binary(op, a, b) => {
                let x = self.expr(a);
                let y = self.expr(b);
                self.arithmetic(op, x, y, &ty, e.line)
            }
            ExprKind::Cast(inner, to) => {
                let v = self.expr(inner);
                self.cast(v, inner.ty(), to)
            }
            ExprKind::Call(name, args) => self.call(name, args).expect("checked value"),
            ExprKind::Method(base, name, args) => {
                self.method(base, name, args, e.line).expect("checked value")
            }
            ExprKind::Struct(_, fields) => {
                let addr = self.temp(&ty);
                for (field, value) in fields {
                    let v = self.expr(value);
                    let (offset, t) = self.program.field(&ty, field).expect("checked field");
                    let at = self.offset(addr, offset);
                    self.store(at, v, &t);
                }
                addr
            }
            ExprKind::Variant(name, variant, args) if name == "String" => {
                if variant == "new" {
                    self.runtime("$string_new", &[]).expect("string")
                } else {
                    let text = self.expr(&args[0]);
                    self.runtime("$string_from", &[text]).expect("string")
                }
            }
            ExprKind::Variant(name, _, _) if name == "Vec" => {
                let Type::Vec(element) = &ty else { unreachable!() };
                let size = self.program.size(element).max(8);
                let size = self.b.ins().iconst(types::I64, size as i64);
                self.runtime("$vec_new", &[size]).expect("vector")
            }
            ExprKind::Variant(name, variant, args) => {
                let program = self.program;
                let (tag, _) = program.variant(name, variant).expect("checked variant");
                let addr = self.temp(&ty);
                self.zero(addr, &ty);
                let tag = self.b.ins().iconst(types::I64, tag as i64);
                self.store(addr, tag, &Type::I64);
                self.fill(addr, 8, args);
                addr
            }
            ExprKind::Tuple(items) | ExprKind::Array(items) => {
                let addr = self.temp(&ty);
                self.fill(addr, 0, items);
                addr
            }
            ExprKind::Repeat(value, n) => {
                let addr = self.temp(&ty);
                let v = self.expr(value);
                let size = self.program.size(value.ty());
                for i in 0..*n {
                    let at = self.offset(addr, i * size);
                    self.store(at, v, value.ty());
                }
                addr
            }
        }
    }

    fn length(&mut self, e: &Expr) -> Value {
        let (v, temporary) = self.read(e);
        let result = match e.ty() {
            Type::Array(_, n) => self.b.ins().iconst(types::I64, *n as i64),
            Type::Vec(_) => self.runtime("$vec_len", &[v]).expect("length"),
            Type::String => self.runtime("$string_len", &[v]).expect("length"),
            _ => self.b.ins().load(types::I64, MemFlags::trusted(), v, 0),
        };
        self.release(temporary);
        result
    }

    fn method(&mut self, receiver: &Expr, name: &str, args: &[Expr], line: usize) -> Option<Value> {
        match name {
            "len" => Some(self.length(receiver)),
            "clone" => {
                let (v, temporary) = self.read(receiver);
                let f = if *receiver.ty() == Type::String { "$string_clone" } else { "$vec_clone" };
                let copy = self.runtime(f, &[v]);
                self.release(temporary);
                copy
            }
            "push" => {
                let v = self.expr(&args[0]);
                let (addr, ty) = self.place(receiver);
                let header = self.b.ins().load(PTR, MemFlags::trusted(), addr, 0);
                if let Type::Vec(element) = &ty {
                    let at = self.runtime("$vec_push", &[header]).expect("address");
                    self.store(at, v, element);
                } else {
                    let c = self.widen(v, &Type::Char);
                    self.runtime("$string_push", &[header, c]);
                }
                None
            }
            "push_str" => {
                let (text, temporary) = self.read(&args[0]);
                let (addr, _) = self.place(receiver);
                let header = self.b.ins().load(PTR, MemFlags::trusted(), addr, 0);
                let f = if *args[0].ty() == Type::Str {
                    "$string_push_str"
                } else {
                    "$string_append"
                };
                self.runtime(f, &[header, text]);
                self.release(temporary);
                None
            }
            _ => {
                let (addr, ty) = self.place(receiver);
                let Type::Vec(element) = ty else { unreachable!("checked method") };
                let header = self.b.ins().load(PTR, MemFlags::trusted(), addr, 0);
                let line = self.b.ins().iconst(types::I64, line as i64);
                let at = self.runtime("$vec_pop", &[header, line]).expect("address");
                Some(self.load(at, &element))
            }
        }
    }

    fn print(&mut self, e: &Expr) {
        let (v, temporary) = self.read(e);
        let ty = e.ty();
        match ty {
            Type::Float(bits) => {
                let wide = self.cast(v, ty, &Type::Float(64));
                let digits = if *bits == 32 { 7 } else { 15 };
                let digits = self.b.ins().iconst(types::I64, digits);
                self.runtime("$print_float", &[wide, digits]);
            }
            Type::Str => {
                self.runtime("$print_str", &[v]);
            }
            Type::String => {
                self.runtime("$print_string", &[v]);
            }
            _ => {
                let name = match ty {
                    Type::Bool => "$print_bool",
                    Type::Char => "$print_char",
                    _ if ty.is_signed() => "$print_int",
                    _ => "$print_uint",
                };
                let wide = self.widen(v, ty);
                self.runtime(name, &[wide]);
            }
        }
        self.release(temporary);
    }

    fn call(&mut self, name: &str, args: &[(Mode, Expr)]) -> Option<Value> {
        if name == "print" {
            self.print(&args[0].1);
            return None;
        }
        if name == "len" {
            return Some(self.length(&args[0].1));
        }
        let program = self.program;
        let ret = program.funcs.iter().find(|f| f.name == name).expect("checked").ret.clone();

        // Same order as the checker: values and temporaries first, then places.
        let mut values: Vec<Option<Value>> = vec![None; args.len()];
        let mut temporaries = Vec::new();
        for (i, (mode, arg)) in args.iter().enumerate() {
            if *mode == Mode::Value {
                values[i] = Some(self.expr(arg));
            } else if !arg.is_place() {
                let (addr, ty, _) = self.view(arg);
                values[i] = Some(addr);
                temporaries.push((addr, ty));
            }
        }
        for (i, (_, arg)) in args.iter().enumerate() {
            if values[i].is_none() {
                values[i] = Some(self.place(arg).0);
            }
        }

        let mut passed: Vec<Value> = values.into_iter().flatten().collect();
        let mut result = None;
        if let Some(ty) = ret.as_ref().filter(|t| t.is_aggregate()) {
            let addr = self.temp(ty);
            passed.insert(0, addr);
            result = Some(addr);
        }
        let returned = self.runtime(name, &passed);
        for (addr, ty) in temporaries {
            self.drop_value(addr, &ty);
        }
        result.or(returned)
    }

    // ----- statements -----

    /// Returns true if control cannot continue past the block.
    fn block(&mut self, stmts: &[Stmt]) -> bool {
        self.scopes.push(HashMap::new());
        self.owned.push(Vec::new());
        let ended = stmts.iter().any(|s| self.statement(s)); // stops at first `true`
        if !ended {
            let depth = self.owned.len() - 1;
            self.drop_from(depth);
        }
        self.scopes.pop();
        self.owned.pop();
        ended
    }

    fn bind(&mut self, name: &str, addr: Value, ty: Type) {
        self.scopes.last_mut().unwrap().insert(name.to_string(), (addr, ty));
    }

    /// Create a variable that owns `value`.
    fn variable(&mut self, name: &str, value: Value, ty: &Type) {
        let addr = self.spill(value, ty);
        self.own(addr, ty);
        self.bind(name, addr, ty.clone());
    }

    fn matching(&mut self, value: &Expr, arms: &[Arm]) -> bool {
        let program = self.program;
        self.scopes.push(HashMap::new());
        self.owned.push(Vec::new());
        let (addr, ty, temporary) = self.view(value);
        if temporary {
            self.own(addr, &ty);
        }
        // An enum is matched on its tag, anything else on its value.
        let subject = if let Type::Named(_) = ty { Type::I64 } else { ty.clone() };
        let subject_value = self.load(addr, &subject);
        let end = self.b.create_block();
        let mut reachable = false;

        for (i, arm) in arms.iter().enumerate() {
            let body = self.b.create_block();
            let next = self.b.create_block();
            // The match is exhaustive, so the last arm needs no test.
            let hit = if i + 1 == arms.len() {
                None
            } else {
                match &arm.pattern {
                    Pattern::Wild => None,
                    Pattern::Variant(name, variant, _) => {
                        let (tag, _) = program.variant(name, variant).expect("checked");
                        Some(self.b.ins().icmp_imm(IntCC::Equal, subject_value, tag as i64))
                    }
                    Pattern::Values(values) => {
                        let mut any = self.b.ins().iconst(types::I8, 0);
                        for (low, high) in values {
                            let low = self.expr(low);
                            let one = match high {
                                Some(high) => {
                                    let high = self.expr(high);
                                    let a = self.compare(">=", subject_value, low, &subject);
                                    let b = self.compare("<", subject_value, high, &subject);
                                    self.b.ins().band(a, b)
                                }
                                None => self.compare("==", subject_value, low, &subject),
                            };
                            any = self.b.ins().bor(any, one);
                        }
                        Some(any)
                    }
                }
            };
            match hit {
                Some(hit) => {
                    self.b.ins().brif(hit, body, &[], next, &[]);
                }
                None => {
                    self.b.ins().jump(body, &[]);
                }
            }

            self.b.switch_to_block(body);
            self.scopes.push(HashMap::new());
            if let Pattern::Variant(name, variant, bindings) = &arm.pattern {
                let (_, types) = program.variant(name, variant).expect("checked");
                let mut offset = 8;
                for (binding, t) in bindings.iter().zip(types) {
                    // Bindings borrow, so they are never dropped.
                    let at = self.offset(addr, offset);
                    let v = self.load(at, t);
                    let copy = self.spill(v, t);
                    self.bind(binding, copy, t.clone());
                    offset += program.size(t);
                }
            }
            if !self.block(&arm.body) {
                self.b.ins().jump(end, &[]);
                reachable = true;
            }
            self.scopes.pop();
            if i + 1 < arms.len() {
                self.b.switch_to_block(next);
            }
        }

        if reachable {
            self.b.switch_to_block(end);
            let depth = self.owned.len() - 1;
            self.drop_from(depth);
        }
        self.scopes.pop();
        self.owned.pop();
        !reachable
    }

    fn statement(&mut self, s: &Stmt) -> bool {
        match &s.kind {
            StmtKind::Let(name, _, _, value) => {
                let v = self.expr(value);
                self.variable(name, v, value.ty());
            }
            StmtKind::LetTuple(names, value) => {
                let addr = self.expr(value);
                for (i, (name, _)) in names.iter().enumerate() {
                    let (offset, t) =
                        self.program.field(value.ty(), &i.to_string()).expect("checked");
                    let at = self.offset(addr, offset);
                    let v = self.load(at, &t);
                    self.variable(name, v, &t);
                }
            }
            StmtKind::Assign(target, op, value) => {
                let mut v = self.expr(value);
                let (addr, ty) = self.place(target);
                if let Some(op) = op {
                    let old = self.load(addr, &ty);
                    v = self.arithmetic(op, old, v, &ty, s.line);
                } else {
                    self.drop_value(addr, &ty); // free the old value
                }
                self.store(addr, v, &ty);
            }
            StmtKind::Call(e) => {
                let result = match &e.kind {
                    ExprKind::Call(name, args) => self.call(name, args),
                    ExprKind::Method(base, name, args) => self.method(base, name, args, e.line),
                    _ => None,
                };
                // Free a result that nobody uses.
                if let (Some(v), Some(ty)) = (result, e.ty.get()) {
                    if self.program.needs_drop(ty) {
                        let addr = if ty.is_aggregate() { v } else { self.spill(v, ty) };
                        self.drop_value(addr, ty);
                    }
                }
            }
            StmtKind::If(cond, then, other) => {
                let c = self.expr(cond);
                let yes = self.b.create_block();
                let no = self.b.create_block();
                let end = self.b.create_block();
                self.b.ins().brif(c, yes, &[], no, &[]);
                let mut reachable = false;
                for (block, body) in [(yes, then), (no, other)] {
                    self.b.switch_to_block(block);
                    if !self.block(body) {
                        self.b.ins().jump(end, &[]);
                        reachable = true;
                    }
                }
                if !reachable {
                    return true;
                }
                self.b.switch_to_block(end);
            }
            StmtKind::While(cond, body) => {
                let head = self.b.create_block();
                let inside = self.b.create_block();
                let end = self.b.create_block();
                self.b.ins().jump(head, &[]);
                self.b.switch_to_block(head);
                let c = self.expr(cond);
                self.b.ins().brif(c, inside, &[], end, &[]);
                self.b.switch_to_block(inside);
                self.loops.push((head, end, self.owned.len()));
                if !self.block(body) {
                    self.b.ins().jump(head, &[]);
                }
                self.loops.pop();
                self.b.switch_to_block(end);
            }
            StmtKind::For(name, start, end, body) => {
                let ty = start.ty().clone();
                let first = self.expr(start);
                let limit = self.expr(end);
                let counter = self.spill(first, &ty);

                let head = self.b.create_block();
                let inside = self.b.create_block();
                let step = self.b.create_block(); // `continue` jumps here
                let exit = self.b.create_block();

                self.b.ins().jump(head, &[]);
                self.b.switch_to_block(head);
                let i = self.load(counter, &ty);
                let more = self.compare("<", i, limit, &ty);
                self.b.ins().brif(more, inside, &[], exit, &[]);

                self.b.switch_to_block(inside);
                self.scopes.push(HashMap::from([(name.clone(), (counter, ty.clone()))]));
                self.loops.push((step, exit, self.owned.len()));
                if !self.block(body) {
                    self.b.ins().jump(step, &[]);
                }
                self.loops.pop();
                self.scopes.pop();

                self.b.switch_to_block(step);
                let i = self.load(counter, &ty);
                let one = self.constant(1, &ty);
                let next = self.b.ins().iadd(i, one); // cannot overflow: i < limit
                self.store(counter, next, &ty);
                self.b.ins().jump(head, &[]);

                self.b.switch_to_block(exit);
            }
            StmtKind::Match(value, arms) => return self.matching(value, arms),
            StmtKind::Return(value) => {
                let mut returned = Vec::new();
                if let Some(e) = value {
                    let v = self.expr(e);
                    match self.out {
                        Some(out) => self.store(out, v, e.ty()),
                        None => returned.push(v),
                    }
                }
                self.drop_from(0);
                self.b.ins().return_(&returned);
                return true;
            }
            StmtKind::Break | StmtKind::Continue => {
                let (head, end, depth) = *self.loops.last().expect("checked loop");
                let target = if matches!(s.kind, StmtKind::Break) { end } else { head };
                self.drop_from(depth);
                self.b.ins().jump(target, &[]);
                return true;
            }
        }
        false
    }
}
