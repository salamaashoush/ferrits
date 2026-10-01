//! Canonical syntax, established before semantic nodes and scopes are numbered.

use std::collections::HashSet;

use oxc_allocator::{Allocator, Box, TakeIn};
use oxc_ast::{ast::*, builder::AstBuilder};
use oxc_ast_visit::{Visit, VisitMut, walk_mut};
use oxc_span::{GetSpan, Span};

/// Both TypeScript assertion spellings have identical semantics. Keeping one
/// node kind makes every later analysis and lowering use the same implementation.
/// Original spans remain intact for diagnostics and source maps.
pub(super) fn assertions<'a>(program: &mut Program<'a>, alloc: &'a Allocator) {
    Normalize { ast: AstBuilder::new(alloc) }.visit_program(program);
}

struct Normalize<'a> {
    ast: AstBuilder<'a>,
}

impl<'a> Normalize<'a> {
    fn assertion(&self, node: &mut Box<'a, TSTypeAssertion<'a>>) -> Box<'a, TSAsExpression<'a>> {
        let node = node.take_in(&self.ast);
        TSAsExpression::boxed(node.span, node.expression, node.type_annotation, &self.ast)
    }
}

impl<'a> VisitMut<'a> for Normalize<'a> {
    fn visit_expression(&mut self, expression: &mut Expression<'a>) {
        if let Expression::TSTypeAssertion(node) = expression {
            *expression = Expression::TSAsExpression(self.assertion(node));
        }
        walk_mut::walk_expression(self, expression);
    }

    fn visit_simple_assignment_target(&mut self, target: &mut SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::TSTypeAssertion(node) = target {
            *target = SimpleAssignmentTarget::TSAsExpression(self.assertion(node));
        }
        walk_mut::walk_simple_assignment_target(self, target);
    }
}

/// A member called through parentheses or `satisfies` keeps its receiver:
/// `(o.m)(x)` and `(o.m satisfies F)(x)` are `o.m(x)`, and neither wrapper
/// changes a type, so they come off here and every later pass sees the
/// method call. `!` and `as` stay, since what they assert is the checker's
/// to decide. An optional chain in parentheses is left alone: `(o?.m)()`
/// calls what the chain answered, `undefined` included.
pub(super) fn callees<'a>(program: &mut Program<'a>, alloc: &'a Allocator) {
    Callees { ast: AstBuilder::new(alloc) }.visit_program(program);
}

struct Callees<'a> {
    ast: AstBuilder<'a>,
}

fn erased_member(e: &Expression<'_>) -> bool {
    match e {
        Expression::ParenthesizedExpression(p) => erased_member(&p.expression),
        Expression::TSSatisfiesExpression(s) => erased_member(&s.expression),
        Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_) => true,
        _ => false,
    }
}

impl<'a> VisitMut<'a> for Callees<'a> {
    fn visit_call_expression(&mut self, call: &mut CallExpression<'a>) {
        if erased_member(&call.callee) {
            loop {
                let inner = match &mut call.callee {
                    Expression::ParenthesizedExpression(p) => p.expression.take_in(&self.ast),
                    Expression::TSSatisfiesExpression(s) => s.expression.take_in(&self.ast),
                    _ => break,
                };
                call.callee = inner;
            }
        }
        walk_mut::walk_call_expression(self, call);
    }
}

/// The builtin a forwarding arrow calls, as its surface and name.
///
/// Only an arrow `builtin_values` wrote: its parameters carry the prefix no
/// source can spell, and its body is the call, or a choice between calls.
pub fn forwarded_callee<'a>(params: &FormalParameters<'a>, body: &'a Expression<'a>) -> Option<(&'a str, &'a str)> {
    let first = match (&params.rest, params.items.first()) {
        (Some(rest), _) => rest.rest.argument.get_binding_identifier()?,
        (None, Some(p)) => p.pattern.get_binding_identifier()?,
        (None, None) => return None,
    };
    if !first.name.starts_with(FORWARDED) {
        return None;
    }
    let mut e = body;
    while let Expression::ConditionalExpression(c) = e {
        e = &c.alternate;
    }
    let Expression::CallExpression(call) = e else { return None };
    let found = match &call.callee {
        Expression::Identifier(id) => ("", id.name.as_str()),
        Expression::StaticMemberExpression(m) => match &m.object {
            Expression::Identifier(root) => (root.name.as_str(), m.property.name.as_str()),
            _ => return None,
        },
        _ => return None,
    };
    forwarded_arity(found.0, found.1).map(|_| found)
}

