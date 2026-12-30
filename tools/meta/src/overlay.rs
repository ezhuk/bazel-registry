use crate::config::Config;
use crate::fs::find_files;
use anyhow::{Context, Result};
use starlark_syntax::syntax::ast::{Argument, AstArgument, AstExpr, AstLiteral, Expr, Stmt};
use starlark_syntax::syntax::{AstModule, Dialect};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub type Labels = BTreeMap<String, BTreeSet<String>>;

#[derive(Debug, Default)]
pub struct Index {
    pub targets: Labels,
    pub headers: Labels,
    pub filegroups: Labels,
    pub dependencies: Labels,
    pub implementations: Labels,
}

pub struct Indexes<'a> {
    pub(crate) config: &'a Config,
    registry: &'a Path,
    modules: BTreeMap<&'a str, OnceCell<Option<Index>>>,
}

impl<'a> Indexes<'a> {
    pub fn new(registry: &'a Path, config: &'a Config) -> Self {
        let modules = config
            .dependencies
            .keys()
            .map(|name| (name.as_str(), OnceCell::new()))
            .collect();

        Self {
            config,
            registry,
            modules,
        }
    }

    pub fn get(&self, module: &str) -> Result<Option<&Index>> {
        let Some(cell) = self.modules.get(module) else {
            return Ok(None);
        };
        if let Some(cached) = cell.get() {
            return Ok(cached.as_ref());
        }

        let path = self
            .registry
            .join(module)
            .join(self.config.dependencies[module].version())
            .join("overlay");

        // Cache missing overlays too. A parse error must propagate to the caller.
        let parsed = path.is_dir().then(|| index(&path, module)).transpose()?;
        Ok(cell.get_or_init(|| parsed).as_ref())
    }

    pub(crate) fn all(&self) -> Result<BTreeMap<&str, &Index>> {
        let mut indexes = BTreeMap::new();
        for &module in self.modules.keys() {
            if let Some(index) = self.get(module)? {
                indexes.insert(module, index);
            }
        }
        Ok(indexes)
    }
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

pub fn index_library(targets: &mut Labels, module: &str, package: &str, name: &str, label: &str) {
    let key = if package.is_empty() {
        name.to_owned()
    } else {
        format!("{}_{name}", package.replace('/', "_"))
    };

    targets.entry(key).or_default().insert(label.to_owned());

    if name.starts_with(&format!("{module}_")) {
        targets
            .entry(name.to_owned())
            .or_default()
            .insert(label.to_owned());
    }

    if !package.is_empty() {
        let mut components = package.split('/');

        if components.next() != Some(module) {
            let path = components.collect::<Vec<_>>().join("_");

            let key = if path.is_empty() {
                format!("{module}_{name}")
            } else {
                format!("{module}_{path}_{name}")
            };

            targets.entry(key).or_default().insert(label.to_owned());

            if name.contains('_') && name == path {
                let key = format!("{module}_{name}");

                targets.entry(key).or_default().insert(label.to_owned());
            }
        }
    }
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

            index_library(&mut index.targets, module, package, name, &label);

            if let Some(expr) = attribute(args, "srcs")
                && let Expr::List(srcs) = &expr.node
            {
                for src in srcs.iter().filter_map(string) {
                    if src.starts_with([':', '/', '@', '$']) {
                        continue;
                    }
                    let path = Path::new(package).join(src);
                    if matches!(
                        path.extension().and_then(|ext| ext.to_str()),
                        Some("cpp" | "cc" | "cxx")
                    ) && let Some(stem) = path.with_extension("").to_str()
                    {
                        index
                            .implementations
                            .entry(stem.to_owned())
                            .or_default()
                            .insert(label.clone());
                    }
                }
            }

            if let Some(expr) = attribute(args, "deps")
                && let Expr::List(deps) = &expr.node
            {
                let dependencies = index.dependencies.entry(label.clone()).or_default();

                for dependency in deps.iter().filter_map(string) {
                    let resolved = if dependency.starts_with(':') {
                        format!("@{module}//{package}{dependency}")
                    } else if dependency.starts_with("//") {
                        format!("@{module}{dependency}")
                    } else {
                        dependency.to_owned()
                    };

                    dependencies.insert(resolved);
                }
            }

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
