//! AST to MIR.
//!
//! Everything type-directed was decided in `infer.rs`; this file only turns
//! the tree into a graph. The work it does that the old direct-to-LLVM walk
//! did not is make control flow explicit: a `break` becomes a jump to a block,
//! a `try` gives every call inside it an unwind successor, and a `finally`
//! becomes a block that each exit path routes through. Those are the points
//! reference counting has to place a release at, and they only exist once the
//! graph does.
//!
//! No `Dup` or `Drop` is emitted here. Every read is a `Copy`, which is the
//! conservative reading, and `rc.rs` turns the last read of a value into a
//! `Move` and inserts the counting operations.

#![allow(dead_code)]

use std::collections::HashMap;

use oxc_ast::ast::*;
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};
use oxc_syntax::symbol::SymbolId;

use crate::infer::{Analysis, Error};
use crate::mir::*;
use crate::ty::{Repr, Ty};

type R<T> = Result<T, Error>;

fn err<T>(span: Span, msg: impl Into<String>) -> R<T> {
    Err(Error { span, msg: msg.into() })
}

/// Where `break` and `continue` go for one enclosing loop or switch.
#[derive(Clone)]
struct LoopTargets {
    brk: BlockId,
    cont: Option<BlockId>,
    /// How deep the `finally` stack was on entry, so an exit knows how many to
    /// run on the way out.
    finally_depth: usize,
}

pub struct Builder<'a> {
    a: &'a Analysis,
    sem: &'a Semantic<'a>,
    body: Body,
    /// Block currently being appended to.
    cur: BlockId,
    vars: HashMap<SymbolId, LocalId>,
    loops: Vec<LoopTargets>,
    labels: HashMap<String, LoopTargets>,
    pending_label: Option<String>,
    /// Source position for statements emitted right now.
    span: Span,
    /// Innermost-last stack of blocks a throw unwinds to. Empty means the
    /// throw leaves the function.
    unwind: Vec<BlockId>,
    /// Interned string literals, shared across every body in the module.
    pub strings: Vec<String>,
    string_index: HashMap<String, u32>,
}

