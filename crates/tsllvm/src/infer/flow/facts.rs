//! What each flow node of a file says about references, worked out once per
//! file: the reference an assignment writes, and the references a test reads,
//! which are the only ones it can narrow. A walk compares these as integers
//! at every node it passes.

use std::rc::Rc;

use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use super::refs::RefId;
use super::{Flow, FlowId, Graph, Target};
use crate::infer::Infer;

/// The antecedent of a node that is not one antecedent and a fact.
pub(in crate::infer) const NOT_LINEAR: FlowId = FlowId::MAX;

/// A reference's bit in a node's bloom.
pub(in crate::infer) fn bit(r: RefId) -> u64 {
    1 << (r % 64)
}

#[derive(Default)]
pub(in crate::infer) struct Facts {
    /// What an assignment writes.
    pub written: Option<RefId>,
    /// The store goes through a computed key, so it writes everything under
    /// `written` rather than `written` itself.
    pub anywhere: bool,
    /// Every reference a test reads, through any `const` holding a test that
    /// it names.
    pub reads: Vec<RefId>,
}

/// Every node's facts in one file, and what the file's tests and stores
/// touch: a reference none of them touches holds what it was declared.
pub(in crate::infer) struct FileFacts {
    pub nodes: Vec<Facts>,
    /// For a node with one antecedent and nothing else to it (an assignment,
    /// a test, a call), that antecedent and a bloom of the references the
    /// node writes the root of or reads. A walk whose reference's bits are
    /// not in it passes the node without looking at it.
    pub skip: Vec<(FlowId, u64)>,
    pub tested: HashSet<RefId>,
    pub written: HashSet<RefId>,
    /// The bases of stores through a computed key.
    pub anywhere: Vec<RefId>,
    /// The call statements each reference is an argument of, which narrow
    /// it where the callee is an `asserts` guard. That is known once the
    /// call is typed, so it is asked at the read.
    pub called: HashMap<RefId, Vec<FlowId>>,
}

impl<'a> Infer<'a> {
    pub(in crate::infer) fn file_facts(&mut self, g: &Graph<'a>) -> Rc<FileFacts> {
        let file = self.file as usize;
        if let Some(Some(r)) = self.flow_facts.get(file) {
            return Rc::clone(r);
        }
        let mut all = FileFacts {
            nodes: Vec::with_capacity(g.nodes.len()),
            skip: Vec::with_capacity(g.nodes.len()),
            tested: HashSet::default(),
            written: HashSet::default(),
            anywhere: Vec::new(),
            called: HashMap::default(),
        };
        for i in 0..g.nodes.len() {
            let f = i as FlowId;
            let facts = self.node_facts(g, f);
            match g.node(f) {
                Flow::Cond { .. } | Flow::Switch { .. } => all.tested.extend(facts.reads.iter().copied()),
                Flow::Call { .. } => {
                    for r in &facts.reads {
                        all.called.entry(*r).or_default().push(f);
                    }
                }
                Flow::Assign { .. } | Flow::Tested { .. } => {
                    if let Flow::Assign { source: super::Source::Value(e), .. } = g.node(f) {
                        self.flow_stored.insert(e.node_id());
                    }
                    if let Some(w) = facts.written {
                        if facts.anywhere {
                            all.anywhere.push(w);
                        } else {
                            all.written.insert(w);
                        }
                    }
                }
                _ => {}
            }
            let prev = match g.node(f) {
                Flow::Assign { prev, .. }
                | Flow::Cond { prev, .. }
                | Flow::Tested { prev, .. }
                | Flow::Switch { prev, .. }
                | Flow::Call { prev, .. } => *prev,
                _ => NOT_LINEAR,
            };
            let mut bloom = 0u64;
            if let Some(w) = facts.written {
                bloom |= bit(self.flow_refs.root(w));
            }
            for r in &facts.reads {
                bloom |= bit(*r);
            }
            all.skip.push((prev, bloom));
            all.nodes.push(facts);
        }
        let r = Rc::new(all);
        if self.flow_facts.len() <= file {
            self.flow_facts.resize_with(file + 1, || None);
        }
        self.flow_facts[file] = Some(Rc::clone(&r));
        r
    }

