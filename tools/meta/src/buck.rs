use anyhow::Result;
use starlark_syntax::syntax::ast::{Argument, AstArgument, AstExpr, AstLiteral, Expr, Stmt};
use starlark_syntax::syntax::{AstModule, Dialect, DialectTypes};
use std::path::Path;

pub fn parse(path: &Path) -> Result<AstModule> {
    AstModule::parse_file(
        path,
        &Dialect {
            enable_types: DialectTypes::Enable,
            ..Dialect::Standard
        },
    )
    .map_err(|err| err.into_anyhow())
}

pub fn calls(ast: &AstModule) -> Vec<(&str, &[AstArgument])> {
    let mut calls = Vec::new();

    let statements = match &ast.statement().node {
        Stmt::Statements(statements) => statements.as_slice(),
        _ => std::slice::from_ref(ast.statement()),
    };

    for stmt in statements {
        if let Stmt::Expression(expr) = &stmt.node
            && let Expr::Call(function, args) = &expr.node
            && let Expr::Identifier(ident) = &function.node
        {
            calls.push((ident.node.ident.as_str(), args.args.as_slice()));
        }
    }

    calls
}

pub fn named_arg<'a>(args: &'a [AstArgument], name: &str) -> Option<&'a AstExpr> {
    args.iter().find_map(|arg| {
        if let Argument::Named(key, value) = &arg.node
            && key.node == name
        {
            Some(value)
        } else {
            None
        }
    })
}

pub fn as_string(expr: &AstExpr) -> Option<&str> {
    match &expr.node {
        Expr::Literal(AstLiteral::String(value)) => Some(value.node.as_str()),
        _ => None,
    }
}

pub fn as_string_list(expr: &AstExpr) -> Option<Vec<&str>> {
    match &expr.node {
        Expr::List(items) => items.iter().map(as_string).collect(),
        _ => None,
    }
}
