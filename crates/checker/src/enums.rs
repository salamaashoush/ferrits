//! Enums: each member's value as `evaluator.go` computes it, an enum
//! literal type per enum and value, and the enum's declared type as the
//! union of its members' (`getDeclaredTypeOfEnum`).

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use rustc_hash::FxHashMap;

use crate::checker::{Checker, UnionReduction};
use crate::symbol::{Decl, FileId, SymbolFlags, SymbolId};
use crate::types::*;

#[derive(Default)]
pub(crate) struct EnumCaches {
    /// `enumMemberLinks.value`, per member declaration.
    values: FxHashMap<Decl, Option<Literal>>,
    computed: FxHashMap<Decl, bool>,
    literals: FxHashMap<(SymbolId, Literal), TypeId>,
}

impl<'a> Checker<'a> {
    /// `getDeclaredTypeOfEnum`.
    pub(crate) fn declared_type_of_enum(&mut self, sym: SymbolId) -> TypeId {
        let mut members = Vec::new();
        for d in self.symbols.get(sym).declarations.clone() {
            let AstKind::TSEnumDeclaration(e) = self.kind(d) else { continue };
            for m in &e.body.members {
                if matches!(m.id, TSEnumMemberName::ComputedTemplateString(_)) {
                    continue;
                }
                let md = Self::decl(d.file, m.node_id());
                let Some(member) = self.symbols.declared.get(&md).copied() else { continue };
                let t = match self.enum_member_value(md) {
                    Some(v) => self.enum_literal_type(v, sym, member),
                    None => self.computed_enum_type(member),
                };
                let fresh = self.get_fresh_literal(t);
                self.links(member).declared = Some(fresh);
                members.push(t);
            }
        }
        if members.is_empty() {
            return self.computed_enum_type(sym);
        }
        let t = self.get_union_type_ex(&members, UnionReduction::Literal, Some(Alias { symbol: sym, args: Vec::new() }), None);
        if self.flags(t).intersects(TypeFlags::UNION) {
            let ty = &mut self.types[t.0 as usize];
            ty.flags |= TypeFlags::ENUM_LITERAL;
            ty.symbol = Some(sym);
        }
        t
    }

    /// `getDeclaredTypeOfEnumMember`: its fresh literal type, which the
    /// enum's declared type leaves behind.
    pub(crate) fn declared_type_of_enum_member(&mut self, member: SymbolId) -> TypeId {
        if let Some(t) = self.links.get(&member).and_then(|l| l.declared) {
            return t;
        }
        let enum_type = match self.symbols.get(member).parent {
            Some(p) => self.get_declared_type_of_symbol(p),
            None => self.error,
        };
        *self.links(member).declared.get_or_insert(enum_type)
    }

    /// `getEnumLiteralType`: one per enum and value, named by the member.
    fn enum_literal_type(&mut self, value: Literal, enum_sym: SymbolId, member: SymbolId) -> TypeId {
        let key = (enum_sym, value.clone());
        if let Some(t) = self.enums.literals.get(&key) {
            return *t;
        }
        let kind = match value {
            Literal::Str(_) => TypeFlags::STRING_LITERAL,
            _ => TypeFlags::NUMBER_LITERAL,
        };
        let flags = TypeFlags::ENUM_LITERAL | kind;
        let mut regular = Type::new(flags, TypeData::Literal { value, fresh: None, regular: None });
        regular.symbol = Some(member);
        let mut fresh = regular.clone();
        fresh.symbol = Some(member);
        let (regular, fresh) = (self.add(regular), self.add(fresh));
        self.link_fresh(regular, fresh);
        self.enums.literals.insert(key, regular);
        regular
    }

    /// `createComputedEnumType`: a member whose value is not known, or an
    /// enum with no members.
    fn computed_enum_type(&mut self, sym: SymbolId) -> TypeId {
        let mut regular = Type::new(TypeFlags::ENUM, TypeData::ComputedEnum { fresh: None, regular: None });
        regular.symbol = Some(sym);
        let fresh = regular.clone();
        let (regular, fresh) = (self.add(regular), self.add(fresh));
        self.link_fresh(regular, fresh);
        regular
    }

    /// `getEnumMemberValue`.
    pub(crate) fn enum_member_value(&mut self, member: Decl) -> Option<Literal> {
        let parent = self.sem(member.file).nodes().parent_id(member.node);
        let declaration = self.sem(member.file).nodes().parent_id(parent);
        self.compute_enum_member_values(Self::decl(member.file, declaration));
        self.enums.values.get(&member).cloned().flatten()
    }

    /// `computeEnumMemberValues`: each member's value, a member without an
    /// initializer one past the number before it.
    fn compute_enum_member_values(&mut self, declaration: Decl) {
        if self.enums.computed.contains_key(&declaration) {
            return;
        }
        self.enums.computed.insert(declaration, true);
        let AstKind::TSEnumDeclaration(e) = self.kind(declaration) else { return };
        let ambient = self.is_ambient_enum(declaration, e);
        let mut auto: Option<f64> = Some(0.0);
        for m in &e.body.members {
            let md = Self::decl(declaration.file, m.node_id());
            let value = match &m.initializer {
                Some(init) => self.evaluate(declaration.file, init, Some(md)),
                None if ambient && !e.r#const => None,
                None => auto.map(Literal::num),
            };
            auto = match &value {
                Some(Literal::Num(bits)) => Some(f64::from_bits(*bits) + 1.0),
                _ => None,
            };
            self.enums.values.insert(md, value);
        }
    }

