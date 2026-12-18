use anyhow::Result;
use starlark_syntax::syntax::ast::{
    Argument, AssignTarget, AstArgument, AstExpr, AstLiteral, AstStmt, BinOp, Expr, Stmt,
};
use starlark_syntax::syntax::{AstModule, Dialect, DialectTypes};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn statements(ast: &AstModule) -> &[AstStmt] {
    match &ast.statement().node {
        Stmt::Statements(statements) => statements.as_slice(),
        _ => std::slice::from_ref(ast.statement()),
    }
}

fn variables(ast: &AstModule) -> BTreeMap<&str, &AstExpr> {
    let mut variables = BTreeMap::new();

    for stmt in statements(ast) {
        if let Stmt::Assign(assign) = &stmt.node
            && let AssignTarget::Identifier(ident) = &assign.lhs.node
        {
            variables.insert(ident.node.ident.as_str(), &assign.rhs);
        }
    }

    variables
}

pub fn parse(path: &Path) -> Result<AstModule> {
    let dialect = Dialect {
        enable_types: DialectTypes::Enable,
        ..Dialect::Standard
    };

    let err = match AstModule::parse_file(path, &dialect) {
        Ok(ast) => return Ok(ast),
        Err(err) => err.into_anyhow(),
    };

    if path.file_name().is_none_or(|name| name != "BUCK") {
        return Err(err);
    }

    // Folly leaves an active argument inside some commented-out export rules.
    let source = fs::read_to_string(path)?;
    let mut fixed = String::with_capacity(source.len());
    let mut in_rule = false;

    for line in source.split_inclusive('\n') {
        match line.trim() {
            "# @fb-only[end= ]: fb_dirsync_rule(" => in_rule = true,
            "# @fb-only[end= ]: )" => in_rule = false,
            "fbcode_rule = fb_native.export_file," if in_rule => fixed.push('#'),
            _ => {}
        }

        fixed.push_str(line);
    }

    if fixed == source {
        return Err(err);
    }

    AstModule::parse(&path.to_string_lossy(), fixed, &dialect).map_err(|err| err.into_anyhow())
}

pub fn calls(ast: &AstModule) -> Vec<(&str, &[AstArgument])> {
    let mut calls = Vec::new();

    for stmt in statements(ast) {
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
    let mut values = Vec::new();

    collect_strings(expr, &BTreeMap::new(), &[], &mut values, 0).then_some(values)
}

fn collect_strings<'a>(
    expr: &'a AstExpr,
    variables: &BTreeMap<&str, &'a AstExpr>,
    selectors: &[String],
    out: &mut Vec<&'a str>,
    depth: usize,
) -> bool {
    if depth > 64 {
        return false;
    }

    match &expr.node {
        Expr::List(items) => {
            let start = out.len();
            out.extend(items.iter().filter_map(as_string));
            out.len() - start == items.len()
        }

        Expr::Identifier(id) => variables
            .get(id.node.ident.as_str())
            .is_some_and(|value| collect_strings(value, variables, selectors, out, depth + 1)),

        Expr::Op(left, BinOp::Add, right) => {
            let lhs = collect_strings(left, variables, selectors, out, depth + 1);
            let rhs = collect_strings(right, variables, selectors, out, depth + 1);
            lhs && rhs
        }

        Expr::Call(function, args) => {
            let select = match &function.node {
                Expr::Identifier(id) => id.node.ident == "select",
                Expr::Dot(object, method) => {
                    matches!(
                        &object.node,
                        Expr::Identifier(id) if id.node.ident == "selects"
                    ) && method.node == "with_or"
                }
                _ => false,
            };

            if select
                && let Some(Argument::Positional(arg)) = args.args.first().map(|a| &a.node)
                && let Some(value) = select_value(arg, selectors)
            {
                return collect_strings(value, variables, selectors, out, depth + 1);
            }

            false
        }

        _ => false,
    }
}

#[derive(Default)]
pub struct Target<'a> {
    pub rule: &'a str,
    pub name: &'a str,
    pub srcs: Vec<&'a str>,
    pub headers: Vec<&'a str>,
    pub deps: Vec<&'a str>,
    pub compiler_flags: Vec<&'a str>,
    pub linker_flags: Vec<&'a str>,
    pub has_test_main: bool,
    pub link_whole: bool,
    pub defines: Vec<&'a str>,
}

pub fn targets<'a>(
    ast: &'a AstModule,
    package: &str,
    selectors: &[String],
    attributes: &'a BTreeMap<String, BTreeMap<String, Vec<String>>>,
    verbose: bool,
    mut predicate: impl FnMut(&str, &str) -> bool,
) -> Vec<Target<'a>> {
    let mut targets = Vec::new();
    let variables = variables(ast);

    for (rule, args) in calls(ast) {
        if rule == "oncall" {
            continue;
        }

        let rule = match rule {
            "fbcode_target" => match named_arg(args, "_kind").map(|expr| &expr.node) {
                Some(Expr::Identifier(ident)) => ident.node.ident.as_str(),
                _ => continue,
            },
            _ => rule,
        };

        let Some(name) = named_arg(args, "name").and_then(as_string) else {
            if verbose {
                eprintln!("Skipping //{package}: {rule} without a literal name");
            }
            continue;
        };

        if !predicate(rule, name) {
            continue;
        }

        let label = format!("//{package}:{name}");
        let replacements = attributes.get(&label);

        let mut target = Target {
            rule,
            name,
            has_test_main: named_arg(args, "test_main").is_some(),
            link_whole: matches!(
                named_arg(args, "link_whole").map(|expr| &expr.node),
                Some(Expr::Identifier(id)) if id.node.ident == "True"
            ),
            ..Target::default()
        };

        for arg in args {
            let Argument::Named(key, expr) = &arg.node else {
                continue;
            };

            let key = key.node.as_str();

            let dest = match key {
                "srcs" => &mut target.srcs,
                "headers" | "exported_headers" | "hdrs" => &mut target.headers,
                "deps" | "exported_deps" | "cxx_deps" | "cxx_exported_deps" => &mut target.deps,
                "compiler_flags" => &mut target.compiler_flags,
                "linker_flags" | "exported_linker_flags" => &mut target.linker_flags,
                _ => continue,
            };

            if let Some(values) = replacements.and_then(|attrs| attrs.get(key)) {
                dest.extend(values.iter().map(String::as_str));
                continue;
            }

            if !collect_strings(expr, &variables, selectors, dest, 0) {
                eprintln!("{label}: {key} = {}", expr.node);
            }
        }
        if let Some(defines) = replacements.and_then(|attrs| attrs.get("defines")) {
            target.defines.extend(defines.iter().map(String::as_str));
        }
        targets.push(target);
    }

    targets
}

fn select_value<'a>(expr: &'a AstExpr, selectors: &[String]) -> Option<&'a AstExpr> {
    let Expr::Dict(entries) = &expr.node else {
        return None;
    };

    for selector in selectors.iter().map(String::as_str).chain(["DEFAULT"]) {
        for (key, value) in entries {
            let matches = match &key.node {
                Expr::Tuple(items) => items.iter().any(|item| as_string(item) == Some(selector)),
                _ => as_string(key) == Some(selector),
            };

            if matches {
                return Some(value);
            }
        }
    }

    None
}