/// The prefix of every parameter a forwarding arrow binds. No source can spell
/// it, so the checker reads it as "this parameter is whatever the builtin
/// takes" where the position gives it nothing better.
pub const FORWARDED: &str = "forward#";

/// A builtin function written where a value goes becomes the arrow that calls
/// it: `xs.map(Number)` is `xs.map((a) => Number(a))` and `.then(console.log)`
/// is `.then((...a) => console.log(...a))`.
///
/// A builtin here is lowered where it is called, from the types at that call,
/// and has no body to point a closure at. The arrow is that call written once
/// more, so it is typed by the position it sits in like any other arrow: the
/// `Number` in a `string[]`'s `map` is the string parse and nothing wider. A
/// member that takes any number of arguments forwards a rest, because what it
/// is handed is the position's to say: `forEach(console.log)` prints three
/// values a line in node, and `then(console.log)` one.
///
/// Only where the expression is plainly a value: an argument, an initialiser,
/// an element, a property, a returned or assigned value. Never an operand of
/// `===` or `instanceof`, where the rewrite would change the answer, and never
/// a name the file binds anywhere, since the scopes that would say whether
/// this use is the shadowed one are not built yet.
pub(super) fn builtin_values<'a>(program: &mut Program<'a>, alloc: &'a Allocator) {
    let mut bound = Bound::default();
    bound.visit_program(program);
    Forward { ast: AstBuilder::new(alloc), alloc, bound: bound.names }.visit_program(program);
}

/// How many arguments a builtin takes as far as forwarding them goes.
#[derive(Clone, Copy)]
pub struct Arity {
    pub variadic: bool,
    pub count: usize,
    pub required: usize,
}

/// A builtin a forwarding arrow may call. The table's functions, and the two
/// statics of `Array` the checker types by hand and so has no row for.
pub fn forwarded_arity(surface: &str, name: &str) -> Option<Arity> {
    match (surface, name) {
        ("Array", "isArray") => return Some(Arity { variadic: false, count: 1, required: 1 }),
        ("Array", "of") => return Some(Arity { variadic: true, count: 0, required: 0 }),
        _ => {}
    }
    // A member with a value of its own keeps it: `Object.is` is one function
    // however often it is named, which no arrow written per use can be.
    let member = crate::api::find(surface, name)
        .filter(|m| !m.is_property && !m.is_setter && m.value.is_none())?;
    let count = (member.params)(&crate::ty::Ty::Void).len();
    Some(Arity { variadic: member.is_variadic, count, required: member.min.min(count) })
}

#[derive(Default)]
struct Bound<'a> {
    names: HashSet<&'a str>,
}

impl<'a> Visit<'a> for Bound<'a> {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.names.insert(it.name.as_str());
    }
}

struct Forward<'a> {
    ast: AstBuilder<'a>,
    alloc: &'a Allocator,
    bound: HashSet<&'a str>,
}

impl<'a> Forward<'a> {
    /// What `name` or `Root.name` takes, where the table has it as a function
    /// and nothing in the file binds the name it is reached through.
    fn member(&self, e: &Expression<'a>) -> Option<Arity> {
        let (surface, name) = match e {
            Expression::Identifier(id) => ("", id.name.as_str()),
            Expression::StaticMemberExpression(m) if !m.optional => match &m.object {
                Expression::Identifier(root) => (root.name.as_str(), m.property.name.as_str()),
                _ => return None,
            },
            _ => return None,
        };
        let root = if surface.is_empty() { name } else { surface };
        if self.bound.contains(root) {
            return None;
        }
        forwarded_arity(surface, name).filter(|a| a.variadic || a.count - a.required <= 2)
    }

