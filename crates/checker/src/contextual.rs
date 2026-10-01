//! `getContextualType` and what reads it: the type a position expects of
//! the expression in it, which is how an arrow's parameters are typed from
//! the call it is passed to and a literal keeps its literal type where a
//! literal is wanted.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;

use crate::checker::Checker;
use crate::symbol::{Decl, FileId};
use crate::types::*;

impl<'a> Checker<'a> {
    pub fn get_contextual_type(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        let nodes = self.sem(f).nodes();
        let parent = nodes.parent_id(node);
        if parent == node {
            return None;
        }
        match nodes.kind(parent) {
            AstKind::VariableDeclarator(v) => {
                let a = v.type_annotation.as_ref()?;
                Some(self.get_type_from_type_node(f, &a.type_annotation))
            }
            AstKind::ParenthesizedExpression(_) => self.get_contextual_type(f, parent),
            AstKind::TSAsExpression(a) => {
                if is_const(&a.type_annotation) {
                    None
                } else {
                    Some(self.get_type_from_type_node(f, &a.type_annotation))
                }
            }
            AstKind::TSTypeAssertion(a) => Some(self.get_type_from_type_node(f, &a.type_annotation)),
            AstKind::TSSatisfiesExpression(s) => Some(self.get_type_from_type_node(f, &s.type_annotation)),
            AstKind::PropertyDefinition(p) => {
                let a = p.type_annotation.as_ref()?;
                Some(self.get_type_from_type_node(f, &a.type_annotation))
            }
            AstKind::FormalParameter(p) => {
                let a = p.type_annotation.as_ref()?;
                Some(self.get_type_from_type_node(f, &a.type_annotation))
            }
            AstKind::ArrayExpression(arr) => {
                let ctx = self.get_contextual_type(f, parent)?;
                let index = arr.elements.iter().position(|e| match e {
                    ArrayExpressionElement::SpreadElement(s) => s.node_id() == node,
                    other => other.as_expression().is_some_and(|x| x.node_id() == node),
                })?;
                self.contextual_element_type(ctx, index)
            }
            AstKind::ObjectProperty(p) => {
                if p.value.node_id() != node {
                    return None;
                }
                let object = nodes.parent_id(parent);
                let ctx = self.get_contextual_type(f, object)?;
                let name = crate::binder::property_key_name(&p.key)?;
                self.contextual_property_type(ctx, &name)
            }
            AstKind::ReturnStatement(_) => {
                let func = self.enclosing_function(f, parent)?;
                self.contextual_return_type(func)
            }
            AstKind::ArrowFunctionExpression(a) if !matches!(a.body, ArrowFunctionBody::FunctionBody(_)) => {
                self.contextual_return_type(Self::decl(f, parent))
            }
            AstKind::FunctionBody(_) => {
                let grand = nodes.parent_id(parent);
                if let AstKind::ArrowFunctionExpression(_) = nodes.kind(grand) {
                    return self.contextual_return_type(Self::decl(f, grand));
                }
                None
            }
            AstKind::CallExpression(c) => {
                let index = c.arguments.iter().position(|a| argument_node(a) == Some(node))?;
                self.contextual_argument_type(f, parent, index)
            }
            AstKind::NewExpression(c) => {
                let index = c.arguments.iter().position(|a| argument_node(a) == Some(node))?;
                self.contextual_argument_type(f, parent, index)
            }
            AstKind::AssignmentExpression(a) if a.right.node_id() == node => {
                Some(self.node_types.get(&Self::decl(f, a.left.node_id())).copied().unwrap_or(self.any))
            }
            AstKind::ConditionalExpression(c) if c.test.node_id() != node => self.get_contextual_type(f, parent),
            AstKind::LogicalExpression(l) if l.right.node_id() == node => self.get_contextual_type(f, parent),
            AstKind::SpreadElement(_) => {
                let ctx = self.get_contextual_type(f, parent)?;
                Some(ctx)
            }
            _ => None,
        }
    }

    /// The function a node is in, by its declaration.
    fn enclosing_function(&self, f: FileId, node: NodeId) -> Option<Decl> {
        let nodes = self.sem(f).nodes();
        for anc in nodes.ancestor_ids(node) {
            match nodes.kind(anc) {
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => return Some(Self::decl(f, anc)),
                _ => {}
            }
        }
        None
    }

    /// The type a function's returns are held to: its annotation, or its
    /// contextual signature's return.
    pub(crate) fn contextual_return_type(&mut self, func: Decl) -> Option<TypeId> {
        match self.kind(func) {
            AstKind::Function(fun) => {
                if let Some(r) = &fun.return_type {
                    return Some(self.get_type_from_type_node(func.file, &r.type_annotation));
                }
            }
            AstKind::ArrowFunctionExpression(a) => {
                if let Some(r) = &a.return_type {
                    return Some(self.get_type_from_type_node(func.file, &r.type_annotation));
                }
            }
            _ => {}
        }
        let sig = self.contextual_signature(func)?;
        let r = self.return_type_of_signature(sig);
        Some(r)
    }

