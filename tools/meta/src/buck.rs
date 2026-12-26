use crate::fs::find_files;
use crate::target::{Packages, Rule, Target};
use anyhow::{Context, Result};
use starlark_syntax::syntax::ast::{
    Argument, AssignTarget, AstArgument, AstExpr, AstLiteral, AstStmt, BinOp, Expr, Stmt,
};
use starlark_syntax::syntax::{AstModule, Dialect, DialectTypes};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 64;

const SELECTORS: &[&str] = &[
    "ovr_config//os:linux",
    "ovr_config//cpu:x86_64",
    "ovr_config//cpp:libstdc++",
    "DEFAULT",
];

const INCOMPATIBLE: &[&str] = &[
    "ovr_config//runtime:fbcode",
    "fbcode//opensource/macros:broken-in-oss",
];

fn module_path(source: &Path, package: &str, module: &str) -> Option<PathBuf> {
    let (directory, file) = if let Some(file) = module.strip_prefix(':') {
        (package, file)
    } else {
        let label = module
            .strip_prefix("@fbsource//xplat/")
            .or_else(|| module.strip_prefix("fbsource//xplat/"))
            .or_else(|| module.strip_prefix("//"))?;

        label.split_once(':')?
    };

    if !file.ends_with(".bzl") {
        return None;
    }

    let path = Path::new(directory).join(file);

    if path
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return None;
    }

    let path = source.join(path);

    path.is_file().then_some(path)
}

pub fn discover(source: &Path, exclude: &BTreeSet<PathBuf>) -> Result<Packages> {
    let files = find_files(source, exclude, |path| {
        path.file_name().is_some_and(|name| name == "BUCK")
    })?;

    let mut packages = Packages::new();
    let mut modules = BTreeMap::new();

    for file in files {
        let package = file
            .strip_prefix(source)?
            .parent()
            .context("Invalid BUCK path")?
            .to_str()
            .context("Invalid package name")?;

        let ast = parse(&file)?;

        let imports = ast
            .loads()
            .into_iter()
            .filter_map(|load| {
                let path = module_path(source, package, load.module_id)?;
                Some((path, load.symbols))
            })
            .collect::<Vec<_>>();

        for (path, _) in &imports {
            if !modules.contains_key(path) {
                modules.insert(path.clone(), parse(path)?);
            }
        }

        let mut evaluator = Evaluator::new(&ast);

        for (path, symbols) in imports {
            let module = Evaluator::new(&modules[&path]);

            for (local, original) in symbols {
                if let Some(value) = module.variable(original)
                    && matches!(&value.node, Expr::List(_) | Expr::Literal(_))
                {
                    evaluator.variables.entry(local).or_insert(value);
                }
            }
        }

        let targets = evaluate_targets(&ast, package, &evaluator);

        if !targets.is_empty() {
            packages.insert(package.to_owned(), targets);
        }
    }

    Ok(packages)
}

impl Rule {
    fn from_name(name: &str) -> Option<Self> {
        if matches!(name, "filegroup" | "buck_filegroup") {
            return Some(Self::Filegroup);
        }

        let (prefix, kind) = name.rsplit_once('_')?;
        let language = prefix.rsplit('_').next()?;

        match (language, kind) {
            ("cpp" | "cxx", "library") => Some(Self::Library),
            ("cpp" | "cxx", "binary") => Some(Self::Binary),
            ("cpp" | "cxx", "unittest" | "test") => Some(Self::Test),
            _ => None,
        }
    }
}

fn named_arg<'a>(args: &'a [AstArgument], name: &str) -> Option<&'a AstExpr> {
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

pub fn parse(path: &Path) -> Result<AstModule> {
    let dialect = Dialect {
        enable_types: DialectTypes::Enable,
        ..Dialect::Standard
    };

    let source = fs::read_to_string(path)?;
    let source = preprocess(source);

    AstModule::parse(&path.to_string_lossy(), source, &dialect).map_err(|err| err.into_anyhow())
}

