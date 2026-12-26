use crate::fs::find_files;
use anyhow::{Context, Result};
use starlark_syntax::syntax::ast::{Argument, AstArgument, AstExpr, AstLiteral, Expr, Stmt};
use starlark_syntax::syntax::{AstModule, Dialect};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub type Labels = BTreeMap<String, BTreeSet<String>>;

#[derive(Debug, Default)]
pub struct Index {
    pub targets: Labels,
    pub headers: Labels,
    pub filegroups: Labels,
}

fn string(expr: &AstExpr) -> Option<&str> {
    match &expr.node {
        Expr::Literal(AstLiteral::String(value)) => Some(value.node.as_str()),
        _ => None,
    }
}

fn attribute<'a>(args: &'a [AstArgument], name: &str) -> Option<&'a AstExpr> {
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

pub fn index(overlay: &Path, module: &str) -> Result<Index> {
    let files = find_files(overlay, &BTreeSet::new(), |path| {
        matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("BUILD" | "BUILD.bazel")
        )
    })?;

    let mut index = Index::default();

    for file in files {
        let package = file
            .strip_prefix(overlay)?
            .parent()
            .context("Invalid BUILD path")?
            .to_str()
            .context("Invalid package name")?;

        let contents = fs::read_to_string(&file)
            .with_context(|| format!("Failed to read {}", file.display()))?;

        let ast = AstModule::parse(&file.to_string_lossy(), contents, &Dialect::Standard)
            .map_err(|err| err.into_anyhow())?;

        let statements = match &ast.statement().node {
            Stmt::Statements(statements) => statements.as_slice(),
            _ => std::slice::from_ref(ast.statement()),
        };

        for statement in statements {
            let Stmt::Expression(expr) = &statement.node else {
                continue;
            };

            let Expr::Call(function, args) = &expr.node else {
                continue;
            };

            let Expr::Identifier(ident) = &function.node else {
                continue;
            };

            let kind = ident.node.ident.as_str();

            if !matches!(kind, "cc_library" | "filegroup") {
                continue;
            }

            let args = args.args.as_slice();

            let Some(name) = attribute(args, "name").and_then(string) else {
                continue;
            };

            let label = format!("@{module}//{package}:{name}");

            if kind == "filegroup" {
                index
                    .filegroups
                    .entry(package.to_owned())
                    .or_default()
                    .insert(label);

                continue;
            }

            let key = if package.is_empty() {
                name.to_owned()
            } else {
                format!("{}_{name}", package.replace('/', "_"))
            };

            index.targets.entry(key).or_default().insert(label.clone());

            let prefix = attribute(args, "include_prefix")
                .and_then(string)
                .unwrap_or(package);

            for field in ["hdrs", "textual_hdrs"] {
                let Some(expr) = attribute(args, field) else {
                    continue;
                };

                let Expr::List(headers) = &expr.node else {
                    continue;
                };

                for header in headers.iter().filter_map(string) {
                    if header.starts_with([':', '/', '@']) {
                        continue;
                    }

                    let path = if prefix.is_empty() {
                        header.to_owned()
                    } else {
                        format!("{prefix}/{header}")
                    };

                    index.headers.entry(path).or_default().insert(label.clone());
                }
            }
        }
    }

    Ok(index)
}
