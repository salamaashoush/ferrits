use crate::api::{self, Lit, Lower};
use oxc_ast::ast::*;
use oxc_semantic::Semantic;
use oxc_syntax::{
    operator::{BinaryOperator, LogicalOperator, UnaryOperator},
    symbol::SymbolId,
};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Copy, Debug)]
pub enum Field {
    Arch,
    Os,
    Environment,
    Abi,
    Vendor,
    PointerWidth,
    Endian,
    Platform,
    NodeArch,
    Debug,
    Threads,
}

#[derive(Clone, Debug)]
pub struct Compilation {
    pub target: crate::target::Description,
    pub debug: bool,
    pub features: crate::features::Graph,
    pub cpu: crate::cpu::Config,
}

impl Compilation {
    pub fn cache_identity(
        &self,
        opts: &crate::options::Options,
        build: &crate::config::Build,
    ) -> String {
        let backend = (
            &opts.opt,
            opts.lto,
            &opts.linker,
            opts.pie,
            &opts.cflags,
            &opts.ldflags,
            opts.fast_math,
            opts.strict_f64,
            opts.unchecked_index,
            &opts.icu,
            opts.fips_module,
        );
        let instrumentation = (opts.rc_check, opts.sanitize, opts.tsan, opts.stats);
        format!(
            "{:?};{};{:?};{};{build:?};{backend:?};{instrumentation:?}",
            self.target,
            self.debug,
            self.features,
            self.cpu.identity()
        )
    }

    pub fn resolve(
        target: crate::target::Description,
        opts: &crate::options::Options,
        config: &crate::config::Config,
        entry: &Path,
        resolve: impl FnMut(&Path, &str) -> Result<std::path::PathBuf, String>,
    ) -> Result<Self, String> {
        let cpu = crate::cpu::Config::resolve(opts, &config.build, &target)?;
        cpu.validate_options()?;
        let features =
            crate::features::Graph::resolve(config, entry, opts, target.environment, resolve)?;
        Ok(Self {
            target,
            debug: !opts.release,
            features,
            cpu,
        })
    }

    pub fn value(&self, field: Field) -> Lit {
        match field {
            Field::Arch => Lit::Str(self.target.arch),
            Field::Os => Lit::Str(self.target.os),
            Field::Environment => Lit::Str(self.target.environment),
            Field::Abi => Lit::Str(self.target.abi),
            Field::Vendor => Lit::Str(self.target.vendor),
            Field::PointerWidth => Lit::Int((self.target.layout.ptr_bytes * 8) as i64),
            Field::Endian => Lit::Str("little"),
            Field::Debug => Lit::Bool(self.debug),
            Field::Threads => Lit::Bool(self.target.threads),
            Field::Platform => Lit::Str(if self.target.layout.wasm {
                "wasi"
            } else if self.target.os == "macos" {
                "darwin"
            } else {
                self.target.os
            }),
            Field::NodeArch => Lit::Str(match self.target.arch {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                a => a,
            }),
        }
    }

