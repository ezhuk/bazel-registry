## Meta

A Rust tool for generating [Bazel](https://bazel.build) registry overlays for select open-source C++ libraries.

The tool downloads an upstream GitHub release, parses its `BUCK` files and `CMake` configuration templates, and generates Bazel module metadata and `BUILD` files.

## Usage

Run the tool as follows:

```bash
cargo run --release -- <module> <release> [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--config <PATH>` | Configuration file. Defaults to `config/<module>.json`. |
| `--output <PATH>` | Output directory. Defaults to `../../modules`. |
| `-v, --verbose` | Show configuration and dependency details. |
| `-h, --help` | Show available options. |

## Examples

To generate the `folly` overlay:

```bash
cargo run --release -- folly 2026.11.23.00
```

The generated directory contains:

```text
folly/2026.11.23.00/
├── MODULE.bazel
├── source.json
└── overlay/
    ├── BUILD.bazel
    ├── cmake/
    │   └── BUILD.bazel
    └── folly/
        ├── BUILD.bazel
        └── ...
```

The tool calculates `SHA-256` integrity hashes for the upstream archive and generated overlay files.

When adding a new release, update the module's `metadata.json` manually.

## Configuration

Each module has a configuration file under `config/`. See [folly.json](config/folly.json) for an example.

| Field | Description |
| --- | --- |
| `source` | Upstream archive URL with a `{release}` placeholder. |
| `license` | SPDX license identifiers and license file path. |
| `dependencies` | Bazel module versions and optional target mappings. |
| `defines` | Enabled CMake configuration variables. |
| `exclude` | Directories excluded from discovery. |

Dependencies support both shorthand and detailed forms:

```json
{
  "fmt": "12.1.0",
  "lz4": {
    "version": "1.10.0.bcr.2",
    "targets": {
      "lz4": "lz4_frame"
    }
  }
}
```

The tool targets Linux `x86_64` and supports a subset of `BUCK` and `CMake` expressions. It does not execute upstream build scripts or run `CMake` configuration. Generated overlays should be validated with Bazel before publishing a new release.

## Development

Run the generator's tests:

```bash
cargo test
```

Run the archive download integration test:

```bash
cargo test --test archive -- --ignored
```

## License

The tool is licensed under the [MIT License](https://github.com/ezhuk/bazel-registry?tab=MIT-1-ov-file).
