use meta::target::Packages;
use meta::{cmake, generate};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use tempfile::tempdir;

fn header_generator() -> meta::generate::Generator {
    meta::generate::Generator {
        directory: "example/lib".into(),
        outputs: vec!["example/lib/stats/Wrapper.h".into()],
        dependencies: vec!["example/lib/stats/Base.h".into()],
        command: vec![
            "${CMAKE_CURRENT_SOURCE_DIR}/stats/gen_Wrapper.sh".into(),
            "${EXAMPLE_FBCODE_ROOT}".into(),
        ],
        working_directory: None,
    }
}

#[test]
fn discovers_custom_commands() {
    let source = r#"
        add_custom_command(
            OUTPUT ${GENERATED_ROOT}/example/Generated.h
            OUTPUT ${GENERATED_ROOT}/example/Generated.cpp
            COMMAND
                ${CMAKE_CURRENT_SOURCE_DIR}/generate.sh
                ${CMAKE_CURRENT_SOURCE_DIR}/input.txt
                ${GENERATED_ROOT}/example
            DEPENDS
                ${CMAKE_CURRENT_SOURCE_DIR}/generate.sh
                ${CMAKE_CURRENT_SOURCE_DIR}/input.txt
            COMMENT "Generating source files"
        )
    "#;

    let commands = cmake::commands(source).unwrap();
    let generators = generate::commands(&commands).unwrap();

    assert_eq!(generators.len(), 1);

    let generator = &generators[0];

    assert_eq!(
        generator.outputs,
        [
            "${GENERATED_ROOT}/example/Generated.h",
            "${GENERATED_ROOT}/example/Generated.cpp",
        ]
    );

    assert_eq!(
        generator.command,
        [
            "${CMAKE_CURRENT_SOURCE_DIR}/generate.sh",
            "${CMAKE_CURRENT_SOURCE_DIR}/input.txt",
            "${GENERATED_ROOT}/example",
        ]
    );

    assert_eq!(
        generator.dependencies,
        [
            "${CMAKE_CURRENT_SOURCE_DIR}/generate.sh",
            "${CMAKE_CURRENT_SOURCE_DIR}/input.txt",
        ]
    );

    assert_eq!(generator.working_directory, None);
}

#[test]
fn discovers_python_generator() {
    let source = r#"
        add_custom_command(
            OUTPUT
                ${GENERATED_ROOT}/example/First.h
                ${GENERATED_ROOT}/example/First.cpp
                ${GENERATED_ROOT}/example/Second.h
                ${GENERATED_ROOT}/example/Second.cpp
            COMMAND
                ${EXAMPLE_PYTHON}
                ${CMAKE_CURRENT_SOURCE_DIR}/generate.py
                --output_type=cpp
                --input_files=First.txt,Second.txt
            WORKING_DIRECTORY
                ${CMAKE_CURRENT_SOURCE_DIR}/utils/
            COMMENT "Generating constants"
        )
    "#;

    let commands = cmake::commands(source).unwrap();
    let generators = generate::commands(&commands).unwrap();

    assert_eq!(generators.len(), 1);

    let generator = &generators[0];

    assert_eq!(generator.outputs.len(), 4);
    assert_eq!(generator.command.len(), 4);
    assert!(generator.dependencies.is_empty());

    assert_eq!(
        generator.working_directory.as_deref(),
        Some("${CMAKE_CURRENT_SOURCE_DIR}/utils/")
    );
}

#[test]
fn discovers_custom_targets() {
    let source = r#"
        add_custom_target(
            example-generated
            DEPENDS
                ${GENERATED_ROOT}/example/Generated.h
                ${GENERATED_ROOT}/example/Generated.cpp
        )
    "#;

    let commands = cmake::commands(source).unwrap();
    let targets = generate::targets(&commands).unwrap();

    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].name, "example-generated");

    assert_eq!(
        targets[0].dependencies,
        [
            "${GENERATED_ROOT}/example/Generated.h",
            "${GENERATED_ROOT}/example/Generated.cpp",
        ]
    );
}

#[test]
fn ignores_unrelated_commands() {
    let source = r#"
        project(example)

        example_add_library(example_core)

        add_custom_target(uninstall
            COMMAND cmake -P uninstall.cmake
        )
    "#;

    let commands = cmake::commands(source).unwrap();

    assert!(generate::commands(&commands).unwrap().is_empty());
    assert!(generate::targets(&commands).unwrap().is_empty());
}