    pub fn query(
        &self,
        kind: Query,
        file: &Path,
        call: &CallExpression<'_>,
    ) -> Result<bool, String> {
        let [Argument::StringLiteral(name)] = call.arguments.as_slice() else {
            return Err(format!(
                "{} requires exactly one string literal",
                kind.name()
            ));
        };
        match kind {
            Query::Feature => self.features.feature(file, name.value.as_str()),
            Query::Cpu => self.cpu.has_feature(name.value.as_str()),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Query {
    Feature,
    Cpu,
}

impl Query {
    pub fn name(self) -> &'static str {
        match self {
            Self::Feature => "build.feature",
            Self::Cpu => "build.target.hasFeature",
        }
    }
}

#[derive(Default)]
pub struct Bindings(BTreeMap<SymbolId, String>);

impl Bindings {
    pub fn new(program: &Program<'_>, semantic: &Semantic<'_>) -> Self {
        let mut out = Self::imports(program);
        // A `const` bound to a module or a member of one names it, as an
        // import does: `const proc = globalThis.process`, then
        // `typeof proc?.on`. A `const` is never assigned, so the name is that
        // path wherever it is read.
        for node in semantic.nodes().iter() {
            let oxc_ast::AstKind::VariableDeclaration(v) = node.kind() else { continue };
            if v.kind != VariableDeclarationKind::Const {
                continue;
            }
            for d in &v.declarations {
                let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else { continue };
                let (Some(symbol), Some(path)) = (id.symbol_id.get(), out.path_of(init, semantic)) else { continue };
                out.0.insert(symbol, path);
            }
        }
        out
    }

    /// The module path an expression reads, where it reads one: a module
    /// global, an import or a `const` already bound to one, and members of
    /// those.
    fn path_of(&self, e: &Expression<'_>, semantic: &Semantic<'_>) -> Option<String> {
        match e.without_parentheses() {
            Expression::Identifier(r) => {
                let symbol = r.reference_id.get().and_then(|id| semantic.scoping().get_reference(id).symbol_id());
                match symbol {
                    Some(s) => self.0.get(&s).cloned(),
                    None => crate::infer::global_module(r.name.as_str()).map(String::from),
                }
            }
            Expression::StaticMemberExpression(m) => self.member_path_of(&m.object, m.property.name.as_str(), semantic),
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => self.member_path_of(&m.object, m.property.name.as_str(), semantic),
                _ => None,
            },
            _ => None,
        }
    }

    fn member_path_of(&self, object: &Expression<'_>, name: &str, semantic: &Semantic<'_>) -> Option<String> {
        match object.without_parentheses() {
            Expression::Identifier(g)
                if matches!(g.name.as_str(), "globalThis" | "global")
                    && g.reference_id.get().and_then(|id| semantic.scoping().get_reference(id).symbol_id()).is_none() =>
            {
                crate::infer::global_module(name)
                    .map(String::from)
                    .or_else(|| api::global_typeof(name).map(|_| name.to_string()))
            }
            object => Some(format!("{}.{name}", self.path_of(object, semantic)?)),
        }
    }

    fn imports(program: &Program<'_>) -> Self {
        let mut out = Self::default();
        for stmt in &program.body {
            let Statement::ImportDeclaration(import) = stmt else {
                continue;
            };
            if import.import_kind.is_type() {
                continue;
            }
            let Some(module) = api::normalise(import.source.value.as_str()) else {
                continue;
            };
            for spec in import.specifiers.iter().flatten() {
                let (local, name) = match spec {
                    ImportDeclarationSpecifier::ImportSpecifier(s) if !s.import_kind.is_type() => {
                        (&s.local, format!("{module}.{}", s.imported.name()))
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                        (&s.local, module.to_string())
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                        (&s.local, module.to_string())
                    }
                    _ => continue,
                };
                if let Some(id) = local.symbol_id.get() {
                    out.0.insert(id, name);
                }
            }
        }
        out
    }
}

pub struct Eval<'s, 'a> {
    pub compilation: &'s Compilation,
    pub file: &'s Path,
    pub semantic: &'s Semantic<'a>,
    pub bindings: &'s Bindings,
}

impl Eval<'_, '_> {
    pub fn query(&self, call: &CallExpression<'_>) -> Result<bool, String> {
        let Some(member) = self.member(&call.callee) else {
            return Err("not a configuration query".into());
        };
        let Lower::Query(kind) = member.lower else {
            return Err("not a configuration query".into());
        };
        self.compilation.query(kind, self.file, call)
    }