    /// `getContextualSignature`: the one call signature of the type the
    /// function expression's position expects.
    pub(crate) fn contextual_signature(&mut self, func: Decl) -> Option<SignatureId> {
        let node = match self.kind(func) {
            AstKind::Function(_) => {
                // A method of an object literal is its property's value.
                let nodes = self.sem(func.file).nodes();
                match nodes.parent_kind(func.node) {
                    AstKind::ObjectProperty(_) => func.node,
                    _ => func.node,
                }
            }
            _ => func.node,
        };
        let t = self.get_contextual_type(func.file, node)?;
        let t = self.get_non_nullable_type(t);
        let apparent = self.apparent_type(t);
        if self.flags(apparent).intersects(TypeFlags::UNION) {
            let members = self.ty(apparent).types().to_vec();
            let mut found = None;
            for m in members {
                let r = self.resolve_structured_type_members(m);
                if r.call_signatures.len() == 1 {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(r.call_signatures[0]);
                }
            }
            return found;
        }
        let r = self.resolve_structured_type_members(apparent);
        if r.call_signatures.len() == 1 { Some(r.call_signatures[0]) } else { None }
    }

    /// The type an unannotated parameter takes from its function's
    /// contextual signature (`getContextuallyTypedParameterType`).
    pub(crate) fn contextual_parameter_type(&mut self, param: Decl) -> Option<TypeId> {
        let nodes = self.sem(param.file).nodes();
        let params = nodes.parent_id(param.node);
        let AstKind::FormalParameters(list) = nodes.kind(params) else { return None };
        let func = nodes.parent_id(params);
        let index = list.items.iter().position(|p| p.node_id() == param.node)?;
        let sig = self.contextual_signature(Self::decl(param.file, func))?;
        self.signature_parameter_type(sig, index)
    }

    /// The type a signature expects at argument position `i`, a rest
    /// parameter's element past the fixed ones.
    pub fn signature_parameter_type(&mut self, sig: SignatureId, i: usize) -> Option<TypeId> {
        let s = self.signature(sig).clone();
        let n = s.parameters.len();
        if s.has_rest && n > 0 && i + 1 >= n {
            let rest = self.get_type_of_symbol(s.parameters[n - 1]);
            return Some(self.array_element_type(rest).unwrap_or(rest));
        }
        let p = *s.parameters.get(i)?;
        let t = self.get_type_of_symbol(p);
        Some(t)
    }

    fn contextual_element_type(&mut self, ctx: TypeId, index: usize) -> Option<TypeId> {
        let ctx = self.get_non_nullable_type(ctx);
        if let TypeData::Object(ObjectKind::Reference { target, args }) = self.ty(ctx).data.clone() {
            if let TypeData::Object(ObjectKind::TupleTarget { element_flags, .. }) = self.ty(target).data.clone() {
                if let Some(t) = args.get(index) {
                    return Some(*t);
                }
                if element_flags.last().is_some_and(|f| f.intersects(ElementFlags::REST)) {
                    return args.last().copied();
                }
                return None;
            }
            if let Some(e) = self.array_element_type(ctx) {
                return Some(e);
            }
        }
        if self.flags(ctx).intersects(TypeFlags::UNION) {
            let members = self.ty(ctx).types().to_vec();
            let parts: Vec<TypeId> = members.iter().filter_map(|m| self.contextual_element_type(*m, index)).collect();
            return if parts.is_empty() { None } else { Some(self.get_union_type(&parts)) };
        }
        let name = index.to_string();
        self.contextual_property_type(ctx, &name)
    }

    fn contextual_property_type(&mut self, ctx: TypeId, name: &str) -> Option<TypeId> {
        let ctx = self.get_non_nullable_type(ctx);
        if self.flags(ctx).intersects(TypeFlags::UNION) {
            let members = self.ty(ctx).types().to_vec();
            let parts: Vec<TypeId> = members.iter().filter_map(|m| self.contextual_property_type(*m, name)).collect();
            return if parts.is_empty() { None } else { Some(self.get_union_type(&parts)) };
        }
        if !self.flags(ctx).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) {
            return None;
        }
        if let Some(p) = self.get_property_of_type(ctx, name) {
            return Some(self.get_type_of_symbol(p));
        }
        let r = self.resolve_structured_type_members(ctx);
        r.index_infos.iter().find(|i| i.key == self.string).map(|i| i.value)
    }

    /// `isConstContext`: inside `as const`, through the literals around it.
    pub fn is_const_context(&mut self, f: FileId, node: NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        let parent = nodes.parent_id(node);
        if parent == node {
            return false;
        }
        match nodes.kind(parent) {
            AstKind::TSAsExpression(a) => is_const(&a.type_annotation),
            AstKind::TSTypeAssertion(a) => is_const(&a.type_annotation),
            AstKind::ParenthesizedExpression(_) | AstKind::ArrayExpression(_) | AstKind::SpreadElement(_) => {
                self.is_const_context(f, parent)
            }
            AstKind::ObjectProperty(p) if p.value.node_id() == node => {
                let object = nodes.parent_id(parent);
                self.is_const_context(f, object)
            }
            _ => false,
        }
    }
}

fn is_const(t: &TSType<'_>) -> bool {
    matches!(t, TSType::TSTypeReference(r) if matches!(&r.type_name, TSTypeName::IdentifierReference(i) if i.name == "const"))
}

fn argument_node(a: &Argument<'_>) -> Option<NodeId> {
    match a {
        Argument::SpreadElement(s) => Some(s.node_id()),
        other => other.as_expression().map(GetNode::node_id_of),
    }
}

trait GetNode {
    fn node_id_of(&self) -> NodeId;
}

impl GetNode for Expression<'_> {
    fn node_id_of(&self) -> NodeId {
        self.node_id()
    }
}
