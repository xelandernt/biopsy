//! Public API signatures recognized by the loop I/O check.

use ruff_python_ast::{self as ast, Expr};

pub(super) struct Api {
    pub(super) paths: &'static [&'static str],
    pub(super) receiver: bool,
    pub(super) requires_await: bool,
    methods: &'static [Methods],
}

struct Methods {
    names: &'static [&'static str],
    arguments: &'static [Argument],
}

pub(super) struct Argument {
    name: &'static str,
    position: Option<usize>,
}

impl Argument {
    pub(super) fn value<'a>(&self, arguments: &'a ast::Arguments) -> Option<&'a Expr> {
        arguments
            .find_keyword(self.name)
            .map(|keyword| &keyword.value)
            .or_else(|| arguments.find_positional(self.position?))
    }
}

const fn pos(name: &'static str, position: usize) -> Argument {
    Argument {
        name,
        position: Some(position),
    }
}

const fn kw(name: &'static str) -> Argument {
    Argument {
        name,
        position: None,
    }
}

const BASIC_VERBS: &[&str] = &["options", "head", "delete"];
const REQUESTS_BODY: &[Argument] = &[
    pos("url", 0),
    pos("data", 1),
    kw("params"),
    kw("json"),
    kw("files"),
];
const REQUESTS_POST: &[Argument] = &[
    pos("url", 0),
    pos("data", 1),
    pos("json", 2),
    kw("params"),
    kw("files"),
];
const REQUESTS_VERB: &[Argument] = &[
    pos("url", 0),
    kw("params"),
    kw("data"),
    kw("json"),
    kw("files"),
];
const REQUESTS_FUNCTIONS: &[Methods] = &[
    Methods {
        names: &["request"],
        arguments: &[
            pos("url", 1),
            kw("params"),
            kw("data"),
            kw("json"),
            kw("files"),
        ],
    },
    Methods {
        names: &["get"],
        arguments: &[
            pos("url", 0),
            pos("params", 1),
            kw("data"),
            kw("json"),
            kw("files"),
        ],
    },
    Methods {
        names: BASIC_VERBS,
        arguments: REQUESTS_VERB,
    },
    Methods {
        names: &["post"],
        arguments: REQUESTS_POST,
    },
    Methods {
        names: &["put", "patch"],
        arguments: REQUESTS_BODY,
    },
];
const REQUESTS_SESSION: &[Methods] = &[
    Methods {
        names: &["request"],
        arguments: &[
            pos("url", 1),
            pos("params", 2),
            pos("data", 3),
            pos("json", 15),
            pos("files", 6),
        ],
    },
    Methods {
        names: &["get", "options", "head", "delete"],
        arguments: REQUESTS_VERB,
    },
    Methods {
        names: &["post"],
        arguments: REQUESTS_POST,
    },
    Methods {
        names: &["put", "patch"],
        arguments: REQUESTS_BODY,
    },
];
const HTTPX_METHODS: &[Methods] = &[
    Methods {
        names: &["request"],
        arguments: &[
            pos("url", 1),
            kw("params"),
            kw("content"),
            kw("data"),
            kw("files"),
            kw("json"),
        ],
    },
    Methods {
        names: &["get", "options", "head", "delete"],
        arguments: &[pos("url", 0), kw("params")],
    },
    Methods {
        names: &["post", "put", "patch"],
        arguments: &[
            pos("url", 0),
            kw("params"),
            kw("content"),
            kw("data"),
            kw("files"),
            kw("json"),
        ],
    },
];
const SQLALCHEMY_METHODS: &[Methods] = &[Methods {
    names: &["execute", "scalar", "scalars"],
    arguments: &[pos("statement", 0), pos("params", 1)],
}];

