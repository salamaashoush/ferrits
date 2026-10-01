//! Template literal types and the intrinsic string mappings:
//! `getTemplateLiteralType` normalizes `` `a${T}b` `` over unions and
//! literals, and `getStringMappingType` applies `Uppercase` and its kin.

use oxc_ast::ast::*;

use crate::checker::Checker;
use crate::symbol::{FileId, SymbolId};
use crate::types::*;

/// `intrinsicTypeKinds`: the aliases the lib declares as `intrinsic`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntrinsicKind {
    Uppercase,
    Lowercase,
    Capitalize,
    Uncapitalize,
    NoInfer,
}

pub(crate) fn intrinsic_kind(name: &str) -> Option<IntrinsicKind> {
    match name {
        "Uppercase" => Some(IntrinsicKind::Uppercase),
        "Lowercase" => Some(IntrinsicKind::Lowercase),
        "Capitalize" => Some(IntrinsicKind::Capitalize),
        "Uncapitalize" => Some(IntrinsicKind::Uncapitalize),
        "NoInfer" => Some(IntrinsicKind::NoInfer),
        _ => None,
    }
}

impl<'a> Checker<'a> {
    /// `getTypeFromTemplateTypeNode`.
    pub(crate) fn type_from_template_type_node(&mut self, f: FileId, node: &'a TSTemplateLiteralType<'a>) -> TypeId {
        let texts: Vec<String> = node.quasis.iter().map(|q| q.value.cooked.as_ref().map_or_else(|| q.value.raw.to_string(), ToString::to_string)).collect();
        let types: Vec<TypeId> = node.types.iter().map(|t| self.get_type_from_type_node(f, t)).collect();
        self.get_template_literal_type(texts, types)
    }

    /// `getTemplateLiteralType`.
    pub(crate) fn get_template_literal_type(&mut self, texts: Vec<String>, types: Vec<TypeId>) -> TypeId {
        if let Some(i) = types.iter().position(|t| self.flags(*t).intersects(TypeFlags::NEVER | TypeFlags::UNION)) {
            if !self.check_cross_product_union(&types) {
                return self.error;
            }
            let u = types[i];
            return self.map_type(u, |c, t| {
                let mut replaced = types.clone();
                replaced[i] = t;
                c.get_template_literal_type(texts.clone(), replaced)
            });
        }
        if types.contains(&self.wildcard) {
            return self.wildcard;
        }
        let mut new_types = Vec::new();
        let mut new_texts = Vec::new();
        let mut text = texts[0].clone();
        if !self.add_template_spans(&texts, &types, &mut text, &mut new_texts, &mut new_types) {
            return self.string;
        }
        if new_types.is_empty() {
            return self.get_literal_type(Literal::Str(text));
        }
        new_texts.push(text);
        if new_texts.iter().all(String::is_empty) {
            if new_types.iter().all(|t| self.flags(*t).intersects(TypeFlags::STRING)) {
                return self.string;
            }
            if new_types.len() == 1 && self.is_pattern_literal_type(new_types[0]) {
                return new_types[0];
            }
        }
        let key = (new_texts.clone(), new_types.clone());
        if let Some(t) = self.generic.template_literals.get(&key) {
            return *t;
        }
        let t = self.add(Type::new(TypeFlags::TEMPLATE_LITERAL, TypeData::TemplateLiteral { texts: new_texts, types: new_types }));
        self.generic.template_literals.insert(key, t);
        t
    }

    fn add_template_spans(&mut self, texts: &[String], types: &[TypeId], text: &mut String, new_texts: &mut Vec<String>, new_types: &mut Vec<TypeId>) -> bool {
        for (i, &t) in types.iter().enumerate() {
            let f = self.flags(t);
            if f.intersects(TypeFlags::LITERAL | TypeFlags::NULL | TypeFlags::UNDEFINED) {
                text.push_str(&self.template_string_for_type(t));
                text.push_str(&texts[i + 1]);
            } else if let TypeData::TemplateLiteral { texts: inner_texts, types: inner_types } = self.ty(t).data.clone() {
                text.push_str(&inner_texts[0]);
                if !self.add_template_spans(&inner_texts, &inner_types, text, new_texts, new_types) {
                    return false;
                }
                text.push_str(&texts[i + 1]);
            } else if self.is_generic_index_type(t) || self.is_pattern_literal_placeholder_type(t) {
                new_types.push(t);
                new_texts.push(std::mem::take(text));
                text.push_str(&texts[i + 1]);
            } else {
                return false;
            }
        }
        true
    }

