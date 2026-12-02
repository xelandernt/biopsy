use super::*;

fn normalize(source: &str, name: &str) -> Result<ast::StmtFunctionDef, ScopeError> {
    struct Find<'a> {
        name: &'a str,
        found: Option<&'a ast::StmtFunctionDef>,
    }
    impl<'a> Visitor<'a> for Find<'a> {
        fn visit_stmt(&mut self, stmt: &'a ast::Stmt) {
            if let ast::Stmt::FunctionDef(node) = stmt
                && node.name.as_str() == self.name
            {
                self.found = Some(node);
            } else {
                visitor::walk_stmt(self, stmt);
            }
        }
    }
    let parsed = ruff_python_parser::parse_module(source).expect("valid test fixture");
    let body = &parsed.syntax().body;
    let mut find = Find { name, found: None };
    find.visit_body(body);
    let mut function = find.found.expect("candidate exists").clone();
    ScopeIndex::new(body).normalize(&mut function)?;
    Ok(function)
}

fn names(function: &ast::StmtFunctionDef) -> Vec<&str> {
    #[derive(Default)]
    struct Names<'a>(Vec<&'a str>);
    impl<'a> Visitor<'a> for Names<'a> {
        fn visit_expr(&mut self, expr: &'a ast::Expr) {
            if let ast::Expr::Name(node) = expr {
                self.0.push(node.id.as_str());
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut names = Names::default();
    names.visit_body(&function.body);
    names.0
}

#[test]
fn whole_block_bindings_and_root_headers() {
    let src = "@label(x)\ndef f(x: x = x, /, *args, kw=0, **kwargs) -> x:\n return later + x\n later = x\n";
    let f = normalize(src, "f").unwrap();
    assert_eq!(f.name.as_str(), "\0root");
    let parameter_names: Vec<_> = f.parameters.iter().map(|p| p.name().as_str()).collect();
    assert_eq!(
        parameter_names,
        ["\0local:0:0", "\0local:0:1", "\0local:0:2", "\0local:0:3"]
    );
    assert_eq!(
        f.parameters
            .iter()
            .next()
            .unwrap()
            .default()
            .unwrap()
            .as_name_expr()
            .unwrap()
            .id
            .as_str(),
        "\0global:x"
    );
    assert_eq!(
        f.returns
            .as_deref()
            .unwrap()
            .as_name_expr()
            .unwrap()
            .id
            .as_str(),
        "\0global:x"
    );
    assert_eq!(
        names(&f),
        ["\0local:0:4", "\0local:0:0", "\0local:0:0", "\0local:0:4"]
    );
}

#[test]
fn nested_body_bindings_become_external_only_at_inner_root() {
    let src =
        "def outer(x):\n def inner(y=x):\n  nonlocal x\n  x = y\n  return x + y\n return inner\n";
    let outer = normalize(src, "outer").unwrap();
    let inner = normalize(src, "inner").unwrap();
    let ast::Stmt::FunctionDef(nested) = &outer.body[0] else {
        panic!("expected nested function")
    };
    assert_eq!(nested.name.as_str(), "\0local:0:1");
    let ast::Stmt::Nonlocal(nonlocal) = &nested.body[0] else {
        panic!("expected nonlocal")
    };
    assert_eq!(nonlocal.names[0].as_str(), "\0local:0:0");
    assert_eq!(
        names(nested),
        ["\0local:1:0", "\0local:0:0", "\0local:0:0", "\0local:1:0"]
    );
    let ast::Stmt::Nonlocal(nonlocal) = &inner.body[0] else {
        panic!("expected nonlocal")
    };
    assert_eq!(nonlocal.names[0].as_str(), "\0captured:x");
    assert_eq!(
        names(&inner),
        ["\0local:0:0", "\0captured:x", "\0captured:x", "\0local:0:0"]
    );
}

#[test]
fn global_barrier_applies_to_functions_but_not_to_classes() {
    let src = "def outer(x):\n def middle():\n  global x\n  def inner(): return x\n class Middle:\n  global x\n  def method(): return x\n";
    assert_eq!(names(&normalize(src, "inner").unwrap()), ["\0global:x"]);
    assert_eq!(names(&normalize(src, "method").unwrap()), ["\0captured:x"]);
}

#[test]
fn comprehension_header_scope_and_walrus_owner() {
    let src = "def f(xs, default=[x for x in xs]):\n return [(y := xs) for xs in xs], y\n";
    let f = normalize(src, "f").unwrap();
    let default = f
        .parameters
        .iter()
        .nth(1)
        .unwrap()
        .default()
        .unwrap()
        .as_list_comp_expr()
        .unwrap();
    assert_eq!(
        default.generators[0]
            .iter
            .as_name_expr()
            .unwrap()
            .id
            .as_str(),
        "\0global:xs"
    );
    assert_eq!(
        default.elt.as_name_expr().unwrap().id.as_str(),
        "\0local:1:0"
    );
    let body = names(&f);
    // The pinned Ruff visitor walks the comprehension iterable, then target,
    // then element; the element walks the walrus value before its target.
    assert_eq!(
        body,
        [
            "\0local:0:0",
            "\0local:2:0",
            "\0local:2:0",
            "\0local:0:2",
            "\0local:0:2"
        ]
    );
}

#[test]
fn implicit_import_and_match_exception_binding_fields() {
    let src = "def f(value):\n import pkg.sub\n try:\n  match value:\n   case {'key': head, **rest}: return head, rest\n except Error as err:\n  return pkg, err\n";
    let f = normalize(src, "f").unwrap();
    let ast::Stmt::Import(import) = &f.body[0] else {
        panic!("expected import")
    };
    assert_eq!(import.names[0].name.as_str(), "pkg.sub");
    assert_eq!(
        import.names[0].asname.as_ref().unwrap().as_str(),
        "\0implicit-import:\0local:0:1"
    );
    let ast::Stmt::Try(body) = &f.body[1] else {
        panic!("expected try")
    };
    let ast::ExceptHandler::ExceptHandler(handler) = &body.handlers[0];
    assert_eq!(handler.name.as_ref().unwrap().as_str(), "\0local:0:4");
    let ast::Stmt::Match(match_) = &body.body[0] else {
        panic!("expected match")
    };
    let ast::Pattern::MatchMapping(mapping) = &match_.cases[0].pattern else {
        panic!("expected mapping pattern")
    };
    assert_eq!(mapping.rest.as_ref().unwrap().as_str(), "\0local:0:3");
    assert_eq!(
        names(&f),
        [
            "\0local:0:0",
            "\0local:0:2",
            "\0local:0:3",
            "\0global:Error",
            "\0local:0:1",
            "\0local:0:4"
        ]
    );
}

#[test]
fn class_defaults_private_names_and_call_labels() {
    let src = "class C:\n token = 1\n def f(self, arg=token):\n  return self.__secret(__kw=arg), __class__, super()\n";
    let f = normalize(src, "f").unwrap();
    let default = f
        .parameters
        .iter()
        .nth(1)
        .unwrap()
        .default()
        .unwrap()
        .as_name_expr()
        .unwrap();
    assert!(default.id.as_str().starts_with("\0class-namespace:token:"));
    let ast::Stmt::Return(return_) = &f.body[0] else {
        panic!("expected return")
    };
    let tuple = return_.value.as_deref().unwrap().as_tuple_expr().unwrap();
    let call = tuple.elts[0].as_call_expr().unwrap();
    assert_eq!(
        call.func.as_attribute_expr().unwrap().attr.as_str(),
        "\0private:__secret:_C__secret"
    );
    assert_eq!(
        call.arguments.keywords[0].arg.as_ref().unwrap().as_str(),
        "__kw"
    );
    assert_eq!(
        names(&f),
        [
            "\0local:0:0",
            "\0local:0:1",
            "\0external-class-cell:C",
            "\0super:\0external-class-cell:C:\0global:super"
        ]
    );
}

fn key(source: &str, name: &str) -> Box<[u8]> {
    crate::key::function_key(&normalize(source, name).unwrap(), source)
}

#[test]
fn equivalent_import_bindings_normalize_implicit_and_explicit_aliases() {
    let left = "def f():\n from math import sqrt\n return sqrt(4)\n";
    let right = "def f():\n from math import sqrt as root\n return root(4)\n";
    assert_eq!(key(left, "f"), key(right, "f"));

    let left = "def f():\n import math\n return math.sqrt(4)\n";
    let right = "def f():\n import math as m\n return m.sqrt(4)\n";
    assert_eq!(key(left, "f"), key(right, "f"));

    let left = "def f():\n import a.b\n return a\n";
    let right = "def f():\n import a.b as a\n return a\n";
    assert_ne!(key(left, "f"), key(right, "f"));
}

#[test]
fn import_normalization_keeps_private_paths_and_class_namespace_bindings() {
    for (implicit, binding) in [
        ("import __mod", "__mod"),
        ("from __mod import member", "member"),
        ("from . import __member", "__member"),
    ] {
        let left = format!("class C:\n def f():\n  {implicit}\n  return {binding}\n");
        let right = format!("class C:\n def f():\n  {implicit} as alias\n  return alias\n");
        assert_eq!(key(&left, "f"), key(&right, "f"));
        assert_ne!(
            key(&left, "f"),
            key(&right.replace("class C:", "class D:"), "f")
        );
    }

    let left = "def f():\n class C:\n  from math import sqrt\n return C\n";
    let same_binding = left.replace("import sqrt", "import sqrt as sqrt");
    let different_binding = left.replace("import sqrt", "import sqrt as root");
    assert_eq!(key(left, "f"), key(&same_binding, "f"));
    assert_ne!(key(left, "f"), key(&different_binding, "f"));
}

#[test]
fn class_nonlocal_augmented_assignment_keeps_the_namespace_lookup_name() {
    let left = "def f(x):\n class C:\n  nonlocal x\n  x += 1\n return x\n";
    let right = "def f(y):\n class C:\n  nonlocal y\n  y += 1\n return y\n";
    assert_ne!(key(left, "f"), key(right, "f"));
    // A nonlocal store alone does not read the class namespace.
    assert_eq!(
        key(&left.replace("+=", "="), "f"),
        key(&right.replace("+=", "="), "f")
    );

    let left = "def f():\n x = 0\n x += 1\n return x\n";
    let right = "def f():\n y = 0\n y += 1\n return y\n";
    assert_eq!(key(left, "f"), key(right, "f"));
}

#[test]
fn annotated_name_targets_bind_only_when_simple_or_assigned() {
    let left = "def f():\n (x): int\n return x\n";
    let right = "def f():\n (y): int\n return y\n";
    assert_eq!(
        names(&normalize(left, "f").unwrap()),
        ["int", "x", "\0global:x"]
    );
    assert_ne!(key(left, "f"), key(right, "f"));

    let left = "def f():\n x: int\n return x\n";
    let right = "def f():\n y: int\n return y\n";
    assert_eq!(key(left, "f"), key(right, "f"));

    let left = "def f():\n (x): int = value\n return x\n";
    let right = "def f():\n (y): int = value\n return y\n";
    assert_eq!(key(left, "f"), key(right, "f"));
}

#[test]
fn future_annotations_are_structural_and_not_lexically_resolved() {
    let left = "from __future__ import annotations\ndef outer(T):\n def f(x: list[T] = T) -> T: return x\n return f\n";
    let right = "from __future__ import annotations\ndef outer(U):\n def g(y: list[ T ] = U) -> T: return y\n return g\n";
    assert_eq!(key(left, "outer"), key(right, "outer"));
    // Defaults still capture the enclosing binding when compared independently.
    assert_ne!(key(left, "f"), key(right, "g"));
    let renamed_annotation = right.replace("list[ T ]", "list[ U ]");
    assert_ne!(key(left, "outer"), key(&renamed_annotation, "outer"));

    let method = "from __future__ import annotations\nclass Left:\n def f(self, x: __private.attr) -> __class__: return x\n";
    assert_eq!(key(method, "f"), key(&method.replace("Left", "Right"), "f"),);
}

#[test]
fn future_annotations_have_a_distinct_mode_even_without_names() {
    let source = "def f(x: 'T') -> 1: return x\n";
    let future = format!("from __future__ import annotations\n{source}");
    assert_ne!(key(source, "f"), key(&future, "f"));
    // Function-local annotated assignments have no runtime annotation in either mode.
    let source = "def f():\n x: T = 1\n return x\n";
    let future = format!("from __future__ import annotations\n{source}");
    assert_eq!(key(source, "f"), key(&future, "f"));
}

#[test]
fn future_annotation_scope_changing_expression_is_diagnosed_at_its_site() {
    let source = "from __future__ import annotations\ndef f(x: list[(T := int)]): pass\n";
    let error = normalize(source, "f").unwrap_err();
    assert_eq!(error.offset, source.find("T :=").unwrap());
    assert!(
        error
            .message
            .contains("scope-changing expression in annotation")
    );
}

#[test]
fn implicit_class_dictionary_cell_is_distinct_from_class_and_global_names() {
    let source =
        "class C:\n def f(self, value: __classdict__ = __classdict__): return __classdict__\n";
    let normalized = normalize(source, "f").unwrap();
    let value = normalized.parameters.iter().nth(1).unwrap();
    assert_eq!(
        value.default().unwrap().as_name_expr().unwrap().id.as_str(),
        "\0class-global-fallback:__classdict__:\0global:__classdict__",
    );
    assert_eq!(
        value
            .annotation()
            .unwrap()
            .as_name_expr()
            .unwrap()
            .id
            .as_str(),
        "\0class-class-cell-fallback:__classdict__:\0external-class-dict-cell:C",
    );
    assert_eq!(names(&normalized), ["\0external-class-dict-cell:C"]);
    assert_ne!(
        key(source, "f"),
        key(&source.replace("class C:", "class D:"), "f")
    );
    let module = "def f(self, value: __classdict__ = __classdict__): return __classdict__\n";
    assert_ne!(key(source, "f"), key(module, "f"));
}

#[test]
fn ordinary_type_aliases_resolve_lazy_values_in_the_enclosing_scope() {
    let left = "def f(T):\n type A = list[T]\n def nested(): return A\n return nested\n";
    let right = "def g(U):\n type B = list[U]\n def nested(): return B\n return nested\n";
    assert_eq!(key(left, "f"), key(right, "g"));
    assert_ne!(key(left, "nested"), key(right, "nested"));
    let future = format!("from __future__ import annotations\n{right}");
    assert_eq!(key(left, "f"), key(&future, "g"));
    assert_ne!(
        key(left, "f"),
        key(&right.replace("list[U]", "list[T]"), "g")
    );

    let source = "def f():\n class C:\n  type A = Later\n  Later = int\n return C\n";
    let normalized = normalize(source, "f").unwrap();
    let ast::Stmt::ClassDef(class) = &normalized.body[0] else {
        panic!("expected a class");
    };
    let ast::Stmt::TypeAlias(alias) = &class.body[0] else {
        panic!("expected a type alias");
    };
    assert_eq!(
        alias.value.as_name_expr().unwrap().id.as_str(),
        "\0class-namespace:Later:Later"
    );
}

#[test]
fn generic_functions_separate_decorators_value_defaults_annotations_and_body() {
    let source = "def outer(T, decorate):\n @decorate(T)\n async def f[T: U = U, U: T = int](x: T = T, *, y: U = T) -> U:\n  return T, U, x, y\n return f\n";
    let renamed = "def outer(P, wrap):\n @wrap(P)\n async def g[S: V = V, V: S = int](a: S = P, *, b: V = P) -> V:\n  return S, V, a, b\n return g\n";
    assert_eq!(key(source, "outer"), key(renamed, "outer"));
    assert_ne!(key(source, "f"), key(renamed, "g"));
    assert_ne!(
        key(source, "outer"),
        key(&renamed.replace("S = P", "S = S"), "outer")
    );
    assert_ne!(
        key(source, "outer"),
        key(&renamed.replace("return S, V", "return V, S"), "outer")
    );
    assert_eq!(
        names(&normalize(source, "f").unwrap()),
        [
            "\0type-parameter:0:0",
            "\0type-parameter:0:1",
            "\0local:1:0",
            "\0local:1:1",
        ]
    );
    let source = "def f[T](T: T) -> T: return T\n";
    let renamed = "def g[U](x: U) -> U: return x\n";
    assert_eq!(key(source, "f"), key(renamed, "g"));
    assert_ne!(
        key(source, "f"),
        key(&renamed.replace("return x", "return U"), "g")
    );
}

#[test]
fn generic_aliases_bind_the_alias_outside_and_support_all_parameter_kinds() {
    let source = "def f(Bound):\n type A[T: (Bound, str) = Bound, *Ts = *tuple[T, ...], **P = [T]] = tuple[A[T, *Ts, P], T]\n def inner(): return A\n return inner\n";
    let renamed = "def g(Limit):\n type B[U: (Limit, str) = Limit, *Us = *tuple[U, ...], **Q = [U]] = tuple[B[U, *Us, Q], U]\n def nested(): return B\n return nested\n";
    assert_eq!(key(source, "f"), key(renamed, "g"));
    assert_ne!(key(source, "inner"), key(renamed, "nested"));
    let future = format!("from __future__ import annotations\n{renamed}");
    assert_eq!(key(source, "f"), key(&future, "g"));
    assert_ne!(
        key(source, "f"),
        key(&renamed.replace("= Limit", "= int"), "g")
    );
}

#[test]
fn generic_class_bases_and_methods_see_type_parameters_but_decorators_do_not() {
    let source = "def f(T, decorate, Base, Meta):\n @decorate(T)\n class C[T: int = int](Base[T], metaclass=Meta[T]):\n  T = str\n  def method(self): return T\n return C\n";
    let renamed = "def g(outer, wrap, Parent, M):\n @wrap(outer)\n class D[U: int = int](Parent[U], metaclass=M[U]):\n  T = str\n  def method(this): return U\n return D\n";
    assert_eq!(key(source, "f"), key(renamed, "g"));
    assert_ne!(
        key(source, "f"),
        key(&renamed.replace("@wrap(outer)", "@wrap(U)"), "g")
    );
    assert_ne!(key(source, "method"), key(renamed, "method"));
    assert_eq!(
        names(&normalize(source, "method").unwrap()),
        ["\0captured-type-parameter:T"]
    );
    let captured_local = "def outer(T):\n def method(self): return T\n";
    assert_ne!(key(source, "method"), key(captured_local, "method"));
}

#[test]
fn class_visible_generic_annotations_keep_namespace_lookups_fixed() {
    let source = "def outer(X):\n class C:\n  T = int\n  def method[T: X = X](self, x: T = T): return T, X\n";
    let method = normalize(source, "method").unwrap();
    let p = method.parameters.iter().nth(1).unwrap();
    for expression in [p.default().unwrap(), p.annotation().unwrap()] {
        assert_eq!(
            expression.as_name_expr().unwrap().id.as_str(),
            "\0class-namespace:T:T"
        );
    }
    let ast::TypeParam::TypeVar(t) = &method.type_params.as_ref().unwrap().type_params[0] else {
        panic!()
    };
    assert_eq!(
        t.bound
            .as_ref()
            .unwrap()
            .as_name_expr()
            .unwrap()
            .id
            .as_str(),
        "\0class-binding-fallback:X:\0captured:X"
    );
    assert_eq!(names(&method), ["\0type-parameter:0:0", "\0captured:X"]);
    let no_class_t = source.replace("  T = int\n", "");
    let method = normalize(&no_class_t, "method").unwrap();
    assert_eq!(
        method
            .parameters
            .iter()
            .nth(1)
            .unwrap()
            .annotation()
            .unwrap()
            .as_name_expr()
            .unwrap()
            .id
            .as_str(),
        "\0class-type-parameter-fallback:T:\0type-parameter:0:0"
    );
    assert_ne!(
        key(&no_class_t, "method"),
        key(
            &no_class_t
                .replace("[T:", "[U:")
                .replace("x: T", "x: U")
                .replace("return T", "return U"),
            "method"
        )
    );
}

#[test]
fn generic_private_names_and_future_annotations_remain_fixed() {
    let source = "def f():\n class C[__T: __Bound](__Base[__T]):\n  def method(self): return __T\n return C\n";
    let f = normalize(source, "f").unwrap();
    let ast::Stmt::ClassDef(class) = &f.body[0] else {
        panic!()
    };
    let ast::TypeParam::TypeVar(t) = &class.type_params.as_ref().unwrap().type_params[0] else {
        panic!()
    };
    assert!(t.name.as_str().starts_with("\0private:__T:_C__T:"));
    assert_eq!(
        t.bound
            .as_ref()
            .unwrap()
            .as_name_expr()
            .unwrap()
            .id
            .as_str(),
        "\0global:__Bound"
    );
    assert_eq!(
        names(&normalize(source, "method").unwrap()),
        ["\0captured-type-parameter:\0private:__T:_C__T"]
    );
    assert_ne!(
        key(source, "f"),
        key(
            &source
                .replace("class C", "class D")
                .replace("return C", "return D"),
            "f"
        )
    );

    let source =
        "from __future__ import annotations\ndef f[T: Limit = Limit](x: T) -> 'T': return T, x\n";
    let renamed = source.replace("[T:", "[U:").replace("return T", "return U");
    assert_eq!(key(source, "f"), key(&renamed, "f"));
    assert_ne!(key(source, "f"), key(&renamed.replace("x: T", "x: U"), "f"));
    assert_ne!(key(source, "f"), key(&renamed.replace("'T'", "'U'"), "f"));
}

#[test]
fn unsupported_annotation_scopes_report_the_offending_expression() {
    for (source, token) in [
        ("def f[T: (lambda: int)](): pass\n", "lambda"),
        ("def f[T = [x for x in xs]](): pass\n", "[x for"),
        ("def f():\n type A[T] = ((x := T), T)\n", "x :="),
        ("def f[T](x: list[(y := T)]): pass\n", "y :="),
    ] {
        let error = normalize(source, "f").unwrap_err();
        assert_eq!(error.offset, source.find(token).unwrap(), "{source}");
        assert!(
            error
                .message
                .contains("scope-changing expression in annotation")
        );
    }
    let source = "class C[T](make(lambda: T)):\n def method(self): return T\n";
    let error = normalize(source, "method").unwrap_err();
    assert_eq!(error.offset, source.find("lambda").unwrap());
    assert!(error.message.contains("generic class header"));
    let source = "class C[T: __U, __U]:\n def method(self): return T\n";
    let error = normalize(source, "method").unwrap_err();
    assert_eq!(error.offset, source.find("__U").unwrap());
    assert!(error.message.contains("private class type parameter"));
}

#[test]
fn invalid_nonlocal_declarations_are_explicit_errors() {
    let source = "def f():\n nonlocal missing\n";
    let error = normalize(source, "f").unwrap_err();
    assert_eq!(error.offset, source.find("missing").unwrap());
    assert!(error.message.contains("nonlocal"));
    let source = "def f[T]():\n def inner():\n  nonlocal T\n";
    let error = normalize(source, "inner").unwrap_err();
    assert_eq!(error.offset, source.rfind('T').unwrap());
    assert!(
        error
            .message
            .contains("nonlocal binding not allowed for a type parameter")
    );

    let source = "class C[T]:\n T = int\n def method(self):\n  nonlocal T\n  T = str\n  return T\n";
    assert_eq!(
        names(&normalize(source, "method").unwrap()),
        [
            "\0global:str",
            "\0captured-type-parameter:T",
            "\0captured-type-parameter:T"
        ]
    );
}
