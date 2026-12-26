//! Cross-file analysis of implicit Python protocol implementations.

mod evidence;
mod members;
mod stdlib;

use std::collections::{HashMap, HashSet};

use evidence::Evidence;

use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_text_size::Ranged;

use crate::parse::parse;

pub(super) type Finding = (String, usize, String, String, Option<(String, usize)>);

pub(super) struct Module {
    pub(super) path: String,
    pub(super) name: String,
    pub(super) is_package: bool,
    pub(super) newlines: Vec<usize>,
    pub(super) syntax: ast::ModModule,
}

impl Module {
    pub(super) fn line(&self, node: &impl Ranged) -> usize {
        self.newlines
            .partition_point(|&newline| newline < node.start().to_usize())
            + 1
    }

    fn stdlib(name: &str, source: &str) -> Option<Self> {
        let options =
            ParseOptions::from(Mode::Module).with_target_version(ast::PythonVersion::PY314);
        let parsed = parse_unchecked(source, options).try_into_module()?;
        debug_assert!(parsed.errors().is_empty());
        Some(Self {
            path: String::new(),
            name: name.to_owned(),
            is_package: false,
            newlines: Vec::new(),
            syntax: parsed.into_syntax(),
        })
    }

    fn is_stdlib(&self) -> bool {
        self.path.is_empty()
    }

    fn import_path(&self, import: &ast::StmtImportFrom, name: &str) -> Option<String> {
        let module = import.module.as_ref().map(|name| name.as_str());
        if import.level == 0 {
            return Some(format!("{}.{name}", module?));
        }
        let mut package: Vec<_> = self.name.split('.').collect();
        let climb = import.level as usize - usize::from(self.is_package);
        package.truncate(package.len().checked_sub(climb)?);
        if package.is_empty() || package == [""] {
            return None;
        }
        package.extend(module);
        package.push(name);
        Some(package.join("."))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stdlib {
    None,
    Referenced,
    All,
}

pub(super) fn findings(modules: &[Module], structural: bool, stdlib: Stdlib) -> Vec<Finding> {
    let builtin = if stdlib == Stdlib::None {
        Vec::new()
    } else {
        [("typing", stdlib::TYPING), ("io", stdlib::IO)]
            .into_iter()
            .filter_map(|(name, source)| Module::stdlib(name, source))
            .collect()
    };
    let index = Index::new(modules.iter().chain(&builtin).collect());
    index.findings(structural, stdlib)
}

pub(super) type ScopeId = usize;
type ClassId = usize;

#[derive(Clone)]
enum Binding<'a> {
    Class(ClassId),
    Function(usize),
    Parameter(ScopeId, &'a Expr),
    Import(String),
    Value(&'a Expr),
    Unknown,
}

#[derive(Clone, Copy)]
enum ScopeKind {
    Module,
    Class,
    Function(usize),
}

struct Scope<'a> {
    file: usize,
    parent: Option<ScopeId>,
    prefix: String,
    body: &'a [Stmt],
    kind: ScopeKind,
    bindings: HashMap<&'a str, Binding<'a>>,
}

impl<'a> Scope<'a> {
    fn bind(&mut self, name: &'a str, binding: Binding<'a>) {
        self.bindings
            .entry(name)
            .and_modify(|previous| *previous = Binding::Unknown)
            .or_insert(binding);
    }
}

struct Class<'a> {
    name: String,
    scope: ScopeId,
    body_scope: ScopeId,
    node: &'a ast::StmtClassDef,
}

struct Function<'a> {
    scope: ScopeId,
    body_scope: ScopeId,
    node: &'a ast::StmtFunctionDef,
}

pub(super) struct Index<'a> {
    files: Vec<&'a Module>,
    modules: HashMap<&'a str, Option<ScopeId>>,
    scopes: Vec<Scope<'a>>,
    classes: Vec<Class<'a>>,
    functions: Vec<Function<'a>>,
}