fn preprocess(source: String) -> String {
    const MARKER: &str = "# @fb-only[end= ]: ";
    const OSS_ONLY: &str = "# @oss-only: ";
    const FB_ONLY: &str = "# @fb-only";

    if !source.contains(MARKER) && !source.contains(OSS_ONLY) {
        return source;
    }

    let mut output = String::with_capacity(source.len());
    let mut disabled = false;
    let mut lines = source.split_inclusive('\n').peekable();

    while let Some(line) = lines.next() {
        let trimmed = line.trim();

        if let Some(content) = trimmed.strip_prefix(MARKER) {
            if content.ends_with('(') {
                disabled = true;
            } else if content == ")" {
                disabled = false;
            }
        } else if disabled && !trimmed.is_empty() && !trimmed.starts_with('#') {
            output.push('#');
        } else if !disabled
            && trimmed.starts_with(OSS_ONLY)
            && lines
                .peek()
                .is_some_and(|next| next.trim_end().ends_with(FB_ONLY))
        {
            output.push_str(&line.replacen(OSS_ONLY, "", 1));
            lines.next();
            output.push('\n');
            continue;
        }

        output.push_str(line);
    }

    output
}

fn statements(ast: &AstModule) -> &[AstStmt] {
    match &ast.statement().node {
        Stmt::Statements(statements) => statements,
        _ => std::slice::from_ref(ast.statement()),
    }
}

fn compatible(constraints: &[&str]) -> bool {
    !constraints.iter().any(|c| INCOMPATIBLE.contains(c))
}

fn fbcode_only(expr: &AstExpr) -> bool {
    let (Expr::Tuple(items) | Expr::List(items)) = &expr.node else {
        return false;
    };

    !items.is_empty()
        && items
            .iter()
            .all(|item| matches!(&item.node, Expr::Identifier(id) if id.node.ident == "FBCODE"))
}

pub struct Evaluator<'a> {
    variables: BTreeMap<&'a str, &'a AstExpr>,
}

impl<'a> Evaluator<'a> {
    pub fn new(ast: &'a AstModule) -> Self {
        let mut variables = BTreeMap::new();

        for stmt in statements(ast) {
            if let Stmt::Assign(assign) = &stmt.node
                && let AssignTarget::Identifier(ident) = &assign.lhs.node
            {
                variables.insert(ident.node.ident.as_str(), &assign.rhs);
            }
        }

        Self { variables }
    }