    fn node_facts(&mut self, g: &Graph<'a>, at: FlowId) -> Facts {
        let mut facts = Facts::default();
        match g.node(at) {
            Flow::Assign { target, .. } | Flow::Tested { target, .. } => {
                let written = match target {
                    Target::Name(id) => self.sym_of(id).map(|s| format!("v{}", s.index())),
                    Target::Binding(b) => self.binding_sym(b).map(|s| format!("v{}", self.a.aliased(s).index())),
                    Target::Member(m) => match m {
                        MemberExpression::StaticMemberExpression(s) => self.member_key(s),
                        MemberExpression::PrivateFieldExpression(p) => self.private_key(p),
                        MemberExpression::ComputedMemberExpression(c) => {
                            facts.anywhere = true;
                            self.path_key(&c.object)
                        }
                    },
                };
                facts.written = written.map(|w| self.flow_refs.intern(&w));
            }
            Flow::Cond { test, .. } => self.reads_of(g, test, &mut facts.reads, 0),
            Flow::Switch { stmt, .. } => self.reads_of(g, &stmt.discriminant, &mut facts.reads, 0),
            Flow::Call { call, .. } => {
                self.reads_of(g, &call.callee, &mut facts.reads, 0);
                for a in call.arguments.iter().filter_map(|a| a.as_expression()) {
                    self.reads_of(g, a, &mut facts.reads, 0);
                }
            }
            _ => {}
        }
        facts
    }

    fn reads_of(&mut self, g: &Graph<'a>, test: &'a Expression<'a>, out: &mut Vec<RefId>, depth: u32) {
        let mut paths = Vec::new();
        let mut aliases = Vec::new();
        Find { inf: self, g, paths: &mut paths, aliases: &mut aliases }.visit_expression(test);
        for p in paths {
            let id = self.flow_refs.intern(&p);
            if !out.contains(&id) {
                out.push(id);
            }
        }
        if depth < 8 {
            for a in aliases {
                self.reads_of(g, a, out, depth + 1);
            }
        }
    }
}

struct Find<'s, 'i> {
    inf: &'s Infer<'i>,
    g: &'s Graph<'i>,
    paths: &'s mut Vec<String>,
    aliases: &'s mut Vec<&'i Expression<'i>>,
}

impl<'i> Visit<'i> for Find<'_, 'i> {
    fn visit_expression(&mut self, e: &Expression<'i>) {
        if matches!(
            e,
            Expression::Identifier(_)
                | Expression::ThisExpression(_)
                | Expression::StaticMemberExpression(_)
                | Expression::PrivateFieldExpression(_)
                | Expression::ComputedMemberExpression(_)
                | Expression::ChainExpression(_)
        ) && let Some(k) = self.inf.path_key(e).or_else(|| literal_element_key(self.inf, e))
            && !self.paths.contains(&k)
        {
            self.paths.push(k);
        }
        oxc_ast_visit::walk::walk_expression(self, e);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'i>) {
        let scoping = self.inf.sem().scoping();
        if let Some(local) = id.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id())
            && let Some(init) = self.g.aliases.get(&local)
        {
            self.aliases.push(init);
        }
    }
}

/// `o[0]` and `o["k"]` keyed as an element whatever `o` was typed, a test's
/// paths being gathered before every object in the file is.
fn literal_element_key(inf: &Infer<'_>, e: &Expression<'_>) -> Option<String> {
    let m = match e {
        Expression::ComputedMemberExpression(m) => m,
        Expression::ChainExpression(c) => match &c.expression {
            ChainElement::ComputedMemberExpression(m) => m,
            _ => return None,
        },
        _ => return None,
    };
    let key = match m.expression.without_parentheses() {
        Expression::NumericLiteral(n) if n.value >= 0.0 && n.value.fract() == 0.0 => format!("{}", n.value as u64),
        Expression::StringLiteral(l) => l.value.to_string(),
        _ => return None,
    };
    Some(format!("{}.{key}", inf.path_key(&m.object)?))
}
