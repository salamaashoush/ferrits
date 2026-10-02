//! `getTypeAtLocation`: the type at a node of the syntax, which is what a
//! test compares against `tsc`'s own baselines. The file is checked first,
//! as `tsc` checks it, and every expression's type is read from where the
//! check left it; a name reads its symbol's.

use oxc_ast::AstKind;
use oxc_syntax::node::NodeId;

use crate::checker::Checker;
use crate::symbol::{Decl, FileId};
use crate::types::{ObjectKind, TypeData, TypeFlags, TypeId};

impl Checker<'_> {
    pub fn type_at_node(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        self.check_source_file(f);
        let d = Decl { file: f, node };
        // A `this` parameter's name is its annotation's type.
        if let AstKind::TSThisParameter(p) = self.sem(f).nodes().kind(node) {
            return Some(match &p.type_annotation {
                Some(a) => self.get_type_from_type_node(f, &a.type_annotation),
                None => self.any,
            });
        }
        // A name a `typeof` reads, and its parts, are typed as the query
        // checks them.
        if matches!(self.sem(f).nodes().kind(node), AstKind::TSQualifiedName(_) | AstKind::ThisExpression(_)) {
            let nodes = self.sem(f).nodes();
            let mut at = node;
            while let AstKind::TSQualifiedName(_) = nodes.parent_kind(at) {
                at = nodes.parent_id(at);
            }
            if let AstKind::TSTypeQuery(q) = nodes.parent_kind(at) {
                if let Some(t) = self.node_types.get(&d) {
                    return Some(*t);
                }
                self.type_from_type_query(f, q);
                return self.node_types.get(&d).copied();
            }
        }
        let parent = self.sem(f).nodes().parent_id(node);
        // The type writer asks a class's `extends` expression for the base
        // type the class takes from it, and the expression's own type only
        // where that is `any`.
        if let AstKind::Class(c) = self.sem(f).nodes().kind(parent)
            && c.heritage.as_ref().is_some_and(|h| h.expression.node_id() == node)
            && let Some(t) = self.base_type_of_class_node(f, parent)
            && !self.flags(t).intersects(TypeFlags::ANY)
        {
            return Some(t);
        }
        // A name in `import x = A.B.C`: the whole is what the alias names, a
        // qualifier the namespace it names.
        if let Some(t) = self.type_of_import_equals_name(f, node) {
            return Some(t);
        }
        // `getRegularTypeOfExpression`: the right side of a property access
        // is the access.
        let at = match self.sem(f).nodes().kind(parent) {
            AstKind::StaticMemberExpression(m) if m.property.node_id() == node => Decl { file: f, node: parent },
            AstKind::PrivateFieldExpression(m) if m.field.node_id() == node => Decl { file: f, node: parent },
            _ => d,
        };
        if let Some(e) = self.expressions.get(&at).copied() {
            let t = self.get_type_of_expression(f, e);
            return Some(self.get_regular_type_of_literal_type(t));
        }
        match self.kind(d) {
            // A tag's template, which no check reads as an expression: its
            // text as a literal, or a string.
            AstKind::TemplateLiteral(t) if matches!(self.sem(f).nodes().kind(parent), AstKind::TaggedTemplateExpression(_)) => {
                if t.expressions.is_empty() {
                    let text = t.quasis.iter().map(|q| q.value.cooked.as_ref().map_or_else(|| q.value.raw.to_string(), ToString::to_string)).collect::<String>();
                    return Some(self.get_literal_type(crate::types::Literal::Str(text)));
                }
                return Some(self.string);
            }
            // A pattern being assigned to, and an element's default, which
            // tsc reads as a literal and an assignment.
            AstKind::ObjectAssignmentTarget(_) | AstKind::ArrayAssignmentTarget(_) | AstKind::AssignmentTargetWithDefault(_) => {
                return self.node_types.get(&d).copied();
            }
            // An index signature's parameter, whose type is its annotation.
            AstKind::TSIndexSignatureName(n) => return Some(self.get_type_from_type_node(f, &n.type_annotation.type_annotation)),
            // `checkSpreadExpression`: an array's or an argument list's
            // spread is the element type of what it spreads.
            AstKind::SpreadElement(sp) if !matches!(self.sem(f).nodes().kind(parent), AstKind::ObjectExpression(_)) => {
                let t = self.get_type_of_expression(f, &sp.argument);
                return Some(self.check_iterated_type_or_element_type(crate::iteration::usage::SPREAD, t));
            }
            AstKind::BindingIdentifier(id) => {
                let s = self.binding_symbol(f, id)?;
                // `isTypeDeclarationName`: a class declaration's, an
                // interface's, an alias's or an enum's name is the type it
                // declares.
                let type_declaration = match self.sem(f).nodes().kind(parent) {
                    AstKind::Class(c) => c.r#type == oxc_ast::ast::ClassType::ClassDeclaration,
                    AstKind::TSInterfaceDeclaration(_) | AstKind::TSTypeAliasDeclaration(_) | AstKind::TSEnumDeclaration(_) | AstKind::TSTypeParameter(_) => true,
                    _ => false,
                };
                if type_declaration {
                    return Some(self.get_declared_type_of_symbol(s));
                }
                // Two `import x = ...` of one name are two aliases in tsc,
                // each typed by what it names (`getTypeOfAlias`).
                let duplicate_aliases = {
                    let decls = &self.symbols.get(s).declarations;
                    decls.len() > 1 && decls.iter().all(|d| matches!(self.kind(*d), AstKind::TSImportEqualsDeclaration(_)))
                };
                if duplicate_aliases && let AstKind::TSImportEqualsDeclaration(_) = self.sem(f).nodes().kind(parent) {
                    let Some(target) = self.alias_target_of_declaration(Decl { file: f, node: parent }, 0) else { return Some(self.error) };
                    let target = self.resolve_alias(target);
                    return Some(if self.symbols.get(target).flags.intersects(crate::symbol::SymbolFlags::VALUE) {
                        self.get_type_of_symbol(target)
                    } else {
                        self.error
                    });
                }
                return Some(self.get_type_of_symbol(s));
            }
            AstKind::IdentifierReference(id) => {
                // A name in a type, outside `typeof`, is no expression: the
                // whole name is the type it names and a qualifier is nothing
                // `getTypeOfNode` answers.
                let nodes = self.sem(f).nodes();
                let mut top = node;
                while let AstKind::TSQualifiedName(_) = nodes.parent_kind(top) {
                    top = nodes.parent_id(top);
                }
                match nodes.parent_kind(top) {
                    AstKind::TSTypeQuery(_) => {}
                    AstKind::TSTypeReference(_) | AstKind::TSInterfaceHeritage(_) | AstKind::TSClassImplements(_) | AstKind::TSImportType(_) => {
                        if top != node {
                            return Some(self.error);
                        }
                        let s = self.resolve_reference(f, id)?;
                        let s = self.resolve_alias(s);
                        return Some(self.get_declared_type_of_symbol(s));
                    }
                    _ if top != node => return Some(self.error),
                    _ => {}
                }
                if let Some(t) = self.node_types.get(&d) {
                    return Some(*t);
                }
                let s = self.resolve_reference(f, id)?;
                let s = self.resolve_alias(s);
                return Some(self.get_type_of_symbol(s));
            }
            AstKind::IdentifierName(_) | AstKind::PrivateIdentifier(_) | AstKind::StringLiteral(_) | AstKind::NumericLiteral(_) => {
                if let Some(t) = self.node_types.get(&d) {
                    return Some(*t);
                }
                // A binding element's property name, `x` in `{ x: y } = o`,
                // is no expression and no declaration's name.
                if let AstKind::BindingProperty(b) = self.sem(f).nodes().kind(parent)
                    && !b.shorthand
                {
                    // A computed one, `["x"]`, is an expression.
                    if b.computed
                        && let Some(e) = b.key.as_expression()
                    {
                        let t = self.check_expression_cached(f, e);
                        return Some(self.get_regular_type_of_literal_type(t));
                    }
                    return Some(self.error);
                }
                // The middle of a qualified name in a type, `Y` in `X.Y.Z`,
                // is a qualifier too.
                if let AstKind::TSQualifiedName(_) = self.sem(f).nodes().kind(parent)
                    && matches!(self.sem(f).nodes().parent_kind(parent), AstKind::TSQualifiedName(_))
                {
                    return Some(self.error);
                }
                // A member's name is its symbol's type.
                let nodes = self.sem(f).nodes();
                let parent = nodes.parent_id(node);
                if let Some(s) = self.symbols.declared.get(&Decl { file: f, node: parent }).copied() {
                    return Some(self.get_type_of_symbol(s));
                }
            }
            _ => {}
        }
        self.node_types.get(&d).copied()
    }

    /// `getTypeOfNode` for a class's `ExpressionWithTypeArguments`: its
    /// first base type with the class's `this`.
    fn base_type_of_class_node(&mut self, f: FileId, class: NodeId) -> Option<TypeId> {
        let sym = self.symbols.declared.get(&Decl { file: f, node: class }).copied()?;
        let class_type = self.get_declared_type_of_symbol(sym);
        let base = self.get_base_types(class_type).first().copied()?;
        let this = match &self.ty(class_type).data {
            TypeData::Object(ObjectKind::Interface { this_type, .. }) => *this_type,
            _ => None,
        };
        Some(self.get_type_with_this_argument(base, this))
    }

    fn type_of_import_equals_name(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        let nodes = self.sem(f).nodes();
        if !matches!(nodes.kind(node), AstKind::IdentifierReference(_) | AstKind::IdentifierName(_)) {
            return None;
        }
        let mut top = node;
        while let AstKind::TSQualifiedName(q) = nodes.parent_kind(top) {
            let qid = nodes.parent_id(top);
            // A qualified name's left is a qualifier; its right climbs.
            if type_name_node_id(&q.left) == top {
                break;
            }
            top = qid;
        }
        let mut decl = top;
        while let AstKind::TSQualifiedName(_) = nodes.parent_kind(decl) {
            decl = nodes.parent_id(decl);
        }
        let AstKind::TSImportEqualsDeclaration(_) = nodes.parent_kind(decl) else { return None };
        let s = if top == decl {
            let import = nodes.parent_id(decl);
            let target = self.alias_target_of_declaration(Decl { file: f, node: import }, 0);
            let Some(target) = target else { return Some(self.error) };
            self.resolve_alias(target)
        } else {
            self.entity_symbol_at(f, node, 0)?
        };
        // `isInRightSideOfImportOrExportAssignment`: the type it declares,
        // or its value's where it declares none.
        let declared = self.get_declared_type_of_symbol(s);
        Some(if self.is_error_type(declared) { self.get_type_of_symbol(s) } else { declared })
    }

    /// The symbol a part of an entity name stands for, by its left.
    fn entity_symbol_at(&mut self, f: FileId, node: NodeId, depth: u32) -> Option<crate::symbol::SymbolId> {
        if depth > 32 {
            return None;
        }
        let nodes = self.sem(f).nodes();
        match nodes.kind(node) {
            AstKind::IdentifierReference(id) => {
                let s = self.resolve_reference(f, id)?;
                Some(self.resolve_alias(s))
            }
            AstKind::IdentifierName(n) => {
                let AstKind::TSQualifiedName(q) = nodes.parent_kind(node) else { return None };
                let left = self.entity_symbol_at(f, type_name_node_id(&q.left), depth + 1)?;
                let s = self.symbols.get(left).exports.as_ref()?.get(n.name.as_str()).copied()?;
                Some(self.resolve_alias(s))
            }
            AstKind::TSQualifiedName(q) => {
                let left = self.entity_symbol_at(f, type_name_node_id(&q.left), depth + 1)?;
                let s = self.symbols.get(left).exports.as_ref()?.get(q.right.name.as_str()).copied()?;
                Some(self.resolve_alias(s))
            }
            _ => None,
        }
    }
}

fn type_name_node_id(name: &oxc_ast::ast::TSTypeName<'_>) -> NodeId {
    match name {
        oxc_ast::ast::TSTypeName::IdentifierReference(id) => id.node_id(),
        oxc_ast::ast::TSTypeName::QualifiedName(q) => q.node_id(),
        oxc_ast::ast::TSTypeName::ThisExpression(t) => t.node_id(),
    }
}
