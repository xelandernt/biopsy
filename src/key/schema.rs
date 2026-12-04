//! Field schema for ruff_python_ast 0.0.10. Field order is part of the key.

use super::{Encoder, TokenKind, WriteKey};
use ruff_python_ast::*;

// Exhaustive destructuring (without `..`) forces a review when Ruff adds a
// field. `[...]` marks a length-prefixed list; `skip` marks parser metadata.
macro_rules! record {
    ($ty:ident {} skip { $($ignored:ident),* }) => {
        impl WriteKey for $ty {
            fn write(&self, _: &mut Encoder<'_>) {
                let Self { $($ignored: _,)* } = self;
            }
        }
    };
    ($ty:ident { $($([$list:ident])? $($field:ident)?),+ } skip { $($ignored:ident),* }) => {
        impl WriteKey for $ty {
            fn write(&self, out: &mut Encoder<'_>) {
                let Self { $($($list,)? $($field,)?)* $($ignored: _,)* } = self;
                $($(out.field_list($list, TokenKind::List(stringify!($list)));)?
                  $($field.write_field(out, stringify!($field));)?)*
            }
        }
    };
}

// A tag is local to the statically known node/field type. No Rust enum layout,
// type-name string, or source spelling is embedded in the key.
macro_rules! variants {
    ($ty:ident { $($variant:ident $(($payload:ident))?),+ $(,)? }) => {
        impl WriteKey for $ty {
            fn write(&self, out: &mut Encoder<'_>) {
                #[repr(u8)]
                #[allow(clippy::enum_variant_names)] // mirrors Ruff's variant names
                enum Tag { $($variant),+ }
                match self {
                    $(Self::$variant $(($payload))? => {
                        out.variant::<Self>(Tag::$variant as u8);
                        $($payload.write(out);)?
                    })+
                }
            }
        }
    };
}

variants!(Stmt {
    FunctionDef(node),
    ClassDef(node),
    Return(node),
    Delete(node),
    TypeAlias(node),
    Assign(node),
    AugAssign(node),
    AnnAssign(node),
    For(node),
    While(node),
    If(node),
    With(node),
    Match(node),
    Raise(node),
    Try(node),
    Assert(node),
    Import(node),
    ImportFrom(node),
    Global(node),
    Nonlocal(node),
    Expr(node),
    Pass(node),
    Break(node),
    Continue(node),
    IpyEscapeCommand(node),
});

variants!(Expr {
    BoolOp(node),
    Named(node),
    BinOp(node),
    UnaryOp(node),
    Lambda(node),
    If(node),
    Dict(node),
    Set(node),
    ListComp(node),
    SetComp(node),
    DictComp(node),
    Generator(node),
    Await(node),
    Yield(node),
    YieldFrom(node),
    Compare(node),
    Call(node),
    FString(node),
    TString(node),
    StringLiteral(node),
    BytesLiteral(node),
    NumberLiteral(node),
    BooleanLiteral(node),
    NoneLiteral(node),
    EllipsisLiteral(node),
    Attribute(node),
    Subscript(node),
    Starred(node),
    Name(node),
    List(node),
    Tuple(node),
    Slice(node),
    IpyEscapeCommand(node),
});

variants!(ExceptHandler {
    ExceptHandler(node),
});

variants!(Pattern {
    MatchValue(node),
    MatchSingleton(node),
    MatchSequence(node),
    MatchMapping(node),
    MatchClass(node),
    MatchStar(node),
    MatchAs(node),
    MatchOr(node),
});

variants!(TypeParam {
    TypeVar(node),
    TypeVarTuple(node),
    ParamSpec(node),
});

variants!(ExprContext {
    Load,
    Store,
    Del,
    Invalid,
});

variants!(BoolOp { And, Or });

variants!(Operator {
    Add,
    Sub,
    Mult,
    MatMult,
    Div,
    Mod,
    Pow,
    LShift,
    RShift,
    BitOr,
    BitXor,
    BitAnd,
    FloorDiv,
});

variants!(UnaryOp {
    Invert,
    Not,
    UAdd,
    USub,
});

variants!(CmpOp {
    Eq,
    NotEq,
    Lt,
    LtE,
    Gt,
    GtE,
    Is,
    IsNot,
    In,
    NotIn,
});

variants!(IpyEscapeKind {
    Shell,
    ShCap,
    Help,
    Help2,
    Magic,
    Magic2,
    Quote,
    Quote2,
    Paren,
});

variants!(Singleton { None, True, False });

variants!(ConversionFlag {
    None,
    Str,
    Ascii,
    Repr,
});

