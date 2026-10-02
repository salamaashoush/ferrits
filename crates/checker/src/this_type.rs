//! `checkThisExpression`: what `this` is where it is read, from its
//! container, which in this tree is a function, a class member, a type
//! member, a namespace, an enum or the file.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;

use crate::checker::Checker;
use crate::symbol::{Decl, FileId};
use crate::types::*;

/// `getThisContainer`'s answer: a node, or a computed name of a class
/// member, which is a container only so `this` there can be refused.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ThisContainer {
    Node(NodeId),
    ClassComputedName,
}

impl<'a> Checker<'a> {
    /// `checkThisExpression`.
    pub(crate) fn check_this_type(&mut self, f: FileId, node: NodeId) -> TypeId {
        let mut container = self.this_container(f, node, true, true);
        let mut computed = false;
        loop {
            match container {
                ThisContainer::Node(n) if matches!(self.sem(f).nodes().kind(n), AstKind::ArrowFunctionExpression(_)) => {
                    container = self.this_container(f, n, false, !computed);
                }
                ThisContainer::ClassComputedName => {
                    computed = true;
                    container = self.this_container_past_computed_name(f, node);
                    continue;
                }
                _ => {}
            }
            break;
        }
        match container {
            ThisContainer::Node(c) => self.try_get_this_type_at(f, node, true, c).unwrap_or(self.any),
            ThisContainer::ClassComputedName => self.any,
        }
    }

    /// `getThisContainer`.
    fn this_container(&self, f: FileId, node: NodeId, include_arrows: bool, include_class_computed_name: bool) -> ThisContainer {
        let nodes = self.sem(f).nodes();
        let mut child = node;
        let mut skip_to: Option<NodeId> = None;
        for anc in nodes.ancestor_ids(node) {
            if let Some(target) = skip_to {
                if anc != target {
                    child = anc;
                    continue;
                }
                skip_to = None;
            }
            let kind = nodes.kind(anc);
            // A member's computed name is not in its body: the member is not
            // its container, and a class's member's name is one only so that
            // `this` there can be refused.
            if is_computed_key_of(&kind, child) {
                let in_class = matches!(kind, AstKind::MethodDefinition(_) | AstKind::PropertyDefinition(_) | AstKind::AccessorProperty(_));
                if include_class_computed_name && in_class {
                    return ThisContainer::ClassComputedName;
                }
                skip_to = Some(nodes.parent_id(nodes.parent_id(anc)));
                child = anc;
                continue;
            }
            match kind {
                AstKind::ArrowFunctionExpression(_) if include_arrows => return ThisContainer::Node(anc),
                AstKind::Function(_)
                | AstKind::TSNamespaceDeclaration(_)
                | AstKind::StaticBlock(_)
                | AstKind::PropertyDefinition(_)
                | AstKind::AccessorProperty(_)
                | AstKind::TSPropertySignature(_)
                | AstKind::TSMethodSignature(_)
                | AstKind::TSCallSignatureDeclaration(_)
                | AstKind::TSConstructSignatureDeclaration(_)
                | AstKind::TSIndexSignature(_)
                | AstKind::TSEnumDeclaration(_)
                | AstKind::Program(_) => return ThisContainer::Node(anc),
                _ => {}
            }
            child = anc;
        }
        ThisContainer::Node(node)
    }

    /// The container of a `this` written in a class member's computed name,
    /// once that name is known not to be one.
    fn this_container_past_computed_name(&self, f: FileId, node: NodeId) -> ThisContainer {
        let nodes = self.sem(f).nodes();
        let mut child = node;
        for anc in nodes.ancestor_ids(node) {
            if is_computed_key_of(&nodes.kind(anc), child) {
                let class = nodes.parent_id(nodes.parent_id(anc));
                return self.this_container(f, class, true, false);
            }
            child = anc;
        }
        ThisContainer::Node(node)
    }