impl<'a> Builder<'a> {
    pub fn new(a: &'a Analysis, sem: &'a Semantic<'a>) -> Builder<'a> {
        Builder {
            a,
            sem,
            body: Body::new(String::new(), (Ty::Void, Repr::Int)),
            cur: 0,
            vars: HashMap::new(),
            loops: Vec::new(),
            labels: HashMap::new(),
            pending_label: None,
            span: Span::default(),
            unwind: Vec::new(),
            strings: Vec::new(),
            string_index: HashMap::new(),
        }
    }

    // ----------------------------------------------------------- plumbing

    fn emit(&mut self, k: StmtKind) {
        let b = self.cur;
        let span = self.span;
        self.body.block(b).stmts.push(Stmt::new(k, span));
    }

    fn terminate(&mut self, t: Term) {
        let b = self.cur;
        let span = self.span;
        if matches!(self.body.blocks[b as usize].term, Term::Unreachable) {
            let blk = self.body.block(b);
            blk.term = t;
            blk.span = span;
        }
    }

    /// Lower `f` with `span` as the source position for everything it emits.
    fn at<T>(&mut self, span: Span, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved = std::mem::replace(&mut self.span, span);
        let r = f(self);
        self.span = saved;
        r
    }

    fn start(&mut self, b: BlockId) {
        self.cur = b;
    }

    fn fresh(&mut self) -> BlockId {
        self.body.new_block()
    }

    fn temp(&mut self, ty: Ty, repr: Repr) -> LocalId {
        self.body.new_temp(ty, repr)
    }

    fn intern(&mut self, s: &str) -> u32 {
        if let Some(i) = self.string_index.get(s) {
            return *i;
        }
        let i = self.strings.len() as u32;
        self.strings.push(s.to_string());
        self.string_index.insert(s.to_string(), i);
        i
    }

    fn node_ty(&self, id: NodeId) -> Ty {
        self.a.ty.get(&id).cloned().unwrap_or(Ty::Void)
    }

    fn node_repr(&self, id: NodeId) -> Repr {
        self.a.repr.get(&id).copied().unwrap_or(Repr::Int)
    }

    fn sym_of(&self, id: &BindingIdentifier) -> Option<SymbolId> {
        id.symbol_id.get()
    }

    /// Assign an rvalue into a fresh temporary and return it as an operand.
    fn into_temp(&mut self, rv: RValue, ty: Ty, repr: Repr) -> Operand {
        let t = self.temp(ty, repr);
        self.emit(StmtKind::Assign(Place::Local(t), rv));
        Operand::Copy(Place::Local(t))
    }

    /// The block a throw at the current point unwinds to.
    fn unwind_target(&self) -> Option<BlockId> {
        self.unwind.last().copied()
    }

    // ------------------------------------------------------------ bodies

    /// Build the module's top level as a body named `main`.
    pub fn build_main(&mut self, program: &'a Program<'a>) -> R<Body> {
        self.body = Body::new("main".into(), (Ty::Void, Repr::Int));
        let entry = self.fresh();
        self.start(entry);
        for stmt in &program.body {
            // Declarations are emitted as their own bodies elsewhere.
            if matches!(
                stmt,
                Statement::FunctionDeclaration(_)
                    | Statement::ClassDeclaration(_)
                    | Statement::ImportDeclaration(_)
                    | Statement::TSTypeAliasDeclaration(_)
                    | Statement::TSInterfaceDeclaration(_)
            ) {
                continue;
            }
            self.stmt(stmt)?;
        }
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    // -------------------------------------------------------- statements

    fn stmt(&mut self, stmt: &'a Statement<'a>) -> R<()> {
        self.span = stmt.span();
        match stmt {
            Statement::VariableDeclaration(d) => self.var_decl(d),
            Statement::ExpressionStatement(e) => {
                let rv = self.expr(&e.expression)?;
                self.emit(StmtKind::Eval(rv.0));
                Ok(())
            }
            Statement::BlockStatement(b) => {
                for s in &b.body {
                    self.stmt(s)?;
                }
                Ok(())
            }
            Statement::EmptyStatement(_) => Ok(()),
            Statement::IfStatement(s) => self.if_stmt(s),
            Statement::WhileStatement(s) => self.while_stmt(s),
            Statement::DoWhileStatement(s) => self.do_while(s),
            Statement::ForStatement(s) => self.for_stmt(s),
            Statement::ReturnStatement(s) => self.return_stmt(s),
            Statement::BreakStatement(s) => self.break_stmt(s),
            Statement::ContinueStatement(s) => self.continue_stmt(s),
            Statement::ThrowStatement(s) => {
                let (rv, ty, repr) = self.expr(&s.argument)?;
                let o = self.materialise(rv, ty, repr);
                self.terminate(Term::Throw(o));
                let dead = self.fresh();
                self.start(dead);
                Ok(())
            }
            Statement::LabeledStatement(s) => {
                self.pending_label = Some(s.label.name.to_string());
                self.stmt(&s.body)
            }
            other => err(other.span(), "this statement is not supported yet in the MIR builder"),
        }
    }

    fn var_decl(&mut self, decl: &'a VariableDeclaration<'a>) -> R<()> {
        for d in &decl.declarations {
            let BindingPattern::BindingIdentifier(id) = &d.id else {
                return err(d.span, "destructuring is not supported yet in the MIR builder");
            };
            let Some(sym) = self.sym_of(id) else { continue };
            let ty = self.a.var_ty.get(&sym).cloned().unwrap_or(Ty::Void);
            let repr = self.a.var_repr.get(&sym).copied().unwrap_or(Repr::Int);
            let l = self.body.new_local(ty.clone(), repr, Some(id.name.to_string()));
            self.vars.insert(sym, l);
            self.emit(StmtKind::StorageLive(l));
            if let Some(init) = &d.init {
                let (rv, _, _) = self.expr_as(init, &ty, repr)?;
                self.emit(StmtKind::Assign(Place::Local(l), rv));
            }
        }
        Ok(())
    }

    fn if_stmt(&mut self, s: &'a IfStatement<'a>) -> R<()> {
        let (rv, ty, repr) = self.expr(&s.test)?;
        let cond = self.materialise(rv, ty, repr);
        let then_b = self.fresh();
        let else_b = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: then_b, else_: else_b });

        self.start(then_b);
        self.stmt(&s.consequent)?;
        self.terminate(Term::Goto(join));

        self.start(else_b);
        if let Some(alt) = &s.alternate {
            self.stmt(alt)?;
        }
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(())
    }

