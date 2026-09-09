//! Canonical syntax, established before semantic nodes and scopes are numbered.

use oxc_allocator::{Allocator, Box, TakeIn};
use oxc_ast::{ast::*, builder::AstBuilder};
use oxc_ast_visit::{VisitMut, walk_mut};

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