#[test]
fn rejects_invalid_custom_commands() {
    for source in [
        "add_custom_command(OUTPUT Generated.h)",
        "add_custom_command(COMMAND generate.sh)",
        "add_custom_command(OUTPUT Generated.h COMMAND first COMMAND second)",
    ] {
        let commands = cmake::commands(source).unwrap();

        assert!(generate::commands(&commands).is_err());
    }
}

#[test]
fn discovers_generators() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::create_dir_all(source.join("example/lib")).unwrap();

    fs::write(
        source.join("example/lib/CMakeLists.txt"),
        r#"
            add_custom_command(
                OUTPUT
                    ${EXAMPLE_GENERATED_ROOT}/example/lib/Generated.h
                    ${EXAMPLE_GENERATED_ROOT}/example/lib/Generated.cpp
                COMMAND
                    ${CMAKE_CURRENT_SOURCE_DIR}/generate.sh
                DEPENDS
                    ${CMAKE_CURRENT_SOURCE_DIR}/input.txt
                    ${EXAMPLE_FBCODE_ROOT}/example/template.h
                WORKING_DIRECTORY
                    ${CMAKE_CURRENT_SOURCE_DIR}/utils/
            )

            add_custom_target(
                example-generated
                DEPENDS
                    ${EXAMPLE_GENERATED_ROOT}/example/lib/Generated.h
                    ${EXAMPLE_GENERATED_ROOT}/example/lib/Generated.cpp
            )
        "#,
    )
    .unwrap();

    let exclude = BTreeSet::new();
    let project = cmake::discover(source, &exclude, &Packages::new()).unwrap();
    let generators = generate::discover(&project).unwrap();

    assert_eq!(generators.commands.len(), 1);
    assert_eq!(generators.targets.len(), 1);
    assert_eq!(generators.outputs.len(), 2);

    let generator = &generators.commands[0];

    assert_eq!(generator.directory, PathBuf::from("example/lib"));

    assert_eq!(
        generator.outputs,
        [
            PathBuf::from("example/lib/Generated.h"),
            PathBuf::from("example/lib/Generated.cpp"),
        ]
    );

    assert_eq!(
        generator.dependencies,
        [
            PathBuf::from("example/lib/input.txt"),
            PathBuf::from("example/template.h"),
        ]
    );

    assert_eq!(
        generator.working_directory,
        Some(PathBuf::from("example/lib/utils"))
    );

    assert_eq!(generators.targets[0].name, "example-generated");

    assert_eq!(
        generators.targets[0].dependencies,
        ["example/lib/Generated.h", "example/lib/Generated.cpp",]
    );
}

#[test]
fn rejects_duplicate_outputs() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::write(
        source.join("CMakeLists.txt"),
        r#"
            add_custom_command(
                OUTPUT ${EXAMPLE_GENERATED_ROOT}/Generated.h
                COMMAND first.sh
            )

            add_custom_command(
                OUTPUT ${EXAMPLE_GENERATED_ROOT}/Generated.h
                COMMAND second.sh
            )
        "#,
    )
    .unwrap();

    let exclude = BTreeSet::new();
    let project = cmake::discover(source, &exclude, &Packages::new()).unwrap();
    let error = generate::discover(&project).unwrap_err();

    assert!(error.to_string().contains("Duplicate generated output"));
}

#[test]
fn excludes_generators() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::create_dir_all(source.join("excluded")).unwrap();

    fs::write(
        source.join("excluded/CMakeLists.txt"),
        r#"
            add_custom_command(
                OUTPUT ${EXAMPLE_GENERATED_ROOT}/Generated.h
                COMMAND generate.sh
            )
        "#,
    )
    .unwrap();

    let exclude = BTreeSet::from([PathBuf::from("excluded")]);

    let project = cmake::discover(source, &exclude, &Packages::new()).unwrap();
    let generators = generate::discover(&project).unwrap();

    assert!(generators.commands.is_empty());
    assert!(generators.targets.is_empty());
    assert!(generators.outputs.is_empty());
}

#[test]
fn recognizes_header_script() {
    let generator = meta::generate::Generator {
        directory: "example/lib".into(),
        outputs: vec!["example/lib/stats/Wrapper.h".into()],
        dependencies: vec!["example/lib/stats/Base.h".into()],
        command: vec![
            "${CMAKE_CURRENT_SOURCE_DIR}/stats/gen_Wrapper.sh".into(),
            "${EXAMPLE_FBCODE_ROOT}".into(),
        ],
        working_directory: None,
    };

    assert_eq!(
        generator.header_script(),
        Some("example/lib/stats/gen_Wrapper.sh".into())
    );
}

