use std::collections::BTreeMap;

pub type Packages = BTreeMap<String, Vec<Target>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    Library,
    Binary,
    Test,
    Filegroup,
}

#[derive(Debug)]
pub struct Target {
    pub rule: Rule,
    pub name: String,
    pub srcs: Vec<String>,
    pub srcs_glob: Option<Vec<String>>,
    pub headers: Vec<String>,
    pub deps: Vec<String>,
    pub data: Vec<String>,
    pub resource_dirs: BTreeMap<String, String>,
    pub compiler_flags: Vec<String>,
    pub linker_flags: Vec<String>,
    pub link_whole: bool,
    pub test_main: Option<String>,
}

impl Target {
    pub fn new(rule: Rule, name: impl Into<String>) -> Self {
        Self {
            rule,
            name: name.into(),
            srcs: Vec::new(),
            srcs_glob: None,
            headers: Vec::new(),
            deps: Vec::new(),
            data: Vec::new(),
            resource_dirs: BTreeMap::new(),
            compiler_flags: Vec::new(),
            linker_flags: Vec::new(),
            link_whole: false,
            test_main: None,
        }
    }
}
