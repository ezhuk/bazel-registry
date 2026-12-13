use anyhow::Result;
use clap::{Parser, ValueEnum};
use meta::buck::{calls, parse};
use meta::fs::find_files;
use starlark_syntax::syntax::ast::{Argument, AstLiteral, Expr};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, ValueEnum)]
enum Module {
    Fizz,
    Folly,
    Mvfst,
    Proxygen,
    Wangle,
}

#[derive(Parser)]
struct Args {
    /// Bazel module name.
    #[arg(value_enum)]
    module: Module,

    /// Upstream source directory.
    #[arg(long)]
    source: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();

    let files = find_files(&args.source, |path| {
        path.file_name().is_some_and(|name| name == "BUCK")
            || path.extension().is_some_and(|ext| ext == "bzl")
    })?;

    let mut modules = Vec::new();

    for file in &files {
        match parse(file) {
            Ok(ast) => modules.push((file, ast)),
            Err(err) => eprintln!("{err}"),
        }
    }

    let mut attributes = BTreeMap::<&str, BTreeMap<&str, usize>>::new();

    for (file, ast) in &modules {
        if file.file_name().is_some_and(|name| name == "BUCK") {
            for (function, args) in calls(ast) {
                if function != "fb_dirsync_cpp_library" {
                    continue;
                }

                for arg in args {
                    if let Argument::Named(key, value) = &arg.node {
                        let kind = match &value.node {
                            Expr::Literal(AstLiteral::String(_)) => "string",
                            Expr::Literal(_) => "literal",
                            Expr::Identifier(_) => "identifier",
                            Expr::List(_) => "list",
                            Expr::Tuple(_) => "tuple",
                            Expr::Dict(_) => "dict",
                            Expr::Call(_, _) => "call",
                            _ => "other",
                        };

                        *attributes
                            .entry(key.node.as_str())
                            .or_default()
                            .entry(kind)
                            .or_default() += 1;

                        if matches!(
                            key.node.as_str(),
                            "srcs" | "headers" | "deps" | "exported_deps"
                        ) && !matches!(&value.node, Expr::List(_))
                        {
                            println!("{}: {} = {}", file.display(), key.node, value.node);
                        }
                    }
                }
            }
        }
    }

    for (attr, types) in &attributes {
        println!("{attr}");

        for (kind, count) in types {
            println!("  {kind}: {count}");
        }
    }

    println!("\nFound {} unique attributes.", attributes.len());
    println!("Parsed {} of {} files.", modules.len(), files.len());

    Ok(())
}
