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
    pub(crate) fn check_cross_product_union(&self, types: &[TypeId]) -> bool {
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

impl Checker<'_> {
    /// `templateLiteralTypesDefinitelyUnrelated`: different fixed text at
    /// either end.
    pub(crate) fn template_literal_types_definitely_unrelated(&self, source: TypeId, target: TypeId) -> bool {
        let (TypeData::TemplateLiteral { texts: st, .. }, TypeData::TemplateLiteral { texts: tt, .. }) = (&self.ty(source).data, &self.ty(target).data) else {
            return false;
        };
        let (ss, ts) = (st[0].as_bytes(), tt[0].as_bytes());
        let (se, te) = (st[st.len() - 1].as_bytes(), tt[tt.len() - 1].as_bytes());
        let start = ss.len().min(ts.len());
        let end = se.len().min(te.len());
        let source_suffix = &se[se.len() - end..];
        let target_suffix = &te[te.len() - end..];
        ss[..start] != ts[..start] || source_suffix != target_suffix
    }

    /// `isTypeMatchedByTemplateLiteralType`.
    pub(crate) fn is_type_matched_by_template_literal_type(&mut self, source: TypeId, target: TypeId, compare: &mut dyn FnMut(&mut Self, TypeId, TypeId) -> u8) -> bool {
        let TypeData::TemplateLiteral { types, .. } = self.ty(target).data.clone() else { return false };
        let Some(inferences) = self.infer_types_from_template_literal_type(source, target) else { return false };
        for (i, inference) in inferences.into_iter().enumerate() {
            if !self.is_valid_type_for_template_literal_placeholder(inference, types[i], compare) {
                return false;
            }
        }
        true
    }

    /// `inferTypesFromTemplateLiteralType`.
    pub(crate) fn infer_types_from_template_literal_type(&mut self, source: TypeId, target: TypeId) -> Option<Vec<TypeId>> {
        let TypeData::TemplateLiteral { texts: target_texts, types: target_types } = self.ty(target).data.clone() else { return None };
        match self.ty(source).data.clone() {
            TypeData::Literal { value: Literal::Str(s), .. } => self.infer_from_literal_parts_to_template_literal(&[s], &[], &target_texts),
            TypeData::TemplateLiteral { texts, types } => {
                if texts == target_texts {
                    let mut out = Vec::with_capacity(types.len());
                    for (i, s) in types.iter().enumerate() {
                        let sc = self.base_constraint_or_type(*s);
                        let tc = self.base_constraint_or_type(target_types[i]);
                        out.push(if self.is_type_assignable_to(sc, tc) { *s } else { self.string_like_type_for_type(*s) });
                    }
                    return Some(out);
                }
                self.infer_from_literal_parts_to_template_literal(&texts, &types, &target_texts)
            }
            _ => None,
        }
    }

    /// `inferFromLiteralPartsToTemplateLiteral`: the source's text and type
    /// parts matched against the target's delimiters, each placeholder
    /// inferred as the string or template literal between two matches.
    fn infer_from_literal_parts_to_template_literal(&mut self, source_texts: &[String], source_types: &[TypeId], target_texts: &[String]) -> Option<Vec<TypeId>> {
        let last_source = source_texts.len() - 1;
        let source_start = &source_texts[0];
        let source_end = &source_texts[last_source];
        let last_target = target_texts.len() - 1;
        let target_start = &target_texts[0];
        let target_end = &target_texts[last_target];
        if (last_source == 0 && source_start.len() < target_start.len() + target_end.len())
            || !source_start.starts_with(target_start.as_str())
            || !source_end.ends_with(target_end.as_str())
        {
            return None;
        }
        let remaining_end = source_end[..source_end.len() - target_end.len()].to_string();
        let source_text = |index: usize| if index < last_source { source_texts[index].clone() } else { remaining_end.clone() };
        let mut seg = 0usize;
        let mut pos = target_start.len();
        let mut matches = Vec::new();
        let mut add_match = |c: &mut Self, seg: &mut usize, pos: &mut usize, s: usize, p: usize| {
            let t = if s == *seg {
                let text = source_text(s);
                c.get_literal_type(Literal::Str(text[*pos..p].to_string()))
            } else {
                let mut texts = Vec::with_capacity(s - *seg + 1);
                texts.push(source_texts[*seg][*pos..].to_string());
                texts.extend(source_texts[*seg + 1..s].iter().cloned());
                texts.push(source_text(s)[..p].to_string());
                c.get_template_literal_type(texts, source_types[*seg..s].to_vec())
            };
            matches.push(t);
            *seg = s;
            *pos = p;
        };
        for delim in &target_texts[1..last_target] {
            if !delim.is_empty() {
                let mut s = seg;
                let mut p = pos;
                loop {
                    if let Some(d) = source_text(s)[p..].find(delim.as_str()) {
                        p += d;
                        break;
                    }
                    s += 1;
                    if s == source_texts.len() {
                        return None;
                    }
                    p = 0;
                }
                add_match(self, &mut seg, &mut pos, s, p);
                pos += delim.len();
            } else {
                let text = source_text(seg);
                if pos < text.len() {
                    let size = text[pos..].chars().next().map_or(1, char::len_utf8);
                    let (s, p) = (seg, pos + size);
                    add_match(self, &mut seg, &mut pos, s, p);
                } else if seg < last_source {
                    let s = seg + 1;
                    add_match(self, &mut seg, &mut pos, s, 0);
                } else {
                    return None;
                }
            }
        }
        let end = source_text(last_source).len();
        add_match(self, &mut seg, &mut pos, last_source, end);
        Some(matches)
    }

    /// `getStringLikeTypeForType`.
    pub(crate) fn string_like_type_for_type(&mut self, t: TypeId) -> TypeId {
        if self.flags(t).intersects(TypeFlags::ANY | TypeFlags::STRING_LIKE) {
            return t;
        }
        self.get_template_literal_type(vec![String::new(), String::new()], vec![t])
    }

    /// `isValidTypeForTemplateLiteralPlaceholder`.
    pub(crate) fn is_valid_type_for_template_literal_placeholder(&mut self, source: TypeId, target: TypeId, compare: &mut dyn FnMut(&mut Self, TypeId, TypeId) -> u8) -> bool {
        let tf = self.flags(target);
        if tf.intersects(TypeFlags::INTERSECTION) {
            for t in self.ty(target).types().to_vec() {
                if t != self.empty_object && !self.is_valid_type_for_template_literal_placeholder(source, t, compare) {
                    return false;
                }
            }
            return true;
        }
        if tf.intersects(TypeFlags::STRING) || compare(self, source, target) != crate::relater::FALSE {
            return true;
        }
        match self.ty(source).data.clone() {
            TypeData::Literal { value: Literal::Str(value), .. } => {
                (tf.intersects(TypeFlags::NUMBER) && crate::jsnum::is_valid_number_string(&value, false))
                    || (tf.intersects(TypeFlags::BIG_INT) && crate::jsnum::is_valid_big_int_string(&value, false))
                    || (tf.intersects(TypeFlags::BOOLEAN_LITERAL | TypeFlags::NULLABLE) && value == self.intrinsic_name(target))
                    || (tf.intersects(TypeFlags::STRING_MAPPING) && self.is_member_of_string_mapping(source, target))
                    || (tf.intersects(TypeFlags::TEMPLATE_LITERAL) && self.is_type_matched_by_template_literal_type(source, target, compare))
            }
            TypeData::TemplateLiteral { texts, types } => {
                texts.len() == 2 && texts[0].is_empty() && texts[1].is_empty() && compare(self, types[0], target) != crate::relater::FALSE
            }
            _ => false,
        }
    }

    /// `intrinsicName`, which for `true` and `false` is the literal's text.
    fn intrinsic_name(&self, t: TypeId) -> String {
        match &self.ty(t).data {
            TypeData::Intrinsic { name } => (*name).to_string(),
            TypeData::Literal { value: Literal::Bool(b), .. } => b.to_string(),
            _ => String::new(),
        }
    }

    /// `isMemberOfStringMapping`.
    pub(crate) fn is_member_of_string_mapping(&mut self, source: TypeId, target: TypeId) -> bool {
        let tf = self.flags(target);
        if tf.intersects(TypeFlags::ANY) {
            return true;
        }
        if tf.intersects(TypeFlags::STRING | TypeFlags::TEMPLATE_LITERAL) {
            return self.is_type_assignable_to(source, target);
        }
        if tf.intersects(TypeFlags::STRING_MAPPING) {
            let (mapped, inner) = self.apply_target_string_mapping_to_source(source, target);
            return mapped == source && self.is_member_of_string_mapping(source, inner);
        }
        false
    }

    /// `applyTargetStringMappingToSource`.
    fn apply_target_string_mapping_to_source(&mut self, source: TypeId, target: TypeId) -> (TypeId, TypeId) {
        let TypeData::StringMapping { symbol, target: mut inner } = self.ty(target).data.clone() else { return (source, target) };
        let mut source = source;
        if self.flags(inner).intersects(TypeFlags::STRING_MAPPING) {
            (source, inner) = self.apply_target_string_mapping_to_source(source, inner);
        }
        (self.get_string_mapping_type(symbol, source), inner)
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