const APIS: &[Api] = &[
    Api {
        paths: &["requests", "requests.api"],
        receiver: false,
        requires_await: false,
        methods: REQUESTS_FUNCTIONS,
    },
    Api {
        paths: &["requests.Session", "requests.sessions.Session"],
        receiver: true,
        requires_await: false,
        methods: REQUESTS_SESSION,
    },
    Api {
        paths: &["httpx"],
        receiver: false,
        requires_await: false,
        methods: HTTPX_METHODS,
    },
    Api {
        paths: &["httpx.Client"],
        receiver: true,
        requires_await: false,
        methods: HTTPX_METHODS,
    },
    Api {
        paths: &["httpx.AsyncClient"],
        receiver: true,
        requires_await: true,
        methods: HTTPX_METHODS,
    },
    Api {
        paths: &["sqlalchemy.orm.Session", "sqlalchemy.orm.session.Session"],
        receiver: true,
        requires_await: false,
        methods: SQLALCHEMY_METHODS,
    },
    Api {
        paths: &[
            "sqlalchemy.ext.asyncio.AsyncSession",
            "sqlalchemy.ext.asyncio.session.AsyncSession",
        ],
        receiver: true,
        requires_await: true,
        methods: SQLALCHEMY_METHODS,
    },
];

pub(super) fn api(path: &str, receiver: bool) -> Option<&'static Api> {
    APIS.iter()
        .find(|api| api.receiver == receiver && api.paths.contains(&path))
}

impl Api {
    pub(super) fn arguments(&self, method: &str) -> Option<&'static [Argument]> {
        self.methods
            .iter()
            .find(|group| group.names.contains(&method))
            .map(|group| group.arguments)
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::APIS;

    #[test]
    fn each_registered_call_requires_a_loop_value_in_a_traced_argument() {
        use crate::scan::{ReviewCheck, ScanChecks, Scanner};

        for api in APIS {
            for path in api.paths {
                let (import, setup) = if api.receiver {
                    let (module, class) = path.rsplit_once('.').unwrap();
                    (
                        format!("from {module} import {class}"),
                        format!("    target = {class}()\n"),
                    )
                } else {
                    (format!("import {path} as target"), String::new())
                };
                let await_prefix = if api.requires_await { "await " } else { "" };
                for group in api.methods {
                    let argument = group.arguments[0].name;
                    for method in group.names {
                        let prefix = if *method == "request" { "'GET', " } else { "" };
                        let source = format!(
                            "{import}\nasync def demo(items):\n{setup}    for item in items:\n        \
                             {await_prefix}target.{method}({prefix}{argument}=item)\n        \
                             {await_prefix}target.{method}({prefix}{argument}=fixed)\n",
                        );
                        let mut scanner = Scanner::default().with_review(Some(ReviewCheck::LoopIo));
                        let result = scanner.check_file(
                            "example.py",
                            &source,
                            ScanChecks {
                                similarity: false,
                                module_size: false,
                                complexity: false,
                            },
                            Some(("example", false)),
                        );
                        assert!(result.diagnostics.is_empty(), "{source}");
                        assert_eq!(scanner.review_findings().len(), 1, "{source}");
                    }
                }
            }
        }
    }

    #[test]
    fn documented_signatures_match_the_registry() {
        let source = include_str!("../../docs/loop-io.md");
        let (_, documented) = source.split_once("<!-- registry:start -->\n").unwrap();
        let (documented, _) = documented.split_once("<!-- registry:end -->").unwrap();
        let mut rows = String::new();
        for api in APIS {
            let paths = api
                .paths
                .iter()
                .map(|path| format!("`{path}`"))
                .collect::<Vec<_>>();
            for group in api.methods {
                let names = group
                    .names
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>();
                let arguments = group
                    .arguments
                    .iter()
                    .map(|argument| {
                        argument.position.map_or_else(
                            || format!("`{}`", argument.name),
                            |position| format!("`{}` ({})", argument.name, position + 1),
                        )
                    })
                    .collect::<Vec<_>>();
                writeln!(
                    rows,
                    "| {} | {} | {} | {} |",
                    paths.join(", "),
                    names.join(", "),
                    arguments.join(", "),
                    if api.requires_await {
                        "Awaited"
                    } else {
                        "Immediate"
                    },
                )
                .unwrap();
            }
        }
        assert_eq!(
            documented
                .lines()
                .skip(3)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>(),
            rows.lines().collect::<Vec<_>>(),
        );
    }
}