record!(StmtClassDef { [decorator_list], name, type_params, arguments, [body] } skip { node_index, range });
record!(StmtReturn { value } skip { node_index, range });
record!(StmtDelete { [targets] } skip { node_index, range });
record!(StmtTypeAlias { name, type_params, value } skip { node_index, range });
record!(StmtAssign { [targets], value } skip { node_index, range });
record!(StmtAugAssign { target, op, value } skip { node_index, range });
record!(StmtAnnAssign { target, annotation, value, simple } skip { node_index, range });
record!(StmtFor { is_async, target, iter, [body], [orelse] } skip { node_index, range });
record!(StmtWhile { test, [body], [orelse] } skip { node_index, range });
record!(StmtIf { test, [body], [elif_else_clauses] } skip { node_index, range });
record!(StmtWith { is_async, [items], [body] } skip { node_index, range });
record!(StmtMatch { subject, [cases] } skip { node_index, range });
record!(StmtRaise { exc, cause } skip { node_index, range });
record!(StmtTry { [body], [handlers], [orelse], [finalbody], is_star } skip { node_index, range });
record!(StmtAssert { test, msg } skip { node_index, range });
record!(StmtImport { [names], is_lazy } skip { node_index, range });
record!(StmtImportFrom { module, [names], level, is_lazy } skip { node_index, range });
record!(StmtGlobal { [names] } skip { node_index, range });
record!(StmtNonlocal { [names] } skip { node_index, range });
record!(StmtExpr { value } skip { node_index, range });
record!(StmtPass {  } skip { node_index, range });
record!(StmtBreak {  } skip { node_index, range });
record!(StmtContinue {  } skip { node_index, range });
record!(StmtIpyEscapeCommand { kind, value } skip { node_index, range });
record!(ExprBoolOp { op, [values] } skip { node_index, range });
record!(ExprNamed { target, value } skip { node_index, range });
record!(ExprBinOp { left, op, right } skip { node_index, range });
record!(ExprUnaryOp { op, operand } skip { node_index, range });
record!(ExprLambda { parameters, body } skip { node_index, range });
record!(ExprIf { test, body, orelse } skip { node_index, range });
record!(ExprDict { [items] } skip { node_index, range });
record!(ExprSet { [elts] } skip { node_index, range });
record!(ExprListComp { elt, [generators] } skip { node_index, range });
record!(ExprSetComp { elt, [generators] } skip { node_index, range });
record!(ExprDictComp { key, value, [generators] } skip { node_index, range });
record!(ExprGenerator { elt, [generators] } skip { node_index, range, parenthesized });
record!(ExprAwait { value } skip { node_index, range });
record!(ExprYield { value } skip { node_index, range });
record!(ExprYieldFrom { value } skip { node_index, range });
record!(ExprCompare { left, [ops], [comparators] } skip { node_index, range });
record!(ExprCall { func, arguments } skip { node_index, range_start });
record!(ExprNumberLiteral { value } skip { node_index, range });
record!(ExprBooleanLiteral { value } skip { node_index, range });
record!(ExprNoneLiteral {  } skip { node_index, range });
record!(ExprEllipsisLiteral {  } skip { node_index, range });
record!(ExprAttribute { value, attr, ctx } skip { node_index, range });
record!(ExprSubscript { value, slice, ctx } skip { node_index, range });
record!(ExprStarred { value, ctx } skip { node_index, range });
record!(ExprName { id, ctx } skip { node_index, range });
record!(ExprList { [elts], ctx } skip { node_index, range });
record!(ExprSlice { lower, upper, step } skip { node_index, range });
record!(ExprIpyEscapeCommand { kind, value } skip { node_index, range });
record!(ExceptHandlerExceptHandler { type_, name, [body] } skip { range, node_index });
record!(PatternMatchValue { value } skip { node_index, range });
record!(PatternMatchSingleton { value } skip { node_index, range });
record!(PatternMatchSequence { [patterns] } skip { node_index, range });
record!(PatternMatchMapping { [keys], [patterns], rest } skip { node_index, range });
record!(PatternMatchClass { cls, arguments } skip { node_index, range });
record!(PatternMatchStar { name } skip { node_index, range });
record!(PatternMatchAs { pattern, name } skip { node_index, range });
record!(PatternMatchOr { [patterns] } skip { node_index, range });
record!(TypeParamTypeVar { name, bound, default } skip { node_index, range });
record!(TypeParamTypeVarTuple { name, default } skip { node_index, range });
record!(TypeParamParamSpec { name, default } skip { node_index, range });
record!(ElifElseClause { test, [body] } skip { range, node_index });
record!(DictItem { key, value } skip {  });
record!(Comprehension { target, iter, [ifs], is_async } skip { range, node_index });
record!(Parameter { name, annotation } skip { range, node_index });
record!(Keyword { arg, value } skip { range, node_index });
record!(Alias { name, asname } skip { range, node_index });
record!(WithItem { context_expr, optional_vars } skip { range, node_index });
record!(MatchCase { pattern, guard, [body] } skip { range, node_index });
record!(PatternArguments { [patterns], [keywords] } skip { range, node_index });
record!(PatternKeyword { attr, pattern } skip { range, node_index });
record!(Decorator { expression } skip { range, node_index });
record!(Parameters { [posonlyargs], [args], vararg, [kwonlyargs], kwarg } skip { range, node_index });
record!(ParameterWithDefault { parameter, default } skip { range, node_index });
record!(TypeParams { [type_params] } skip { range, node_index });

impl WriteKey for ExprTuple {
    fn write(&self, out: &mut Encoder<'_>) {
        let Self {
            node_index: _,
            range: _,
            elts,
            ctx,
            parenthesized: _,
        } = self;
        #[repr(u8)]
        enum Tag {
            Tuple,
            StringizedAnnotation,
        }
        // Decode the synthetic wrapper from scope::rewrite here. The NUL
        // sentinel cannot be a parsed identifier and is not part of the key.
        if let [Expr::Name(marker), annotation] = elts.as_slice()
            && marker.id.as_str() == "\0stringized-annotation"
        {
            out.variant::<Self>(Tag::StringizedAnnotation as u8);
            out.write_stringized_annotation(annotation);
        } else {
            out.variant::<Self>(Tag::Tuple as u8);
            out.list(elts);
            ctx.write(out);
        }
    }
}