    /// `checkCrossProductUnion`: a template over unions whose product is too
    /// large is an error rather than a union of a hundred thousand strings.
    fn check_cross_product_union(&self, types: &[TypeId]) -> bool {
        let size: usize = types
            .iter()
            .map(|t| match &self.ty(*t).data {
                TypeData::Union { types, .. } => types.len(),
                _ => {
                    if self.flags(*t).intersects(TypeFlags::NEVER) {
                        0
                    } else {
                        1
                    }
                }
            })
            .product();
        size < 100_000
    }

    /// `getTemplateStringForType`.
    fn template_string_for_type(&self, t: TypeId) -> String {
        match &self.ty(t).data {
            TypeData::Literal { value: Literal::Str(s), .. } => s.clone(),
            TypeData::Literal { value: Literal::Num(bits), .. } => crate::binder::number_name(f64::from_bits(*bits)),
            TypeData::Literal { value: Literal::BigInt(b), .. } => b.clone(),
            TypeData::Literal { value: Literal::Bool(b), .. } => b.to_string(),
            TypeData::Intrinsic { name } => (*name).to_string(),
            _ => String::new(),
        }
    }

    /// `getStringMappingType`.
    pub(crate) fn get_string_mapping_type(&mut self, symbol: SymbolId, t: TypeId) -> TypeId {
        let f = self.flags(t);
        if f.intersects(TypeFlags::UNION | TypeFlags::NEVER) {
            return self.map_type(t, |c, x| c.get_string_mapping_type(symbol, x));
        }
        let kind = intrinsic_kind(&self.symbols.get(symbol).name);
        match self.ty(t).data.clone() {
            TypeData::Literal { value: Literal::Str(s), .. } => {
                let mapped = apply_string_mapping(kind, &s);
                return self.get_literal_type(Literal::Str(mapped));
            }
            TypeData::TemplateLiteral { texts, types } => {
                let (texts, types) = self.apply_template_string_mapping(symbol, kind, texts, types);
                return self.get_template_literal_type(texts, types);
            }
            TypeData::StringMapping { symbol: s, .. } if s == symbol => return t,
            _ => {}
        }
        if f.intersects(TypeFlags::ANY | TypeFlags::STRING | TypeFlags::STRING_MAPPING) || self.is_generic_index_type(t) {
            return self.string_mapping_for_generic_type(symbol, t);
        }
        if self.is_pattern_literal_placeholder_type(t) {
            let inner = self.get_template_literal_type(vec![String::new(), String::new()], vec![t]);
            return self.string_mapping_for_generic_type(symbol, inner);
        }
        t
    }

    fn apply_template_string_mapping(
        &mut self,
        symbol: SymbolId,
        kind: Option<IntrinsicKind>,
        texts: Vec<String>,
        types: Vec<TypeId>,
    ) -> (Vec<String>, Vec<TypeId>) {
        match kind {
            Some(IntrinsicKind::Uppercase | IntrinsicKind::Lowercase) => {
                let texts = texts.iter().map(|t| apply_string_mapping(kind, t)).collect();
                let types = types.iter().map(|t| self.get_string_mapping_type(symbol, *t)).collect();
                (texts, types)
            }
            Some(IntrinsicKind::Capitalize | IntrinsicKind::Uncapitalize) => {
                if !texts[0].is_empty() {
                    let mut texts = texts;
                    texts[0] = apply_string_mapping(kind, &texts[0]);
                    return (texts, types);
                }
                let mut types = types;
                types[0] = self.get_string_mapping_type(symbol, types[0]);
                (texts, types)
            }
            _ => (texts, types),
        }
    }

    fn string_mapping_for_generic_type(&mut self, symbol: SymbolId, t: TypeId) -> TypeId {
        if let Some(r) = self.generic.string_mappings.get(&(symbol, t)) {
            return *r;
        }
        let mut ty = Type::new(TypeFlags::STRING_MAPPING, TypeData::StringMapping { symbol, target: t });
        ty.symbol = Some(symbol);
        let r = self.add(ty);
        self.generic.string_mappings.insert((symbol, t), r);
        r
    }
}

/// `applyStringMapping`, with JavaScript's case mappings.
fn apply_string_mapping(kind: Option<IntrinsicKind>, s: &str) -> String {
    match kind {
        Some(IntrinsicKind::Uppercase) => s.to_uppercase(),
        Some(IntrinsicKind::Lowercase) => s.to_lowercase(),
        Some(IntrinsicKind::Capitalize) => {
            let mut chars = s.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }
        Some(IntrinsicKind::Uncapitalize) => {
            let mut chars = s.chars();
            match chars.next() {
                Some(c) => c.to_lowercase().chain(chars).collect(),
                None => String::new(),
            }
        }
        _ => s.to_string(),
    }
}