    /// A `declare enum`, or one inside a `declare` namespace.
    fn is_ambient_enum(&self, d: Decl, e: &TSEnumDeclaration<'_>) -> bool {
        if e.declare {
            return true;
        }
        let nodes = self.sem(d.file).nodes();
        nodes.ancestor_kinds(d.node).any(|k| matches!(k, AstKind::TSNamespaceDeclaration(m) if m.declare) || matches!(k, AstKind::TSGlobalDeclaration(_)))
    }

    /// `evaluator.go`'s `evaluate`: a constant expression's value, `None`
    /// where it is not one.
    pub(crate) fn evaluate(&mut self, f: FileId, e: &'a Expression<'a>, location: Option<Decl>) -> Option<Literal> {
        let e = skip_outer_expressions(e);
        match e {
            Expression::UnaryExpression(u) => {
                let v = self.evaluate(f, &u.argument, location)?.as_num()?;
                match u.operator {
                    UnaryOperator::UnaryPlus => Some(Literal::num(v)),
                    UnaryOperator::UnaryNegation => Some(Literal::num(-v)),
                    UnaryOperator::BitwiseNot => Some(Literal::num(f64::from(!to_int32(v)))),
                    _ => None,
                }
            }
            Expression::BinaryExpression(b) => {
                let left = self.evaluate(f, &b.left, location);
                let right = self.evaluate(f, &b.right, location);
                if let (Some(l), Some(r)) = (left.as_ref().and_then(Literal::as_num), right.as_ref().and_then(Literal::as_num)) {
                    let v = match b.operator {
                        BinaryOperator::BitwiseOR => f64::from(to_int32(l) | to_int32(r)),
                        BinaryOperator::BitwiseAnd => f64::from(to_int32(l) & to_int32(r)),
                        BinaryOperator::ShiftRight => f64::from(to_int32(l) >> (to_uint32(r) & 31)),
                        BinaryOperator::ShiftRightZeroFill => f64::from(to_uint32(l) >> (to_uint32(r) & 31)),
                        BinaryOperator::ShiftLeft => f64::from(to_int32(l).wrapping_shl(to_uint32(r) & 31)),
                        BinaryOperator::BitwiseXOR => f64::from(to_int32(l) ^ to_int32(r)),
                        BinaryOperator::Multiplication => l * r,
                        BinaryOperator::Division => l / r,
                        BinaryOperator::Addition => l + r,
                        BinaryOperator::Subtraction => l - r,
                        BinaryOperator::Remainder => js_remainder(l, r),
                        BinaryOperator::Exponential => js_pow(l, r),
                        _ => return None,
                    };
                    return Some(Literal::num(v));
                }
                if b.operator == BinaryOperator::Addition {
                    let text = |v: &Option<Literal>| match v {
                        Some(Literal::Str(s)) => Some(s.clone()),
                        Some(Literal::Num(bits)) => Some(crate::binder::number_name(f64::from_bits(*bits))),
                        _ => None,
                    };
                    if let (Some(l), Some(r)) = (text(&left), text(&right)) {
                        return Some(Literal::Str(l + &r));
                    }
                }
                None
            }
            Expression::StringLiteral(s) => Some(Literal::Str(s.value.to_string())),
            Expression::TemplateLiteral(t) => {
                let mut out = String::new();
                for (i, q) in t.quasis.iter().enumerate() {
                    out.push_str(q.value.cooked.as_deref().unwrap_or(q.value.raw.as_str()));
                    if let Some(x) = t.expressions.get(i) {
                        match self.evaluate(f, x, location)? {
                            Literal::Str(s) => out.push_str(&s),
                            Literal::Num(bits) => out.push_str(&crate::binder::number_name(f64::from_bits(bits))),
                            Literal::Bool(b) => out.push_str(if b { "true" } else { "false" }),
                            Literal::BigInt(b) => out.push_str(&b),
                        }
                    }
                }
                Some(Literal::Str(out))
            }
            Expression::NumericLiteral(n) => Some(Literal::num(n.value)),
            Expression::Identifier(id) => self.evaluate_entity(f, e, Some(id), location),
            Expression::StaticMemberExpression(m) if is_entity_name_expression(&m.object) => self.evaluate_entity(f, e, None, location),
            Expression::ComputedMemberExpression(m) if is_entity_name_expression(&m.object) => self.evaluate_entity(f, e, None, location),
            _ => None,
        }
    }