    /// `console.log.bind(console)`, which is `console.log` said the long way:
    /// no builtin here reads its receiver, so binding one changes nothing.
    fn bound_member(&self, e: &Expression<'a>) -> bool {
        let Expression::CallExpression(c) = e else { return false };
        let Expression::StaticMemberExpression(m) = &c.callee else { return false };
        m.property.name == "bind"
            && c.arguments.len() <= 1
            && c.arguments.iter().all(|a| a.as_expression().is_some())
            && self.member(&m.object).is_some()
    }

    fn name(&self, text: String) -> Ident<'a> {
        Ident::from_str_in(self.alloc.alloc_str(&text), &self.ast)
    }

    fn parameter(&self, span: Span, name: Ident<'a>, optional: bool) -> FormalParameter<'a> {
        let target = BindingPattern::new_binding_identifier(span, name, &self.ast);
        let empty = oxc_allocator::Vec::new_in(&self.ast);
        FormalParameter::new(span, empty, target, None, None, optional, None, false, false, &self.ast)
    }

    /// `callee(given...)`, where an argument that is not there is `undefined`
    /// written out: a member handed fewer arguments than it has parameters is
    /// called with fewer, and one in the middle is the word.
    fn call(&self, span: Span, callee: &Expression<'a>, given: &[Option<Ident<'a>>]) -> Expression<'a> {
        use oxc_allocator::CloneIn;
        let mut arguments = oxc_allocator::Vec::new_in(&self.ast);
        let last = given.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
        for name in &given[..last] {
            let name = name.unwrap_or_else(|| Ident::from_str_in("undefined", &self.ast));
            arguments.push(Argument::from(Expression::new_identifier(span, name, &self.ast)));
        }
        Expression::new_call_expression(span, callee.clone_in(self.alloc), None, arguments, false, &self.ast)
    }

    /// The calls a member with optional parameters needs, chosen by which of
    /// them arrived. One arrow cannot pass an absent argument along as a
    /// value, the member's lowering reading how many were written, so each
    /// combination is its own call and the test between them is the arrow's.
    fn calls(&self, span: Span, callee: &Expression<'a>, names: &[Ident<'a>], required: usize, given: &mut Vec<Option<Ident<'a>>>) -> Expression<'a> {
        let at = given.len();
        if at == names.len() {
            return self.call(span, callee, given);
        }
        if at < required {
            given.push(Some(names[at]));
            let out = self.calls(span, callee, names, required, given);
            given.pop();
            return out;
        }
        given.push(None);
        let without = self.calls(span, callee, names, required, given);
        given.pop();
        given.push(Some(names[at]));
        let with = self.calls(span, callee, names, required, given);
        given.pop();
        let test = Expression::new_binary_expression(
            span,
            Expression::new_identifier(span, names[at], &self.ast),
            BinaryOperator::StrictEquality,
            Expression::new_identifier(span, Ident::from_str_in("undefined", &self.ast), &self.ast),
            &self.ast,
        );
        Expression::new_conditional_expression(span, test, without, with, &self.ast)
    }

    fn arrow(&self, callee: Expression<'a>, arity: Arity) -> Expression<'a> {
        let span: Span = callee.span();
        let mut items = oxc_allocator::Vec::new_in(&self.ast);
        let mut rest = None;
        let body = if arity.variadic {
            let name = self.name(format!("{FORWARDED}rest"));
            let target = BindingPattern::new_binding_identifier(span, name, &self.ast);
            let element = BindingRestElement::new(span, target, &self.ast);
            let empty = oxc_allocator::Vec::new_in(&self.ast);
            rest = Some(Box::new_in(FormalParameterRest::new(span, empty, element, None, &self.ast), &self.ast));
            let mut arguments = oxc_allocator::Vec::new_in(&self.ast);
            let read = Expression::new_identifier(span, name, &self.ast);
            arguments.push(Argument::new_spread_element(span, read, &self.ast));
            Expression::new_call_expression(span, callee, None, arguments, false, &self.ast)
        } else {
            let names: Vec<Ident<'a>> = (0..arity.count).map(|i| self.name(format!("{FORWARDED}{i}"))).collect();
            for (i, name) in names.iter().enumerate() {
                items.push(self.parameter(span, *name, i >= arity.required));
            }
            self.calls(span, &callee, &names, arity.required, &mut Vec::new())
        };
        let params = Box::new_in(
            FormalParameters::new(span, FormalParameterKind::ArrowFormalParameters, items, rest, &self.ast),
            &self.ast,
        );
        Expression::new_arrow_function_expression(span, false, None, params, None, body.into(), &self.ast)
    }

    /// An expression in a position that holds a value, through whatever wraps
    /// it without changing which value that is.
    fn value(&self, e: &mut Expression<'a>) {
        match e {
            Expression::ParenthesizedExpression(p) => self.value(&mut p.expression),
            Expression::TSAsExpression(x) => self.value(&mut x.expression),
            Expression::TSSatisfiesExpression(x) => self.value(&mut x.expression),
            Expression::TSNonNullExpression(x) => self.value(&mut x.expression),
            Expression::ConditionalExpression(c) => {
                self.value(&mut c.consequent);
                self.value(&mut c.alternate);
            }
            Expression::LogicalExpression(l) => {
                self.value(&mut l.left);
                self.value(&mut l.right);
            }
            _ if self.bound_member(e) => {
                let Expression::CallExpression(c) = e.take_in(&self.ast) else { return };
                let Expression::StaticMemberExpression(m) = c.unbox().callee else { return };
                let callee = m.unbox().object;
                if let Some(arity) = self.member(&callee) {
                    *e = self.arrow(callee, arity);
                }
            }
            _ => {
                if let Some(arity) = self.member(e) {
                    let callee = e.take_in(&self.ast);
                    *e = self.arrow(callee, arity);
                }
            }
        }
    }
}