#[test]
fn rejects_unrelated_header_script() {
    let generator = meta::generate::Generator {
        directory: "example/lib".into(),
        outputs: vec!["example/lib/stats/Wrapper.h".into()],
        dependencies: vec![],
        command: vec![
            "${CMAKE_CURRENT_SOURCE_DIR}/stats/other.sh".into(),
            "${EXAMPLE_FBCODE_ROOT}".into(),
        ],
        working_directory: None,
    };

    assert_eq!(generator.header_script(), None);
}

#[test]
fn recognizes_perfect_hash_script() {
    let generator = meta::generate::Generator {
        directory: "example/lib".into(),
        outputs: vec![
            "example/lib/http/Headers.h".into(),
            "example/lib/http/Headers.cpp".into(),
        ],
        dependencies: vec![
            "example/lib/http/gen_Headers.sh".into(),
            "example/lib/http/Headers.txt".into(),
            "example/lib/utils/gen_perfect_hash_table.sh".into(),
            "example/lib/utils/perfect_hash_table_template.h".into(),
            "example/lib/utils/perfect_hash_table_template.cpp.gperf".into(),
        ],
        command: vec![
            "${CMAKE_CURRENT_SOURCE_DIR}/http/gen_Headers.sh".into(),
            "${CMAKE_CURRENT_SOURCE_DIR}/http/Headers.txt".into(),
            "${EXAMPLE_FBCODE_ROOT}".into(),
            "${EXAMPLE_GENERATED_ROOT}/example/lib/http".into(),
        ],
        working_directory: None,
    };

    assert_eq!(
        generator.perfect_hash_script(),
        Some("example/lib/http/gen_Headers.sh".into())
    );
}

#[test]
fn resolves_generated_sources() {
    use meta::target::{Rule, Target};
    use std::collections::BTreeSet;

    let mut library = Target::new(Rule::Library, "common_headers");

    library
        .srcs
        .push("${EXAMPLE_GENERATED_ROOT}/example/lib/http/Headers.cpp".into());

    let mut packages = Packages::new();

    packages.insert("example/lib".into(), vec![library]);

    packages.insert(
        "example/lib/http".into(),
        vec![Target::new(Rule::Library, "headers")],
    );

    let outputs = BTreeSet::from([
        "example/lib/http/Headers.cpp".into(),
        "example/lib/http/Headers.h".into(),
    ]);

    meta::generate::resolve_sources(&mut packages, &outputs).unwrap();

    let library = &packages["example/lib"][0];

    assert_eq!(library.srcs, ["//example/lib/http:Headers.cpp"]);

    assert_eq!(library.deps, ["//example/lib/http:headers"]);

    assert_eq!(packages["example/lib/http"][0].headers, ["Headers.h"]);
}

#[test]
fn preserves_unknown_generated_sources() {
    use meta::target::{Rule, Target};
    use std::collections::BTreeSet;

    let source = "${EXAMPLE_GENERATED_ROOT}/example/lib/Unknown.cpp";

    let mut library = Target::new(Rule::Library, "example");
    library.srcs.push(source.into());

    let mut packages = Packages::new();

    packages.insert("example/lib".into(), vec![library]);

    meta::generate::resolve_sources(&mut packages, &BTreeSet::new()).unwrap();

    assert_eq!(packages["example/lib"][0].srcs, [source]);
    assert!(packages["example/lib"][0].deps.is_empty());
}