    pub fn configuration_type(&self, expression: &Expression<'_>) -> Option<&'static str> {
        let path = self.path(expression)?;
        if path == "Ferrits"
            || (path.starts_with("ferrits:build") && api::surface_name(&path).is_some())
        {
            return Some("object");
        }
        // A built-in module node puts on the global object.
        if crate::infer::global_module(&path).is_some() {
            return Some("object");
        }
        // A builtin's static side: a class where it has a prototype to make
        // instances from, `Buffer`, and a namespace where it has not, `Math`.
        if api::surface_name(&path).is_some() && !path.contains('.') {
            return Some(if api::surface_name(&format!("{path}.prototype")).is_some() { "function" } else { "object" });
        }
        let member = self.member(expression)?;
        // A function of a built-in module, which is a function whatever
        // lowers it: `typeof globalThis.process?.getBuiltinModule`.
        if !member.is_property && api::normalise(member.surface) == Some(member.surface) {
            return Some("function");
        }
        match member.lower {
            Lower::Query(_) => Some("function"),
            Lower::Config(field) => Some(match self.compilation.value(field) {
                Lit::Str(_) => "string",
                Lit::Bool(_) => "boolean",
                Lit::Int(_) | Lit::F64(_) => "number",
                Lit::Undef => "undefined",
            }),
            _ => None,
        }
    }

    pub fn path(&self, e: &Expression<'_>) -> Option<String> {
        match e.without_parentheses() {
            Expression::Identifier(id) => {
                let symbol = id
                    .reference_id
                    .get()
                    .and_then(|r| self.semantic.scoping().get_reference(r).symbol_id());
                if let Some(s) = symbol {
                    if let Some(path) = self.bindings.0.get(&s) {
                        return Some(path.clone());
                    }
                    // Ambient declarations describe globals without creating runtime bindings.
                    if !self.semantic.scoping().symbol_flags(s).is_ambient() {
                        return None;
                    }
                }
                Some(id.name.to_string())
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => Some(Self::member_path(
                    self.path(&m.object)?,
                    m.property.name.as_str(),
                )),
                ChainElement::ComputedMemberExpression(m) => self.computed_path(m),
                _ => None,
            },
            Expression::StaticMemberExpression(m) => Some(Self::member_path(
                self.path(&m.object)?,
                m.property.name.as_str(),
            )),
            Expression::ComputedMemberExpression(m) => self.computed_path(m),
            _ => None,
        }
    }

    fn member_path(base: String, name: &str) -> String {
        if matches!(base.as_str(), "globalThis" | "global") {
            return name.to_string();
        }
        let path = format!("{base}.{name}");
        if path == "Ferrits.build" {
            "ferrits:build".into()
        } else {
            path
        }
    }

    fn computed_path(&self, member: &ComputedMemberExpression<'_>) -> Option<String> {
        let Expression::StringLiteral(key) = member.expression.without_parentheses() else {
            return None;
        };
        let name = key.value.as_str();
        if name.contains('.') {
            return None;
        }
        Some(Self::member_path(self.path(&member.object)?, name))
    }

    pub fn member(&self, e: &Expression<'_>) -> Option<&'static api::Member> {
        let path = self.path(e)?;
        let (surface, name) = path.rsplit_once('.')?;
        api::find(surface, name)
    }

    pub fn value(&self, e: &Expression<'_>) -> Option<Lit> {
        match e.without_parentheses() {
            Expression::StringLiteral(_) => None,
            Expression::ConditionalExpression(c) => self.value(if self.boolean(&c.test)? {
                &c.consequent
            } else {
                &c.alternate
            }),
            Expression::BooleanLiteral(v) => Some(Lit::Bool(v.value)),
            Expression::NumericLiteral(v) => Some(Lit::F64(v.value)),
            Expression::CallExpression(c)
                if self
                    .member(&c.callee)
                    .is_some_and(|m| matches!(m.lower, Lower::Query(_))) =>
            {
                self.query(c).ok().map(Lit::Bool)
            }
            _ => match self.member(e)?.lower {
                Lower::Config(f) => Some(self.compilation.value(f)),
                Lower::Const(v) => Some(v),
                _ => None,
            },
        }
    }

    fn string(&self, e: &Expression<'_>) -> Option<String> {
        match e.without_parentheses() {
            Expression::StringLiteral(s) => Some(s.value.to_string()),
            Expression::ConditionalExpression(c) => self.string(if self.boolean(&c.test)? {
                &c.consequent
            } else {
                &c.alternate
            }),
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::Typeof => self
                .configuration_type(&u.argument)
                .or_else(|| api::global_typeof(&self.path(&u.argument)?))
                .map(str::to_string),
            _ => match self.value(e)? {
                Lit::Str(s) => Some(s.into()),
                _ => None,
            },
        }
    }

    pub fn boolean(&self, e: &Expression<'_>) -> Option<bool> {
        if let Some(value) = self.value(e) {
            return match value {
                Lit::Bool(b) => Some(b),
                Lit::Str(s) => Some(!s.is_empty()),
                Lit::Int(n) => Some(n != 0),
                Lit::F64(n) => Some(n != 0.0 && !n.is_nan()),
                Lit::Undef => Some(false),
            };
        }
        match e.without_parentheses() {
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                self.boolean(&u.argument).map(|v| !v)
            }
            Expression::LogicalExpression(l) => match (l.operator, self.boolean(&l.left)?) {
                (LogicalOperator::And, false) => Some(false),
                (LogicalOperator::Or, true) => Some(true),
                (LogicalOperator::And, true) | (LogicalOperator::Or, false) => {
                    self.boolean(&l.right)
                }
                _ => None,
            },
            Expression::ConditionalExpression(c) => self.boolean(if self.boolean(&c.test)? {
                &c.consequent
            } else {
                &c.alternate
            }),
            Expression::BinaryExpression(b) => {
                if b.operator == BinaryOperator::In {
                    let Expression::StringLiteral(key) = &b.left else {
                        return None;
                    };
                    let path = self.path(&b.right)?;
                    return if matches!(path.as_str(), "globalThis" | "global") {
                        api::global_typeof(key.value.as_str()).map(|s| s != "undefined")
                    } else if path.ends_with(".prototype") {
                        api::surface_has(&path, key.value.as_str())
                    } else {
                        None
                    };
                }
                let equal = match b.operator {
                    BinaryOperator::Equality | BinaryOperator::StrictEquality => true,
                    BinaryOperator::Inequality | BinaryOperator::StrictInequality => false,
                    _ => return None,
                };
                let same = if let (Some(a), Some(b)) = (self.string(&b.left), self.string(&b.right))
                {
                    a == b
                } else {
                    match (self.value(&b.left)?, self.value(&b.right)?) {
                        (Lit::Bool(a), Lit::Bool(b)) => a == b,
                        (Lit::Int(a), Lit::F64(b)) => a as f64 == b,
                        (Lit::F64(a), Lit::Int(b)) => a == b as f64,
                        (Lit::F64(a), Lit::F64(b)) => a == b,
                        (Lit::Int(a), Lit::Int(b)) => a == b,
                        _ => return None,
                    }
                };
                Some(same == equal)
            }
            _ => {
                let path = self.path(e)?;
                if path == "process.versions.node" {
                    return Some(true);
                }
                if path == "Ferrits" {
                    return Some(true);
                }
                if let Some((surface, member)) = path.rsplit_once('.')
                    && let Some(entry) = api::find(surface, member)
                    && !entry.is_property
                {
                    return Some(entry.lower.unbuilt(surface, member).is_none());
                }
                api::global_typeof(&path).map(|t| t != "undefined")
            }
        }
    }
}