impl<'a> VisitMut<'a> for Forward<'a> {
    // `typeof parseInt`, which asks nothing of the function but that it is
    // one, so the answer is the word and no arrow is made to ask it of.
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Expression::UnaryExpression(unary) = it
            && unary.operator == UnaryOperator::Typeof
            && self.member(&unary.argument).is_some()
        {
            *it = Expression::new_string_literal(unary.span, Str::from("function"), None, &self.ast);
            return;
        }
        walk_mut::walk_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        // `(err ? console.error : console.log)(text)`: a callee chosen among
        // values is one of them, where `console.log(text)` is a call.
        if matches!(
            it.callee.without_parentheses(),
            Expression::ConditionalExpression(_) | Expression::LogicalExpression(_)
        ) {
            self.value(&mut it.callee);
        }
        for a in it.arguments.iter_mut() {
            if let Some(e) = a.as_expression_mut() {
                self.value(e);
            }
        }
        walk_mut::walk_call_expression(self, it);
    }

    fn visit_new_expression(&mut self, it: &mut NewExpression<'a>) {
        for a in it.arguments.iter_mut() {
            if let Some(e) = a.as_expression_mut() {
                self.value(e);
            }
        }
        walk_mut::walk_new_expression(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &mut VariableDeclarator<'a>) {
        if let Some(e) = &mut it.init {
            self.value(e);
        }
        walk_mut::walk_variable_declarator(self, it);
    }

    fn visit_array_expression(&mut self, it: &mut ArrayExpression<'a>) {
        for el in it.elements.iter_mut() {
            if let Some(e) = el.as_expression_mut() {
                self.value(e);
            }
        }
        walk_mut::walk_array_expression(self, it);
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        if !it.shorthand {
            self.value(&mut it.value);
        }
        walk_mut::walk_object_property(self, it);
    }

    fn visit_property_definition(&mut self, it: &mut PropertyDefinition<'a>) {
        if let Some(e) = &mut it.value {
            self.value(e);
        }
        walk_mut::walk_property_definition(self, it);
    }

    fn visit_return_statement(&mut self, it: &mut ReturnStatement<'a>) {
        if let Some(e) = &mut it.argument {
            self.value(e);
        }
        walk_mut::walk_return_statement(self, it);
    }

    fn visit_arrow_function_expression(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        if let Some(e) = it.body.as_expression_mut() {
            self.value(e);
        }
        walk_mut::walk_arrow_function_expression(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &mut AssignmentExpression<'a>) {
        if it.operator == AssignmentOperator::Assign {
            self.value(&mut it.right);
        }
        walk_mut::walk_assignment_expression(self, it);
    }
}