    fn while_stmt(&mut self, s: &'a WhileStatement<'a>) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let (rv, ty, repr) = self.expr(&s.test)?;
        let cond = self.materialise(rv, ty, repr);
        self.terminate(Term::If { cond, then: body_b, else_: exit });

        self.push_loop(head, exit);
        self.start(body_b);
        self.stmt(&s.body)?;
        self.terminate(Term::Goto(head));
        self.pop_loop();

        self.start(exit);
        Ok(())
    }

    fn do_while(&mut self, s: &'a DoWhileStatement<'a>) -> R<()> {
        let body_b = self.fresh();
        let test_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(body_b));

        self.push_loop(test_b, exit);
        self.start(body_b);
        self.stmt(&s.body)?;
        self.terminate(Term::Goto(test_b));
        self.pop_loop();

        self.start(test_b);
        let (rv, ty, repr) = self.expr(&s.test)?;
        let cond = self.materialise(rv, ty, repr);
        self.terminate(Term::If { cond, then: body_b, else_: exit });

        self.start(exit);
        Ok(())
    }

    fn for_stmt(&mut self, s: &'a ForStatement<'a>) -> R<()> {
        match &s.init {
            Some(ForStatementInit::VariableDeclaration(d)) => self.var_decl(d)?,
            Some(e) => {
                let ex = e.as_expression().expect("for-init is an expression");
                let (rv, _, _) = self.expr(ex)?;
                self.emit(StmtKind::Eval(rv));
            }
            None => {}
        }
        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        match &s.test {
            Some(t) => {
                let (rv, ty, repr) = self.expr(t)?;
                let cond = self.materialise(rv, ty, repr);
                self.terminate(Term::If { cond, then: body_b, else_: exit });
            }
            None => self.terminate(Term::Goto(body_b)),
        }

        self.push_loop(step_b, exit);
        self.start(body_b);
        self.stmt(&s.body)?;
        self.terminate(Term::Goto(step_b));
        self.pop_loop();

        self.start(step_b);
        if let Some(u) = &s.update {
            let (rv, _, _) = self.expr(u)?;
            self.emit(StmtKind::Eval(rv));
        }
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    fn return_stmt(&mut self, s: &'a ReturnStatement<'a>) -> R<()> {
        let val = match &s.argument {
            None => None,
            Some(e) => {
                let (ty, repr) = self.body.ret.clone();
                let (rv, t, r) = self.expr_as(e, &ty, repr)?;
                Some(self.materialise(rv, t, r))
            }
        };
        self.terminate(Term::Return(val));
        let dead = self.fresh();
        self.start(dead);
        Ok(())
    }

    fn break_stmt(&mut self, s: &'a BreakStatement<'a>) -> R<()> {
        let target = match &s.label {
            Some(l) => self.labels.get(l.name.as_str()).cloned(),
            None => self.loops.last().cloned(),
        };
        let Some(t) = target else {
            return err(s.span, "break outside a loop or switch");
        };
        self.terminate(Term::Goto(t.brk));
        let dead = self.fresh();
        self.start(dead);
        Ok(())
    }

    fn continue_stmt(&mut self, s: &'a ContinueStatement<'a>) -> R<()> {
        let target = match &s.label {
            Some(l) => self.labels.get(l.name.as_str()).cloned(),
            None => self.loops.last().cloned(),
        };
        let Some(t) = target.and_then(|t| t.cont.map(|c| (c, t.finally_depth))) else {
            return err(s.span, "continue outside a loop");
        };
        self.terminate(Term::Goto(t.0));
        let dead = self.fresh();
        self.start(dead);
        Ok(())
    }

    fn push_loop(&mut self, cont: BlockId, brk: BlockId) {
        let t = LoopTargets { brk, cont: Some(cont), finally_depth: self.unwind.len() };
        if let Some(name) = self.pending_label.take() {
            self.labels.insert(name, t.clone());
        }
        self.loops.push(t);
    }

    fn pop_loop(&mut self) {
        self.loops.pop();
    }

    // ------------------------------------------------------- expressions

    /// Lower an expression, returning its rvalue and the type it produced.
    fn expr(&mut self, e: &'a Expression<'a>) -> R<(RValue, Ty, Repr)> {
        self.span = e.span();
        match e {
            Expression::NumericLiteral(n) => {
                let ty = Ty::Num;
                let repr = self.node_repr(node_id_of(e));
                let c = match repr {
                    Repr::Int => Const::Int(n.value as i64),
                    Repr::F64 => Const::F64(n.value.to_bits()),
                };
                Ok((RValue::Use(Operand::Const(c)), ty, repr))
            }
            Expression::BooleanLiteral(b) => {
                Ok((RValue::Use(Operand::Const(Const::Bool(b.value))), Ty::Bool, Repr::Int))
            }
            Expression::StringLiteral(s) => {
                let i = self.intern(s.value.as_str());
                Ok((RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::Int))
            }
            Expression::NullLiteral(_) => {
                Ok((RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::Int))
            }
            Expression::ParenthesizedExpression(p) => self.expr(&p.expression),
            Expression::TSAsExpression(t) => self.expr(&t.expression),
            Expression::TSNonNullExpression(t) => self.expr(&t.expression),
            Expression::Identifier(id) => self.ident(id),
            Expression::BinaryExpression(b) => self.binary(b),
            Expression::LogicalExpression(l) => self.logical(l),
            Expression::UnaryExpression(u) => self.unary(u),
            Expression::AssignmentExpression(a) => self.assign(a),
            Expression::ConditionalExpression(c) => self.conditional(c),
            Expression::UpdateExpression(u) => self.update(u),
            other => err(other.span(), "this expression is not supported yet in the MIR builder"),
        }
    }

    /// Lower an expression and coerce it to the wanted type and machine
    /// representation.
    fn expr_as(&mut self, e: &'a Expression<'a>, want: &Ty, wr: Repr) -> R<(RValue, Ty, Repr)> {
        let (rv, ty, repr) = self.expr(e)?;
        if ty == *want && repr == wr {
            return Ok((rv, ty, repr));
        }
        if ty.is_num() && want.is_num() && repr != wr {
            let o = self.materialise(rv, ty, repr);
            let op = if wr == Repr::F64 { CastOp::IntToF64 } else { CastOp::F64ToInt };
            return Ok((RValue::Cast { op, val: o }, want.clone(), wr));
        }
        Ok((rv, ty, repr))
    }

    /// Force an rvalue into an operand, introducing a temporary when it is not
    /// already one.
    fn materialise(&mut self, rv: RValue, ty: Ty, repr: Repr) -> Operand {
        match rv {
            RValue::Use(o) => o,
            other => self.into_temp(other, ty, repr),
        }
    }

    fn ident(&mut self, id: &'a IdentifierReference<'a>) -> R<(RValue, Ty, Repr)> {
        let Some(sym) = self.sem.scoping().get_reference(id.reference_id()).symbol_id() else {
            return err(id.span, format!("`{}` is not a value this compiler knows", id.name));
        };
        let Some(&l) = self.vars.get(&sym) else {
            return err(id.span, format!("`{}` is not in scope in the MIR builder", id.name));
        };
        let ty = self.body.ty_of(l).clone();
        let repr = self.body.repr_of(l);
        let place =
            if self.body.locals[l as usize].boxed { Place::Cell(l) } else { Place::Local(l) };
        Ok((RValue::Use(Operand::Copy(place)), ty, repr))
    }

    fn binary(&mut self, b: &'a BinaryExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_binary(b);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);

        // `+` on strings concatenates and allocates; it is not the same
        // operation as numeric addition and the release pass has to see that.
        if b.operator == BinaryOperator::Addition && ty == Ty::Str {
            let (lrv, lt, lr) = self.expr(&b.left)?;
            let l = self.materialise(lrv, lt, lr);
            let (rrv, rt, rr) = self.expr(&b.right)?;
            let r = self.materialise(rrv, rt, rr);
            return Ok((RValue::Binary(BinOp::Concat, l, r), Ty::Str, Repr::Int));
        }

        let op = match b.operator {
            BinaryOperator::Addition => BinOp::Add,
            BinaryOperator::Subtraction => BinOp::Sub,
            BinaryOperator::Multiplication => BinOp::Mul,
            BinaryOperator::Division => BinOp::Div,
            BinaryOperator::Remainder => BinOp::Rem,
            BinaryOperator::LessThan => BinOp::Lt,
            BinaryOperator::LessEqualThan => BinOp::Le,
            BinaryOperator::GreaterThan => BinOp::Gt,
            BinaryOperator::GreaterEqualThan => BinOp::Ge,
            BinaryOperator::StrictEquality | BinaryOperator::Equality => BinOp::Eq,
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => BinOp::Ne,
            BinaryOperator::BitwiseAnd => BinOp::BitAnd,
            BinaryOperator::BitwiseOR => BinOp::BitOr,
            BinaryOperator::BitwiseXOR => BinOp::BitXor,
            BinaryOperator::ShiftLeft => BinOp::Shl,
            BinaryOperator::ShiftRight => BinOp::Shr,
            BinaryOperator::ShiftRightZeroFill => BinOp::UShr,
            other => {
                return err(b.span, format!("`{}` is not supported", other.as_str()));
            }
        };

        // Comparisons take their operand representation from the operands, not
        // from the boolean they produce.
        let want_repr = if matches!(
            op,
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne
        ) {
            self.node_repr(node_id_of(&b.left)).join(self.node_repr(node_id_of(&b.right)))
        } else {
            repr
        };

        let (lrv, lt, lr) = self.expr(&b.left)?;
        let l = self.materialise(lrv, lt.clone(), lr);
        let l = self.coerce(l, lt, lr, want_repr);
        let (rrv, rt, rr) = self.expr(&b.right)?;
        let r = self.materialise(rrv, rt.clone(), rr);
        let r = self.coerce(r, rt, rr, want_repr);
        Ok((RValue::Binary(op, l, r), ty, repr))
    }

    fn coerce(&mut self, o: Operand, ty: Ty, from: Repr, to: Repr) -> Operand {
        if !ty.is_num() || from == to {
            return o;
        }
        let op = if to == Repr::F64 { CastOp::IntToF64 } else { CastOp::F64ToInt };
        self.into_temp(RValue::Cast { op, val: o }, Ty::Num, to)
    }

    fn unary(&mut self, u: &'a UnaryExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_unary(u);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let op = match u.operator {
            UnaryOperator::UnaryNegation => UnOp::Neg,
            UnaryOperator::LogicalNot => UnOp::Not,
            UnaryOperator::BitwiseNot => UnOp::BitNot,
            UnaryOperator::UnaryPlus => return self.expr(&u.argument),
            other => return err(u.span, format!("`{}` is not supported", other.as_str())),
        };
        let (rv, t, r) = self.expr(&u.argument)?;
        let v = self.materialise(rv, t, r);
        Ok((RValue::Unary(op, v), ty, repr))
    }

    /// `&&` and `||` short-circuit, so each side lands in its own block and the
    /// result is a local both sides write.
    fn logical(&mut self, l: &'a LogicalExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_logical(l);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let out = self.temp(ty.clone(), repr);

        let (lrv, lt, lr) = self.expr_as(&l.left, &ty, repr)?;
        let lv = self.materialise(lrv, lt, lr);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(lv.clone())));

        let rhs = self.fresh();
        let join = self.fresh();
        let cond = self.truthy(lv, &ty);
        match l.operator {
            LogicalOperator::And => self.terminate(Term::If { cond, then: rhs, else_: join }),
            LogicalOperator::Or => self.terminate(Term::If { cond, then: join, else_: rhs }),
            LogicalOperator::Coalesce => {
                self.terminate(Term::If { cond, then: join, else_: rhs })
            }
        }

        self.start(rhs);
        let (rrv, _, _) = self.expr_as(&l.right, &ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), rrv));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    fn truthy(&mut self, o: Operand, ty: &Ty) -> Operand {
        if *ty == Ty::Bool {
            return o;
        }
        // Everything else compares against its own zero, which for a pointer
        // is null and for a number is 0.
        let zero = if ty.is_num() { Const::Int(0) } else { Const::Null };
        self.into_temp(
            RValue::Binary(BinOp::Ne, o, Operand::Const(zero)),
            Ty::Bool,
            Repr::Int,
        )
    }

    fn conditional(&mut self, c: &'a ConditionalExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_cond(c);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let out = self.temp(ty.clone(), repr);

        let (trv, tt, tr) = self.expr(&c.test)?;
        let tv = self.materialise(trv, tt.clone(), tr);
        let cond = self.truthy(tv, &tt);
        let a = self.fresh();
        let b = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: a, else_: b });

        self.start(a);
        let (arv, _, _) = self.expr_as(&c.consequent, &ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), arv));
        self.terminate(Term::Goto(join));

        self.start(b);
        let (brv, _, _) = self.expr_as(&c.alternate, &ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), brv));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// `x++` and `--x`. The prefix form yields the new value and the postfix
    /// form the old, so the old one is kept in a temporary when it is wanted.
    fn update(&mut self, u: &'a UpdateExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument else {
            return err(u.span, "this update target is not supported yet in the MIR builder");
        };
        let Some(sym) = self.sem.scoping().get_reference(id.reference_id()).symbol_id() else {
            return err(id.span, format!("`{}` is not a value", id.name));
        };
        let Some(&l) = self.vars.get(&sym) else {
            return err(id.span, format!("`{}` is not in scope", id.name));
        };
        let ty = self.body.ty_of(l).clone();
        let repr = self.body.repr_of(l);
        let place =
            if self.body.locals[l as usize].boxed { Place::Cell(l) } else { Place::Local(l) };

        let old = if u.prefix {
            None
        } else {
            Some(self.into_temp(RValue::Use(Operand::Copy(place.clone())), ty.clone(), repr))
        };
        let one = match repr {
            Repr::Int => Const::Int(1),
            Repr::F64 => Const::F64(1.0f64.to_bits()),
        };
        let op = if u.operator == oxc_syntax::operator::UpdateOperator::Increment {
            BinOp::Add
        } else {
            BinOp::Sub
        };
        self.emit(StmtKind::Assign(
            place.clone(),
            RValue::Binary(op, Operand::Copy(place.clone()), Operand::Const(one)),
        ));
        let result = match old {
            Some(o) => o,
            None => Operand::Copy(place),
        };
        Ok((RValue::Use(result), ty, repr))
    }

    fn assign(&mut self, a: &'a AssignmentExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left else {
            return err(a.span, "this assignment target is not supported yet in the MIR builder");
        };
        let Some(sym) = self.sem.scoping().get_reference(id.reference_id()).symbol_id() else {
            return err(id.span, format!("`{}` is not a value", id.name));
        };
        let Some(&l) = self.vars.get(&sym) else {
            return err(id.span, format!("`{}` is not in scope", id.name));
        };
        let ty = self.body.ty_of(l).clone();
        let repr = self.body.repr_of(l);
        let place =
            if self.body.locals[l as usize].boxed { Place::Cell(l) } else { Place::Local(l) };

        let rv = match a.operator {
            AssignmentOperator::Assign => self.expr_as(&a.right, &ty, repr)?.0,
            op => {
                let bin = match op {
                    AssignmentOperator::Addition if ty == Ty::Str => BinOp::Concat,
                    AssignmentOperator::Addition => BinOp::Add,
                    AssignmentOperator::Subtraction => BinOp::Sub,
                    AssignmentOperator::Multiplication => BinOp::Mul,
                    AssignmentOperator::Division => BinOp::Div,
                    AssignmentOperator::Remainder => BinOp::Rem,
                    other => {
                        return err(a.span, format!("`{}` is not supported", other.as_str()))
                    }
                };
                let (rrv, rt, rr) = self.expr_as(&a.right, &ty, repr)?;
                let r = self.materialise(rrv, rt, rr);
                RValue::Binary(bin, Operand::Copy(place.clone()), r)
            }
        };
        self.emit(StmtKind::Assign(place.clone(), rv));
        Ok((RValue::Use(Operand::Copy(place)), ty, repr))
    }
}

// oxc exposes node ids through the AST nodes rather than the enum, so these
// pull the id out of whichever variant is in hand.
fn node_id_of(e: &Expression<'_>) -> NodeId {
    e.node_id()
}
fn node_id_of_binary(b: &BinaryExpression<'_>) -> NodeId {
    b.node_id()
}
fn node_id_of_unary(u: &UnaryExpression<'_>) -> NodeId {
    u.node_id()
}
fn node_id_of_logical(l: &LogicalExpression<'_>) -> NodeId {
    l.node_id()
}
fn node_id_of_cond(c: &ConditionalExpression<'_>) -> NodeId {
    c.node_id()
}