    /// `evaluateEntity`: a name, a dotted name or `E["A"]` that is an enum
    /// member or a constant whose initializer evaluates.
    fn evaluate_entity(&mut self, f: FileId, e: &'a Expression<'a>, id: Option<&'a IdentifierReference<'a>>, location: Option<Decl>) -> Option<Literal> {
        let symbol = match e {
            Expression::Identifier(id) => self.resolve_reference(f, id).map(|s| self.resolve_alias(s))?,
            Expression::StaticMemberExpression(m) => {
                let root = self.entity_symbol(f, &m.object)?;
                self.export_of(root, m.property.name.as_str())?
            }
            Expression::ComputedMemberExpression(m) => {
                let root = self.entity_symbol(f, &m.object)?;
                if !self.symbols.get(root).flags.intersects(SymbolFlags::ENUM) {
                    return None;
                }
                let Expression::StringLiteral(name) = m.expression.without_parentheses() else { return None };
                self.export_of(root, name.value.as_str())?
            }
            _ => return None,
        };
        if let Some(id) = id
            && matches!(id.name.as_str(), "Infinity" | "NaN")
            && self.global_symbol(id.name.as_str()) == Some(symbol)
        {
            return Some(Literal::num(if id.name == "NaN" { f64::NAN } else { f64::INFINITY }));
        }
        let sym = self.symbols.get(symbol).clone();
        if sym.flags.intersects(SymbolFlags::ENUM_MEMBER) {
            let declaration = sym.value_declaration?;
            if location == Some(declaration) {
                return None;
            }
            if let Some(loc) = location
                && !self.declared_before(declaration, loc)
            {
                return Some(Literal::num(0.0));
            }
            return self.enum_member_value(declaration);
        }
        if self.is_constant_variable(symbol) {
            let declaration = sym.value_declaration?;
            let AstKind::VariableDeclarator(v) = self.kind(declaration) else { return None };
            if v.type_annotation.is_some() {
                return None;
            }
            let init = v.init.as_ref()?;
            if location.is_some_and(|loc| loc == declaration || !self.declared_before(declaration, loc)) {
                return None;
            }
            return self.evaluate(declaration.file, init, Some(declaration));
        }
        None
    }

    /// The symbol a name or a dotted name is, as a value.
    pub(crate) fn entity_symbol(&mut self, f: FileId, e: &'a Expression<'a>) -> Option<SymbolId> {
        match e.without_parentheses() {
            Expression::Identifier(id) => self.resolve_reference(f, id).map(|s| self.resolve_alias(s)),
            Expression::StaticMemberExpression(m) => {
                let root = self.entity_symbol(f, &m.object)?;
                self.export_of(root, m.property.name.as_str())
            }
            _ => None,
        }
    }

    fn export_of(&self, sym: SymbolId, name: &str) -> Option<SymbolId> {
        self.symbols.get(sym).exports.as_ref()?.get(name).copied()
    }

    /// `isBlockScopedNameDeclaredBeforeUse` where the use is not deferred,
    /// as an initializer's is: the declaration comes first in the source,
    /// or is in another file.
    fn declared_before(&self, declaration: Decl, usage: Decl) -> bool {
        if declaration.file != usage.file {
            return true;
        }
        let nodes = self.sem(declaration.file).nodes();
        let d = oxc_span::GetSpan::span(&nodes.kind(declaration.node));
        let u = oxc_span::GetSpan::span(&nodes.kind(usage.node));
        d.end <= u.start
    }

    /// `getBaseTypeOfEnumLikeType`: an enum member's literal as its enum.
    pub(crate) fn base_type_of_enum_like_type(&mut self, t: TypeId) -> TypeId {
        let f = self.flags(t);
        if f.intersects(TypeFlags::ENUM_LITERAL)
            && !f.intersects(TypeFlags::UNION)
            && let Some(parent) = self.ty(t).symbol.and_then(|s| self.symbols.get(s).parent)
        {
            return self.get_declared_type_of_symbol(parent);
        }
        t
    }
}

fn skip_outer_expressions<'b, 'a>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    let mut e = e;
    while let Expression::ParenthesizedExpression(p) = e {
        e = &p.expression;
    }
    e
}

pub(crate) fn is_entity_name_expression(e: &Expression<'_>) -> bool {
    match e {
        Expression::Identifier(_) => true,
        Expression::StaticMemberExpression(m) => is_entity_name_expression(&m.object),
        _ => false,
    }
}

/// `ToInt32`.
fn to_int32(v: f64) -> i32 {
    to_uint32(v) as i32
}

/// `ToUint32`.
fn to_uint32(v: f64) -> u32 {
    if !v.is_finite() {
        return 0;
    }
    let m = v.trunc().rem_euclid(4_294_967_296.0);
    m as u32
}

/// JavaScript's `%`: the sign of the dividend.
fn js_remainder(l: f64, r: f64) -> f64 {
    l % r
}

/// JavaScript's `**`, where `1 ** NaN` and `(±1) ** ±Infinity` are `NaN`.
fn js_pow(l: f64, r: f64) -> f64 {
    if r.is_nan() || (l.abs() == 1.0 && r.is_infinite()) {
        return f64::NAN;
    }
    l.powf(r)
}