    /// The class a container is a member of, through the class body.
    fn class_of_member(&self, f: FileId, container: NodeId) -> Option<(NodeId, bool)> {
        let nodes = self.sem(f).nodes();
        let (member, is_static) = match nodes.kind(container) {
            AstKind::Function(_) => match nodes.parent_kind(container) {
                AstKind::MethodDefinition(m) => (nodes.parent_id(container), m.r#static),
                _ => return None,
            },
            AstKind::PropertyDefinition(p) => (container, p.r#static),
            AstKind::AccessorProperty(p) => (container, p.r#static),
            AstKind::StaticBlock(_) => (container, true),
            _ => return None,
        };
        let body = nodes.parent_id(member);
        let class = nodes.parent_id(body);
        matches!(nodes.kind(class), AstKind::Class(_)).then_some((class, is_static))
    }

    /// The signature a function-like container declares, a method's by
    /// its definition.
    fn container_signature(&mut self, f: FileId, container: NodeId) -> Option<SignatureId> {
        let nodes = self.sem(f).nodes();
        let decl = match nodes.parent_kind(container) {
            AstKind::MethodDefinition(_) if matches!(nodes.kind(container), AstKind::Function(_)) => Self::decl(f, nodes.parent_id(container)),
            _ => Self::decl(f, container),
        };
        self.signature_of_declaration(decl)
    }

    /// `tryGetThisTypeAt`.
    fn try_get_this_type_at(&mut self, f: FileId, node: NodeId, include_global_this: bool, container: NodeId) -> Option<TypeId> {
        let function_like = matches!(
            self.sem(f).nodes().kind(container),
            AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::TSMethodSignature(_)
                | AstKind::TSCallSignatureDeclaration(_)
                | AstKind::TSConstructSignatureDeclaration(_)
        );
        if function_like && (!self.is_in_parameter_initializer_before_containing_function(f, node) || self.has_this_parameter(f, container)) {
            let this_type = self
                .container_signature(f, container)
                .and_then(|s| self.this_type_of_signature(s))
                .or_else(|| self.contextual_this_parameter_type(Self::decl(f, container)));
            if let Some(t) = this_type {
                return Some(self.get_flow_type_of_reference(f, node, t, None, None));
            }
        }
        if let Some((class, is_static)) = self.class_of_member(f, container) {
            let symbol = self.symbols.declared.get(&Self::decl(f, class)).copied()?;
            let t = if is_static {
                self.get_type_of_symbol(symbol)
            } else {
                let declared = self.get_declared_type_of_symbol(symbol);
                match &self.ty(declared).data {
                    TypeData::Object(ObjectKind::Interface { this_type: Some(t), .. }) => *t,
                    _ => declared,
                }
            };
            return Some(self.get_flow_type_of_reference(f, node, t, None, None));
        }
        if let AstKind::Program(p) = self.sem(f).nodes().kind(container) {
            let _ = p;
            if self.files[f as usize].is_module() {
                return Some(self.undefined);
            }
            if include_global_this {
                return self.global_symbol("globalThis").map(|g| self.get_type_of_symbol(g));
            }
        }
        None
    }

    /// `getExplicitThisType`: `this` where an annotation or a class says
    /// what it is, for a dotted name flow analysis reads.
    pub(crate) fn explicit_this_type(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        let ThisContainer::Node(container) = self.this_container(f, node, false, false) else { return None };
        if matches!(self.sem(f).nodes().kind(container), AstKind::Function(_))
            && let Some(sig) = self.container_signature(f, container)
            && let Some(this) = self.signature(sig).this_parameter
        {
            return Some(self.get_type_of_symbol(this));
        }
        let (class, is_static) = self.class_of_member(f, container)?;
        let symbol = self.symbols.declared.get(&Self::decl(f, class)).copied()?;
        if is_static {
            return Some(self.get_type_of_symbol(symbol));
        }
        let declared = self.get_declared_type_of_symbol(symbol);
        match &self.ty(declared).data {
            TypeData::Object(ObjectKind::Interface { this_type: Some(t), .. }) => Some(*t),
            _ => Some(declared),
        }
    }

    fn has_this_parameter(&self, f: FileId, container: NodeId) -> bool {
        match self.sem(f).nodes().kind(container) {
            AstKind::Function(x) => x.this_param.is_some(),
            AstKind::TSMethodSignature(x) => x.this_param.is_some(),
            AstKind::TSCallSignatureDeclaration(x) => x.this_param.is_some(),
            _ => false,
        }
    }

    /// `isInParameterInitializerBeforeContainingFunction`.
    fn is_in_parameter_initializer_before_containing_function(&self, f: FileId, node: NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        let mut in_binding_initializer = false;
        let mut child = node;
        for anc in nodes.ancestor_ids(node) {
            match nodes.kind(anc) {
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => return false,
                AstKind::FormalParameter(p) => {
                    if in_binding_initializer || p.initializer.as_ref().is_some_and(|i| i.node_id() == child) {
                        return true;
                    }
                }
                AstKind::AssignmentPattern(a) if a.right.node_id() == child => in_binding_initializer = true,
                _ => {}
            }
            child = anc;
        }
        false
    }

    /// `getContextualThisParameterType`.
    pub(crate) fn contextual_this_parameter_type(&mut self, func: Decl) -> Option<TypeId> {
        if matches!(self.kind(func), AstKind::ArrowFunctionExpression(_)) {
            return None;
        }
        if self.is_context_sensitive_function_or_object_literal_method(func)
            && let Some(sig) = self.contextual_signature(func)
            && let Some(this) = self.signature(sig).this_parameter
        {
            return Some(self.get_type_of_symbol(this));
        }
        let nodes = self.sem(func.file).nodes();
        let parent = nodes.parent_id(func.node);
        if let AstKind::ObjectProperty(_) = nodes.kind(parent) {
            let literal = nodes.parent_id(parent);
            if let AstKind::ObjectExpression(o) = nodes.kind(literal) {
                let contextual = self.get_apparent_type_of_contextual_type(func.file, literal, crate::contextual::ContextFlags::NONE);
                if let Some(this_type) = self.this_type_of_object_literal_from_contextual_type(func.file, literal, contextual) {
                    let ctx = self.get_inference_context(func.file, literal);
                    let mapper = ctx.map(|c| self.inference_context(c).mapper);
                    return Some(self.instantiate_type(this_type, mapper));
                }
                let t = match contextual {
                    Some(c) => self.get_non_nullable_type(c),
                    None => self.check_expression_cached_object(func.file, o),
                };
                return Some(self.get_widened_type(t));
            }
        }
        let mut outer = parent;
        while matches!(nodes.kind(outer), AstKind::ParenthesizedExpression(_)) {
            outer = nodes.parent_id(outer);
        }
        if let AstKind::AssignmentExpression(a) = nodes.kind(outer)
            && a.operator == oxc_syntax::operator::AssignmentOperator::Assign
        {
            let object = match &a.left {
                AssignmentTarget::StaticMemberExpression(m) => Some(&m.object),
                AssignmentTarget::ComputedMemberExpression(m) => Some(&m.object),
                AssignmentTarget::PrivateFieldExpression(m) => Some(&m.object),
                _ => None,
            };
            if let Some(object) = object {
                let t = self.check_expression_cached(func.file, object);
                return Some(self.get_widened_type(t));
            }
        }
        None
    }

    /// `getThisTypeOfObjectLiteralFromContextualType`: a `ThisType<T>`
    /// marker in the contextual type of the literal or of one it is a
    /// property of.
    fn this_type_of_object_literal_from_contextual_type(&mut self, f: FileId, literal: NodeId, contextual: Option<TypeId>) -> Option<TypeId> {
        let mut literal = literal;
        let mut t = contextual;
        while let Some(c) = t {
            if let Some(this) = self.this_type_from_contextual_type(c) {
                return Some(this);
            }
            let nodes = self.sem(f).nodes();
            let parent = nodes.parent_id(literal);
            if !matches!(nodes.kind(parent), AstKind::ObjectProperty(p) if p.kind == PropertyKind::Init && !p.method) {
                break;
            }
            literal = nodes.parent_id(parent);
            t = self.get_apparent_type_of_contextual_type(f, literal, crate::contextual::ContextFlags::NONE);
        }
        None
    }

    /// `getThisTypeFromContextualType`.
    fn this_type_from_contextual_type(&mut self, t: TypeId) -> Option<TypeId> {
        self.map_type_opt(
            t,
            &mut |c, t| {
                if c.flags(t).intersects(TypeFlags::INTERSECTION) {
                    return c.ty(t).types().to_vec().into_iter().find_map(|m| c.this_type_argument(m));
                }
                c.this_type_argument(t)
            },
            false,
        )
    }

    /// `getThisTypeArgument`: `T` of a `ThisType<T>`.
    fn this_type_argument(&self, t: TypeId) -> Option<TypeId> {
        let TypeData::Object(ObjectKind::Reference { target, args }) = &self.ty(t).data else { return None };
        let symbol = self.ty(*target).symbol?;
        (self.global_symbol("ThisType") == Some(symbol)).then(|| args.first().copied()).flatten()
    }

    fn check_expression_cached_object(&mut self, f: FileId, o: &'a ObjectExpression<'a>) -> TypeId {
        let key = Self::decl(f, o.node_id());
        if let Some(t) = self.node_types.get(&key) {
            return *t;
        }
        let t = self.check_object_literal(f, o, crate::expr::CheckMode::NORMAL);
        self.node_types.insert(key, t);
        t
    }
}

/// Whether `child` is the computed key of a member `kind` is.
pub(crate) fn is_computed_key_of(kind: &AstKind<'_>, child: NodeId) -> bool {
    let key = match kind {
        AstKind::MethodDefinition(m) if m.computed => &m.key,
        AstKind::PropertyDefinition(p) if p.computed => &p.key,
        AstKind::AccessorProperty(p) if p.computed => &p.key,
        AstKind::ObjectProperty(p) if p.computed => &p.key,
        _ => return false,
    };
    key.as_expression().is_some_and(|e| e.node_id() == child)
}
