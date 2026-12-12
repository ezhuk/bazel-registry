use anyhow::Result;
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