pub(super) enum Symbol<'a> {
    Class(ClassId),
    Function(usize),
    Parameter(ScopeId, &'a Expr),
    Value(ScopeId, &'a Expr),
    Module,
    External(String),
}

// Resolve aliases and re-exports without importing any scanned code. A limit
// bounds circular re-exports as well as very long attribute and alias chains.
const RESOLUTION_LIMIT: usize = 64;

impl<'a> Index<'a> {
    pub(super) fn new(files: Vec<&'a Module>) -> Self {
        let mut index = Self {
            files,
            modules: HashMap::new(),
            scopes: Vec::new(),
            classes: Vec::new(),
            functions: Vec::new(),
        };
        for file in 0..index.files.len() {
            let module = index.files[file];
            let scope = index.add_scope(
                file,
                None,
                String::new(),
                &module.syntax.body,
                ScopeKind::Module,
            );
            if module.is_stdlib() {
                index.modules.entry(&module.name).or_insert(Some(scope));
            } else {
                index
                    .modules
                    .entry(&module.name)
                    .and_modify(|existing| *existing = None)
                    .or_insert(Some(scope));
            }
        }
        index
    }

    pub(super) fn suites(&self) -> impl Iterator<Item = (ScopeId, &'a [Stmt])> + '_ {
        self.scopes
            .iter()
            .enumerate()
            .map(|(id, scope)| (id, scope.body))
    }

    pub(super) fn module(&self, scope: ScopeId) -> &'a Module {
        self.files[self.scopes[scope].file]
    }

    pub(super) fn functions(
        &self,
    ) -> impl Iterator<Item = (usize, ScopeId, &'a ast::StmtFunctionDef)> + '_ {
        self.functions
            .iter()
            .enumerate()
            .map(|(id, function)| (id, function.body_scope, function.node))
    }

    pub(super) fn plain_function(&self, id: usize) -> Option<(ScopeId, &'a ast::StmtFunctionDef)> {
        let function = &self.functions[id];
        (!matches!(self.scopes[function.scope].kind, ScopeKind::Class)
            && function.node.decorator_list.is_empty())
        .then_some((function.body_scope, function.node))
    }

    fn add_scope(
        &mut self,
        file: usize,
        parent: Option<ScopeId>,
        prefix: String,
        body: &'a [Stmt],
        kind: ScopeKind,
    ) -> ScopeId {
        let id = self.scopes.len();
        self.scopes.push(Scope {
            file,
            parent,
            prefix,
            body,
            kind,
            bindings: HashMap::new(),
        });

        let mut stores = IndirectStores::default();
        for stmt in body {
            let (name, binding) = match stmt {
                Stmt::ClassDef(node) => {
                    let class = self.classes.len();
                    let name = self.qualified(id, node.name.as_str());
                    let body_scope = self.scopes.len();
                    self.classes.push(Class {
                        name,
                        scope: id,
                        body_scope,
                        node,
                    });
                    self.add_scope(
                        file,
                        Some(id),
                        self.qualified(id, node.name.as_str()),
                        &node.body,
                        ScopeKind::Class,
                    );
                    (node.name.as_str(), Binding::Class(class))
                }
                Stmt::FunctionDef(node) => {
                    let function = self.functions.len();
                    self.functions.push(Function {
                        scope: id,
                        body_scope: self.scopes.len(),
                        node,
                    });
                    // A method's body closes over the environment outside the class.
                    let mut parent = id;
                    while matches!(self.scopes[parent].kind, ScopeKind::Class)
                        && let Some(outer) = self.scopes[parent].parent
                    {
                        parent = outer;
                    }
                    self.add_scope(
                        file,
                        Some(parent),
                        self.qualified(id, node.name.as_str()),
                        &node.body,
                        ScopeKind::Function(function),
                    );
                    (node.name.as_str(), Binding::Function(function))
                }
                Stmt::Import(_) | Stmt::ImportFrom(_) => {
                    self.bind_import(id, stmt);
                    continue;
                }
                Stmt::If(node)
                    if matches!(self.resolve(id, &node.test),
                    Some(Symbol::External(path)) if path == "typing.TYPE_CHECKING") =>
                {
                    for stmt in &node.body {
                        self.bind_import(id, stmt);
                    }
                    // TYPE_CHECKING is false at runtime. Track assignments in
                    // the runtime branch to avoid assuming a unique binding.
                    for clause in &node.elif_else_clauses {
                        stores.visit_body(&clause.body);
                    }
                    continue;
                }
                Stmt::Assign(assign) => {
                    for target in &assign.targets {
                        if let Expr::Name(name) = target {
                            self.scopes[id].bind(name.id.as_str(), Binding::Value(&assign.value));
                        } else {
                            stores.visit_expr(target);
                        }
                    }
                    continue;
                }
                Stmt::AnnAssign(assign) => {
                    if let Expr::Name(name) = &*assign.target {
                        let binding = assign
                            .value
                            .as_deref()
                            .map_or(Binding::Unknown, Binding::Value);
                        (name.id.as_str(), binding)
                    } else {
                        stores.visit_expr(&assign.target);
                        continue;
                    }
                }
                _ => {
                    stores.visit_stmt(stmt);
                    continue;
                }
            };
            self.scopes[id].bind(name, binding);
        }
        for name in stores.names {
            self.scopes[id].bind(name, Binding::Unknown);
        }
        if let ScopeKind::Function(function) = kind {
            let function = &self.functions[function];
            for parameter in function.node.parameters.iter_non_variadic_params() {
                let binding = parameter
                    .parameter
                    .annotation
                    .as_deref()
                    .map_or(Binding::Unknown, |annotation| {
                        Binding::Parameter(function.scope, annotation)
                    });
                self.scopes[id].bind(parameter.parameter.name.as_str(), binding);
            }
            for parameter in [
                function.node.parameters.vararg.as_deref(),
                function.node.parameters.kwarg.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                self.scopes[id].bind(parameter.name.as_str(), Binding::Unknown);
            }
        }
        id
    }

    fn bind_import(&mut self, scope: ScopeId, stmt: &'a Stmt) {
        let bindings = &mut self.scopes[scope];
        match stmt {
            Stmt::Import(import) => {
                for alias in &import.names {
                    let path = alias.name.as_str();
                    let (name, imported) = match &alias.asname {
                        Some(name) => (name.as_str(), path),
                        None => {
                            let root = path.split('.').next().unwrap_or(path);
                            (root, root)
                        }
                    };
                    bindings.bind(name, Binding::Import(imported.to_owned()));
                }
            }
            Stmt::ImportFrom(import) => {
                for alias in &import.names {
                    let name = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                    let binding = self.files[bindings.file]
                        .import_path(import, alias.name.as_str())
                        .map_or(Binding::Unknown, Binding::Import);
                    bindings.bind(name, binding);
                }
            }
            _ => {}
        }
    }

    fn qualified(&self, scope: ScopeId, name: &str) -> String {
        let prefix = &self.scopes[scope].prefix;
        if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}.{name}")
        }
    }

    pub(super) fn resolve(&self, scope: ScopeId, expr: &Expr) -> Option<Symbol<'a>> {
        let path = expression_path(expr)?;
        self.local_path(scope, &path, RESOLUTION_LIMIT)
    }

    fn local_path(&self, scope: ScopeId, path: &str, budget: usize) -> Option<Symbol<'a>> {
        let budget = budget.checked_sub(1)?;
        let (first, rest) = path.split_once('.').unwrap_or((path, ""));
        let scope_data = &self.scopes[scope];
        let Some(binding) = scope_data.bindings.get(first) else {
            return self.local_path(scope_data.parent?, path, budget);
        };
        self.follow(scope, binding, rest, budget)
    }

    fn follow(
        &self,
        scope: ScopeId,
        binding: &Binding<'a>,
        rest: &str,
        budget: usize,
    ) -> Option<Symbol<'a>> {
        let budget = budget.checked_sub(1)?;
        match binding {
            Binding::Class(id) if rest.is_empty() => Some(Symbol::Class(*id)),
            Binding::Class(id) => self.member_path(self.classes[*id].body_scope, rest, budget),
            Binding::Function(id) if rest.is_empty() => Some(Symbol::Function(*id)),
            Binding::Parameter(owner, annotation) if rest.is_empty() => {
                Some(Symbol::Parameter(*owner, annotation))
            }
            Binding::Value(value) => {
                if let Some(path) = expression_path(value)
                    && !matches!(value, Expr::StringLiteral(_))
                {
                    let path = if rest.is_empty() {
                        path
                    } else {
                        format!("{path}.{rest}")
                    };
                    self.local_path(scope, &path, budget)
                } else {
                    rest.is_empty().then_some(Symbol::Value(scope, value))
                }
            }
            Binding::Import(path) => {
                let path = if rest.is_empty() {
                    path.clone()
                } else {
                    format!("{path}.{rest}")
                };
                self.imported(&path, budget)
            }
            _ => None,
        }
    }

    fn member_path(&self, scope: ScopeId, path: &str, budget: usize) -> Option<Symbol<'a>> {
        let (first, rest) = path.split_once('.').unwrap_or((path, ""));
        self.follow(scope, self.scopes[scope].bindings.get(first)?, rest, budget)
    }

    fn imported(&self, path: &str, budget: usize) -> Option<Symbol<'a>> {
        let budget = budget.checked_sub(1)?;
        if let Some(scope) = self.modules.get(path) {
            return scope.map(|_| Symbol::Module);
        }
        for (split, _) in path.rmatch_indices('.') {
            let (module, rest) = (&path[..split], &path[split + 1..]);
            if let Some(scope) = self.modules.get(module) {
                let scope = (*scope)?;
                // The embedded stubs describe just the protocol members.
                // Other standard-library symbols still have their usual names.
                return self.member_path(scope, rest, budget).or_else(|| {
                    self.files[self.scopes[scope].file]
                        .is_stdlib()
                        .then(|| Symbol::External(path.to_owned()))
                });
            }
        }
        if let Some(name) = path.strip_prefix("typing_extensions.") {
            return self.imported(&format!("typing.{name}"), budget);
        }
        Some(Symbol::External(path.to_owned()))
    }

    fn is_stdlib(&self, class: ClassId) -> bool {
        self.files[self.scopes[self.classes[class].scope].file].is_stdlib()
    }

    fn protocol_name(&self, class: ClassId) -> String {
        let class = &self.classes[class];
        let module = &self.files[self.scopes[class.scope].file].name;
        if module.is_empty() {
            class.name.clone()
        } else {
            format!("{module}.{}", class.name)
        }
    }

    fn is_protocol(&self, class: &Class<'_>) -> bool {
        self.files[self.scopes[class.scope].file].is_stdlib() || bases(class.node).any(|base| {
            matches!(self.resolve(class.scope, base), Some(Symbol::External(path)) if path == "typing.Protocol")
        })
    }

    fn known_protocol_bases(&self, class: ClassId) -> bool {
        let class = &self.classes[class];
        bases(class.node).all(|base| match self.resolve(class.scope, base) {
            Some(Symbol::Class(_)) => true,
            Some(Symbol::External(path)) => {
                matches!(path.as_str(), "typing.Protocol" | "typing.Generic")
            }
            _ => matches!(base, Expr::Name(name) if name.id.as_str() == "object"),
        })
    }

    fn class_bases(&self, class: ClassId) -> Vec<ClassId> {
        let class = &self.classes[class];
        bases(class.node)
            .filter_map(|base| match self.resolve(class.scope, base) {
                Some(Symbol::Class(id)) => Some(id),
                _ => None,
            })
            .collect()
    }

    fn ancestry(
        &self,
        class: ClassId,
        cache: &mut [Option<Vec<ClassId>>],
        active: &mut HashSet<ClassId>,
    ) -> Option<Vec<ClassId>> {
        if let Some(order) = &cache[class] {
            return Some(order.clone());
        }
        if active.len() >= RESOLUTION_LIMIT || !active.insert(class) {
            return None;
        }
        let parents = self.class_bases(class);
        let mut lists = parents
            .iter()
            .map(|&parent| self.ancestry(parent, cache, active))
            .collect::<Option<Vec<_>>>()?;
        lists.push(parents);
        active.remove(&class);

        // C3 linearization. Each next class must precede all of the classes
        // after it in every input list.
        let mut lists: Vec<_> = lists.iter().map(Vec::as_slice).collect();
        let mut order = vec![class];
        while lists.iter().any(|list| !list.is_empty()) {
            let head = lists.iter().filter_map(|list| list.first()).find(|head| {
                lists
                    .iter()
                    .all(|list| list.get(1..).is_none_or(|tail| !tail.contains(head)))
            })?;
            order.push(*head);
            for list in &mut lists {
                if list.first() == Some(head) {
                    *list = &list[1..];
                }
            }
        }
        cache[class] = Some(order.clone());
        Some(order)
    }

    fn findings(&self, structural: bool, stdlib: Stdlib) -> Vec<Finding> {
        let protocols: HashSet<_> = self
            .classes
            .iter()
            .enumerate()
            .filter_map(|(id, class)| self.is_protocol(class).then_some(id))
            .collect();
        if protocols.is_empty() {
            return Vec::new();
        }

        let mut evidence = Evidence {
            index: self,
            scope: 0,
            protocols: &protocols,
            pairs: Default::default(),
            referenced: HashSet::new(),
            track_references: structural && stdlib == Stdlib::Referenced,
        };
        for (scope, data) in self.scopes.iter().enumerate() {
            if self.files[data.file].is_stdlib() {
                continue;
            }
            evidence.scope = scope;
            evidence.visit_body(data.body);
            if evidence.track_references {
                for binding in data.bindings.values() {
                    if let Binding::Import(path) = binding
                        && let Some(Symbol::Class(id)) = self.imported(path, RESOLUTION_LIMIT)
                        && self.is_stdlib(id)
                    {
                        evidence.referenced.insert(id);
                    }
                }
            }
        }
        if !structural && evidence.pairs.is_empty() {
            return Vec::new();
        }
        let structural_protocols: Vec<_> = if structural {
            protocols
                .iter()
                .copied()
                .filter(|&id| {
                    !self.is_stdlib(id)
                        || stdlib == Stdlib::All
                        || evidence.referenced.contains(&id)
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut cache = vec![None; self.classes.len()];
        let order: Vec<_> = (0..self.classes.len())
            .map(|class| self.ancestry(class, &mut cache, &mut HashSet::new()))
            .collect();
        let members: Vec<_> = self
            .classes
            .iter()
            .map(|class| members::collect(self, class))
            .collect();
        let mut result = Vec::new();
        for (class, ancestry) in order.iter().enumerate() {
            if protocols.contains(&class) || self.is_stdlib(class) {
                continue;
            }
            let Some(ancestry) = ancestry else { continue };
            let used = evidence.pairs.range((class, 0)..=(class, usize::MAX));
            let candidates: Vec<_>;
            let candidates = if structural {
                &structural_protocols
            } else {
                candidates = used.map(|(&(.., protocol), _)| protocol).collect();
                &candidates
            };
            for &protocol in candidates {
                if ancestry.contains(&protocol) {
                    continue;
                }
                let Some(required) = &order[protocol] else {
                    continue;
                };
                if !required
                    .iter()
                    .all(|&id| self.known_protocol_bases(id) || self.is_stdlib(id))
                {
                    continue;
                }
                let usage = evidence
                    .pairs
                    .get(&(class, protocol))
                    .into_iter()
                    .flatten()
                    .filter(|usage| {
                        let arguments = members::type_arguments(self, protocol, usage);
                        members::implements(self, ancestry, required, &members, Some(&arguments))
                    })
                    .map(|usage| (usage.file, usage.line))
                    .min();
                if usage.is_none()
                    && (!structural
                        || !members::implements(self, ancestry, required, &members, None))
                {
                    continue;
                }
                let class = &self.classes[class];
                let module = self.files[self.scopes[class.scope].file];
                result.push((
                    module.path.clone(),
                    module.line(class.node),
                    class.name.clone(),
                    self.protocol_name(protocol),
                    usage.map(|(file, line)| (self.files[file].path.clone(), line)),
                ));
            }
        }
        result.sort_unstable();
        result
    }
}

fn bases(node: &ast::StmtClassDef) -> impl Iterator<Item = &Expr> {
    node.arguments.iter().flat_map(|arguments| &arguments.args)
}

fn forward_reference(literal: &ast::ExprStringLiteral) -> Option<Expr> {
    let text = literal.value.to_str().trim();
    if u32::try_from(text.len()).is_err() {
        return None;
    }
    let parsed = parse(text, ParseOptions::from(Mode::Expression))?;
    if parsed.has_invalid_syntax() {
        return None;
    }
    match parsed.into_syntax() {
        ast::Mod::Expression(node) if !node.body.is_string_literal_expr() => Some(*node.body),
        _ => None,
    }
}

fn expression_path(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Name(name) => Some(name.id.to_string()),
        Expr::Attribute(attr) => Some(format!("{}.{}", expression_path(&attr.value)?, attr.attr)),
        Expr::Subscript(subscript) => expression_path(&subscript.value),
        Expr::StringLiteral(literal) => expression_path(&forward_reference(literal)?),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct IndirectStores<'a> {
    pub(super) names: HashSet<&'a str>,
}

impl<'a> Visitor<'a> for IndirectStores<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::ClassDef(node) => {
                self.names.insert(node.name.as_str());
            }
            Stmt::FunctionDef(node) => {
                self.names.insert(node.name.as_str());
            }
            Stmt::Import(node) => {
                self.names.extend(node.names.iter().map(|alias| {
                    alias.asname.as_ref().map_or_else(
                        || {
                            alias
                                .name
                                .as_str()
                                .split('.')
                                .next()
                                .unwrap_or(alias.name.as_str())
                        },
                        |name| name.as_str(),
                    )
                }));
            }
            Stmt::ImportFrom(node) => {
                self.names.extend(
                    node.names
                        .iter()
                        .map(|alias| alias.asname.as_ref().unwrap_or(&alias.name).as_str()),
                );
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_except_handler(&mut self, handler: &'a ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(node) = handler;
        self.names
            .extend(node.name.as_ref().map(ast::Identifier::as_str));
        visitor::walk_except_handler(self, handler);
    }

    fn visit_pattern(&mut self, pattern: &'a ast::Pattern) {
        let name = match pattern {
            ast::Pattern::MatchAs(node) => node.name.as_ref(),
            ast::Pattern::MatchStar(node) => node.name.as_ref(),
            ast::Pattern::MatchMapping(node) => node.rest.as_ref(),
            _ => None,
        };
        self.names.extend(name.map(ast::Identifier::as_str));
        visitor::walk_pattern(self, pattern);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(node) if node.ctx != ast::ExprContext::Load => {
                self.names.insert(node.id.as_str());
            }
            Expr::Lambda(_)
            | Expr::ListComp(_)
            | Expr::SetComp(_)
            | Expr::DictComp(_)
            | Expr::Generator(_) => {}
            _ => visitor::walk_expr(self, expr),
        }
    }
}