#[test]
fn recognizes_trace_constants() {
    let generator = meta::generate::Generator {
        directory: "example/lib".into(),
        outputs: vec![
            "example/lib/utils/Event.h".into(),
            "example/lib/utils/Event.cpp".into(),
            "example/lib/utils/Field.h".into(),
            "example/lib/utils/Field.cpp".into(),
        ],
        dependencies: vec![],
        command: vec![
            "${EXAMPLE_PYTHON}".into(),
            "${CMAKE_CURRENT_SOURCE_DIR}/utils/gen_trace_event_constants.py".into(),
            "--output_type=cpp".into(),
            "--input_files=samples/Event.txt,samples/Field.txt".into(),
            "--output_scope=example".into(),
            "--header_path=example/lib/utils".into(),
            "--install_dir=${EXAMPLE_GENERATED_ROOT}/example/lib/utils".into(),
            "--fbcode_dir=${EXAMPLE_FBCODE_ROOT}".into(),
        ],
        working_directory: Some("example/lib/utils".into()),
    };

    let trace = generator.trace_constants().unwrap();

    assert_eq!(trace.directory, std::path::Path::new("example/lib/utils"));

    assert_eq!(trace.script, "gen_trace_event_constants.py");

    assert_eq!(trace.inputs, ["samples/Event.txt", "samples/Field.txt"]);

    assert_eq!(trace.scope, "example");
    assert_eq!(trace.header_path, "example/lib/utils");
}

#[test]
fn resolves_custom_target() {
    use meta::generate::{CustomTarget, Generators};

    let generators = Generators {
        commands: vec![header_generator()],
        targets: vec![CustomTarget {
            name: "example-generated".into(),
            dependencies: vec!["example/lib/stats/Wrapper.h".into()],
        }],
        ..Default::default()
    };

    assert!(generators.resolved_targets().contains("example-generated"));
}

#[test]
fn preserves_partially_resolved_custom_target() {
    use meta::generate::{CustomTarget, Generators};

    let generators = Generators {
        commands: vec![header_generator()],
        targets: vec![CustomTarget {
            name: "example-generated".into(),
            dependencies: vec![
                "example/lib/stats/Wrapper.h".into(),
                "example/lib/stats/Unknown.h".into(),
            ],
        }],
        ..Default::default()
    };

    assert!(generators.resolved_targets().is_empty());
}

#[test]
fn preserves_empty_custom_target() {
    use meta::generate::{CustomTarget, Generators};

    let generators = Generators {
        targets: vec![CustomTarget {
            name: "example-generated".into(),
            dependencies: vec![],
        }],
        ..Default::default()
    };

    assert!(generators.resolved_targets().is_empty());
}

#[test]
fn discovers_configured_source() {
    use std::fs;
    use std::path::Path;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/lib/client")).unwrap();
    fs::create_dir_all(root.join("example/lib/data")).unwrap();

    fs::write(root.join("example/lib/data/input.txt"), "example data\n").unwrap();

    fs::write(
        root.join("example/lib/client/Embedded.cpp.in"),
        "const char* data = R\"(\n@CONTENT@\n)\";",
    )
    .unwrap();

    let commands = meta::cmake::commands(
        r#"
        set(INPUT ${CMAKE_CURRENT_SOURCE_DIR}/data/input.txt)

        file(READ ${INPUT} CONTENT)

        configure_file(
            ${CMAKE_CURRENT_SOURCE_DIR}/client/Embedded.cpp.in
            ${EXAMPLE_GENERATED_ROOT}/example/lib/client/Embedded.cpp
            @ONLY
        )

        target_sources(example_client_obj PRIVATE
            ${EXAMPLE_GENERATED_ROOT}/example/lib/client/Embedded.cpp
        )
        "#,
    )
    .unwrap();

    let sources =
        meta::generate::configured_sources(root, Path::new("example/lib"), &commands).unwrap();

    assert_eq!(sources.len(), 1);

    let source = &sources[0];

    assert_eq!(source.target, "example_client");

    assert_eq!(
        source.template,
        Path::new("example/lib/client/Embedded.cpp.in")
    );

    assert_eq!(source.output, Path::new("example/lib/client/Embedded.cpp"));

    assert_eq!(
        source.substitutions["CONTENT"],
        Path::new("example/lib/data/input.txt")
    );
}

#[test]
fn discovers_generator_template_includes() {
    use meta::generate::Generators;
    use std::fs;
    use std::path::Path;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/lib/stats")).unwrap();

    fs::write(
        root.join("example/lib/stats/Base.h"),
        r#"
            #include <example/utils/Export.h>
            #include <folly/String.h>
            #include "%%header%%"
        "#,
    )
    .unwrap();

    let generators = Generators {
        commands: vec![header_generator()],
        ..Default::default()
    };

    let includes = generators.template_includes(root).unwrap();

    let headers = &includes[Path::new("example/lib/stats/Wrapper.h")];

    assert_eq!(headers.len(), 2);
    assert!(headers.contains("example/utils/Export.h"));
    assert!(headers.contains("folly/String.h"));
}