    pub fn variable(&self, name: &str) -> Option<&'a AstExpr> {
        self.variables.get(name).copied()
    }

    fn boolean(&self, expr: &'a AstExpr, depth: usize) -> Option<bool> {
        if depth >= MAX_DEPTH {
            return None;
        }

        match &expr.node {
            Expr::Identifier(ident) => match ident.node.ident.as_str() {
                "True" => Some(true),
                "False" => Some(false),
                name => self.boolean(self.variable(name)?, depth + 1),
            },

            Expr::Call(function, args) => match &function.node {
                Expr::Identifier(ident)
                    if matches!(
                        ident.node.ident.as_str(),
                        "is_arvr_mode" | "is_fbcode_compatible"
                    ) && args.args.is_empty() =>
                {
                    Some(false)
                }

                Expr::Dot(object, method)
                    if matches!(
                        &object.node,
                        Expr::Identifier(ident) if ident.node.ident == "selects"
                    ) && method.node == "or_" =>
                {
                    for arg in &args.args {
                        let Argument::Positional(value) = &arg.node else {
                            return None;
                        };

                        if self.boolean(value, depth + 1)? {
                            return Some(true);
                        }
                    }

                    Some(false)
                }

                _ => None,
            },

            _ => None,
        }
    }

    pub fn string(&self, expr: &'a AstExpr) -> Option<&'a str> {
        match &self.resolve(expr, 0)?.node {
            Expr::Literal(AstLiteral::String(value)) => Some(value.node.as_str()),
            _ => None,
        }
    }

    pub fn strings(&self, expr: &'a AstExpr) -> Option<Vec<&'a str>> {
        let mut values = Vec::new();

        self.collect(expr, &mut values, 0)?;

        Some(values)
    }

    pub fn external_deps(&self, expr: &'a AstExpr) -> Option<Vec<String>> {
        let expr = self.resolve(expr, 0)?;

        let Expr::List(items) = &expr.node else {
            return None;
        };

        let mut deps = Vec::with_capacity(items.len());

        for item in items {
            let item = self.resolve(item, 0)?;

            let (package, target) = match &item.node {
                Expr::Tuple(values) => {
                    let [package, _, target] = values.as_slice() else {
                        return None;
                    };

                    (self.string(package)?, self.string(target)?)
                }

                Expr::Literal(AstLiteral::String(value)) => {
                    let name = value.node.as_str();
                    (name, name)
                }

                _ => return None,
            };

            deps.push(format!("//third-party/{package}:{target}"));
        }

        Some(deps)
    }

    pub fn headers(&self, expr: &'a AstExpr) -> Option<Vec<&'a str>> {
        let expr = self.resolve(expr, 0)?;

        let Expr::Dict(entries) = &expr.node else {
            return self.strings(expr);
        };

        let mut headers = Vec::with_capacity(entries.len());

        for (key, value) in entries {
            let name = self.string(key)?;
            let path = self.string(value)?;

            let file = path
                .strip_prefix("//:")
                .or_else(|| path.strip_prefix(':'))
                .unwrap_or(path);

            if name != file {
                return None;
            }

            headers.push(path);
        }

        Some(headers)
    }

    fn resolve(&self, expr: &'a AstExpr, depth: usize) -> Option<&'a AstExpr> {
        if depth >= MAX_DEPTH {
            return None;
        }

        match &expr.node {
            Expr::Identifier(ident) => {
                let value = self.variable(ident.node.ident.as_str())?;
                self.resolve(value, depth + 1)
            }

            Expr::If(branches) => {
                let (condition, yes, no) = &**branches;

                let value = if self.boolean(condition, depth + 1)? {
                    yes
                } else {
                    no
                };

                self.resolve(value, depth + 1)
            }

            Expr::Call(function, args) => {
                let args = args.args.as_slice();

                let method = match &function.node {
                    Expr::Identifier(ident) if ident.node.ident == "select" => "select",

                    Expr::Dot(object, method)
                        if matches!(
                            &object.node,
                            Expr::Identifier(ident) if ident.node.ident == "selects"
                        ) =>
                    {
                        method.node.as_str()
                    }

                    _ => return None,
                };

                let value = match method {
                    "select" | "with_or" => {
                        let Argument::Positional(arg) = &args.first()?.node else {
                            return None;
                        };

                        self.select(arg, depth + 1)?
                    }

                    "if_" => {
                        let [condition, yes, no] = args else {
                            return None;
                        };

                        let Argument::Positional(condition) = &condition.node else {
                            return None;
                        };

                        let branch = if self.boolean(condition, depth + 1)? {
                            yes
                        } else {
                            no
                        };

                        let Argument::Positional(value) = &branch.node else {
                            return None;
                        };

                        value
                    }

                    _ => return None,
                };

                self.resolve(value, depth + 1)
            }

            _ => Some(expr),
        }
    }

    fn select(&self, expr: &'a AstExpr, depth: usize) -> Option<&'a AstExpr> {
        if depth >= MAX_DEPTH {
            return None;
        }

        match &expr.node {
            Expr::Identifier(ident) => {
                let value = self.variable(ident.node.ident.as_str())?;
                self.select(value, depth + 1)
            }

            Expr::Dict(entries) => {
                for selector in SELECTORS {
                    for (key, value) in entries {
                        if Self::matches(key, selector) {
                            return Some(value);
                        }
                    }
                }

                None
            }

            Expr::Call(function, args)
                if matches!(
                    &function.node,
                    Expr::Identifier(ident) if ident.node.ident == "dict"
                ) =>
            {
                let Argument::Positional(arg) = &args.args.first()?.node else {
                    return None;
                };

                let dict = self.resolve(arg, depth + 1)?;

                let Expr::Dict(entries) = &dict.node else {
                    return None;
                };

                for selector in SELECTORS {
                    for arg in &args.args[1..] {
                        if let Argument::Named(key, value) = &arg.node
                            && key.node == *selector
                        {
                            return Some(value);
                        }
                    }

                    for (key, value) in entries {
                        if Self::matches(key, selector) {
                            return Some(value);
                        }
                    }
                }

                None
            }

            _ => None,
        }
    }

    fn matches(expr: &AstExpr, selector: &str) -> bool {
        match &expr.node {
            Expr::Literal(AstLiteral::String(value)) => value.node == selector,

            Expr::Tuple(items) => items.iter().any(|item| {
                matches!(
                    &item.node,
                    Expr::Literal(AstLiteral::String(value)) if value.node == selector
                )
            }),

            _ => false,
        }
    }

    fn collect(&self, expr: &'a AstExpr, values: &mut Vec<&'a str>, depth: usize) -> Option<()> {
        let expr = self.resolve(expr, depth)?;

        match &expr.node {
            Expr::List(items) => {
                for item in items {
                    values.push(self.string(item)?);
                }
            }

            Expr::Op(left, BinOp::Add, right) => {
                self.collect(left, values, depth + 1)?;
                self.collect(right, values, depth + 1)?;
            }

            _ => return None,
        }

        Some(())
    }

    pub fn glob(&self, expr: &'a AstExpr) -> Option<Vec<String>> {
        let Expr::Call(function, args) = &expr.node else {
            return None;
        };

        if !matches!(
            &function.node,
            Expr::Identifier(ident) if ident.node.ident == "glob"
        ) {
            return None;
        }

        let [arg] = args.args.as_slice() else {
            return None;
        };

        let Argument::Positional(patterns) = &arg.node else {
            return None;
        };

        Some(
            self.strings(patterns)?
                .into_iter()
                .map(str::to_owned)
                .collect(),
        )
    }

    pub fn has_default_variant(&self, expr: &'a AstExpr) -> bool {
        let Some(expr) = self.resolve(expr, 0) else {
            return false;
        };

        let Expr::List(variants) = &expr.node else {
            return false;
        };

        variants.iter().any(|variant| {
            let Expr::Tuple(items) = &variant.node else {
                return false;
            };

            let [suffix, constraints] = items.as_slice() else {
                return false;
            };

            self.string(suffix) == Some("")
                && self.strings(constraints).is_some_and(|v| v.is_empty())
        })
    }
}

pub fn targets(ast: &AstModule, package: &str) -> Vec<Target> {
    evaluate_targets(ast, package, &Evaluator::new(ast))
}

fn evaluate_targets<'a>(
    ast: &'a AstModule,
    package: &str,
    evaluator: &Evaluator<'a>,
) -> Vec<Target> {
    let mut targets = Vec::new();

    for stmt in statements(ast) {
        let Stmt::Expression(expr) = &stmt.node else {
            continue;
        };

        let Expr::Call(function, args) = &expr.node else {
            continue;
        };

        let Expr::Identifier(ident) = &function.node else {
            continue;
        };

        let args = args.args.as_slice();

        let name = match ident.node.ident.as_str() {
            "fbcode_target" => match named_arg(args, "_kind").map(|expr| &expr.node) {
                Some(Expr::Identifier(kind)) => kind.node.ident.as_str(),
                _ => continue,
            },

            "fb_dirsync_rule" => {
                let Some(expr) = named_arg(args, "fbcode_rule") else {
                    continue;
                };

                match &expr.node {
                    Expr::Identifier(kind)
                        if matches!(kind.node.ident.as_str(), "buck_filegroup" | "filegroup") =>
                    {
                        "filegroup"
                    }

                    Expr::Dot(object, field)
                        if matches!(
                            &object.node,
                            Expr::Identifier(ident) if ident.node.ident == "fb_native"
                        ) && field.node == "filegroup" =>
                    {
                        "filegroup"
                    }

                    _ => continue,
                }
            }

            name => name,
        };

        let Some(rule) = Rule::from_name(name) else {
            continue;
        };

        if rule == Rule::Filegroup {
            let public = named_arg(args, "visibility")
                .and_then(|expr| evaluator.strings(expr))
                .is_some_and(|visibility| visibility.contains(&"PUBLIC"));

            if !public || named_arg(args, "srcs").is_none() {
                continue;
            }
        }

        if let Some(variants) = named_arg(args, "suffixes_and_constraints")
            && !evaluator.has_default_variant(variants)
        {
            eprintln!("Skipping //{package}: {name} without a default variant");
            continue;
        }

        let Some(name) = named_arg(args, "name").and_then(|expr| evaluator.string(expr)) else {
            eprintln!("Skipping //{package}: {name} without a supported name");
            continue;
        };

        if named_arg(args, "platforms").is_some_and(fbcode_only)
            && let Some(modifiers) =
                named_arg(args, "modifiers").and_then(|expr| evaluator.strings(expr))
            && modifiers.iter().any(|label| label.starts_with("fbcode//"))
        {
            continue;
        }

        if let Some(expr) = named_arg(args, "target_compatible_with")
            && let Some(constraints) = evaluator.strings(expr)
            && !compatible(&constraints)
        {
            continue;
        }

        let mut target = Target::new(rule, name);
        let mut supported = true;

        for arg in args {
            let Argument::Named(key, expr) = &arg.node else {
                continue;
            };

            let key = key.node.as_str();

            let (dest, values) = match key {
                "srcs" => {
                    if let Some(patterns) = evaluator.glob(expr) {
                        target.srcs_glob = Some(patterns);
                        continue;
                    }

                    (&mut target.srcs, evaluator.strings(expr))
                }

                "headers" | "exported_headers" | "hdrs" => {
                    (&mut target.headers, evaluator.headers(expr))
                }

                "deps" | "exported_deps" | "cxx_deps" | "cxx_exported_deps" => {
                    (&mut target.deps, evaluator.strings(expr))
                }

                "external_deps" | "exported_external_deps" => {
                    if let Some(deps) = evaluator.external_deps(expr) {
                        target.deps.extend(deps);
                    } else {
                        eprintln!("//{package}:{name}: {key} = {}", expr.node);
                    }

                    continue;
                }

                "compiler_flags" | "preprocessor_flags" => {
                    (&mut target.compiler_flags, evaluator.strings(expr))
                }

                "linker_flags" | "exported_linker_flags" => {
                    (&mut target.linker_flags, evaluator.strings(expr))
                }

                "link_whole" => {
                    target.link_whole = matches!(
                        &expr.node,
                        Expr::Identifier(id) if id.node.ident == "True"
                    );
                    continue;
                }

                "test_main" => {
                    if let Some(main) = evaluator.string(expr) {
                        target.test_main = Some(main.to_owned());
                    } else {
                        eprintln!("//{package}:{name}: {key} = {}", expr.node);
                        supported = false;
                    }

                    continue;
                }

                _ => continue,
            };

            match values {
                Some(values) => dest.extend(values.into_iter().map(str::to_owned)),
                None => {
                    eprintln!("//{package}:{name}: {key} = {}", expr.node);
                    supported = false;
                }
            }
        }

        if supported {
            targets.push(target);
        }
    }

    targets
}
