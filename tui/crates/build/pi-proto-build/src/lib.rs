mod debug_redact;
pub mod find_protoc;

use anyhow::Context;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Find the protoc well-known types include directory.
///
/// When PROTOC is set (e.g., in Bazel), the include directory is typically
/// at `../include` relative to the `bin/protoc` binary. For example:
/// - PROTOC = `/path/to/external/protoc_linux_x86_64/bin/protoc`
/// - Include = `/path/to/external/protoc_linux_x86_64/include`
///
/// This is needed because Bazel places the protoc binary and include files
/// in separate locations within the sandbox, and protoc doesn't automatically
/// find them without an explicit -I flag.
fn find_protoc_include_dir(protoc: Option<&Path>) -> Option<PathBuf> {
    let protoc = protoc?;

    // protoc is typically at .../bin/protoc, so include is at .../include
    let parent = protoc.parent()?; // .../bin
    let grandparent = parent.parent()?; // .../
    let include_dir = grandparent.join("include");

    if include_dir.is_dir() {
        Some(include_dir)
    } else {
        None
    }
}

/// Reads the file that `protoc --dependency_out` writes: `<descriptor_out>: <dep> \` then one
/// dependency per line, each but the last ending with ` \`. Returns the dependencies, without
/// protoc's own well-known types (their absolute paths would make the output depend on where
/// protoc is installed).
///
/// `target` is the `--descriptor_set_out` path as it was passed; on Windows it holds a drive
/// colon, so the line is split after the whole target, not at the first colon. The target is
/// compared with either kind of slash, in case protoc writes it with the other one.
fn parse_dependency_file<'a>(output: &'a str, target: &str) -> anyhow::Result<Vec<&'a str>> {
    let slashes = |s: &str| s.replace('\\', "/");
    let head = format!("{}:", slashes(target));
    // `replace` swaps one ASCII byte for another, so the lengths, and the index below, agree.
    if !slashes(output).starts_with(&head) {
        return Err(anyhow::anyhow!(
            "protoc dependency output must start with {target}: {output:?}"
        ));
    }
    let rest = &output[head.len()..];
    let mut dependencies = Vec::new();
    for line in rest.lines() {
        let line = line.trim();
        let line = line.strip_suffix('\\').unwrap_or(line).trim_end();
        if line.is_empty() {
            continue;
        }
        // Depending on absolute paths like
        // /Users/user/homebrew/Cellar/protobuf/29.1/include/google/protobuf/timestamp.proto
        // is valid, but we want to have output more deterministic.
        if line
            .replace('\\', "/")
            .contains("/include/google/protobuf/")
        {
            continue;
        }
        dependencies.push(line);
    }
    if dependencies.is_empty() {
        return Err(anyhow::anyhow!(
            "protoc dependency output is empty: {output:?}"
        ));
    }
    Ok(dependencies)
}

pub struct PiProtoBuilder {
    builder: tonic_prost_build::Builder,
    file_descriptor_set_path: Option<PathBuf>,
    gen_pbjson: bool,
    pbjson_ignore_unknown_fields: bool,
    pbjson_preserve_proto_field_names: bool,
    pbjson_exclude: Vec<String>,
    honor_debug_redact: bool,
}

impl PiProtoBuilder {
    fn map_builder(
        self,
        f: impl FnOnce(tonic_prost_build::Builder) -> tonic_prost_build::Builder,
    ) -> Self {
        Self {
            builder: f(self.builder),
            ..self
        }
    }

    pub fn btree_map<S: AsRef<str>>(self, paths: impl IntoIterator<Item = S>) -> Self {
        self.map_builder(|b| paths.into_iter().fold(b, |b, path| b.btree_map(path)))
    }

    pub fn bytes<S: AsRef<str>>(self, paths: impl IntoIterator<Item = S>) -> Self {
        self.map_builder(|b| paths.into_iter().fold(b, |b, path| b.bytes(path)))
    }

    pub fn extern_path(self, proto_path: impl AsRef<str>, rust_path: impl AsRef<str>) -> Self {
        self.map_builder(|b| b.extern_path(proto_path, rust_path))
    }

    pub fn file_descriptor_set_path(mut self, path: impl AsRef<Path>) -> Self {
        self.file_descriptor_set_path = Some(path.as_ref().to_path_buf());
        self.map_builder(|b| b.file_descriptor_set_path(path))
    }

    pub fn gen_pbjson(mut self) -> Self {
        self.gen_pbjson = true;
        self
    }

    pub fn pbjson_ignore_unknown_fields(mut self) -> Self {
        self.pbjson_ignore_unknown_fields = true;
        self
    }

    /// Serialize JSON using the original proto field names (snake_case) instead
    /// of the proto3-JSON default (camelCase). Deserialization still accepts
    /// both casings, so this is backward-compatible with already-stored
    /// camelCase documents.
    pub fn pbjson_preserve_proto_field_names(mut self) -> Self {
        self.pbjson_preserve_proto_field_names = true;
        self
    }

    /// Skip pbjson serde generation for these fully-qualified proto type
    /// prefixes (e.g. `.model_config.RateLimit`). Use when a type is
    /// `extern_path`'d into another crate that already provides its pbjson serde
    /// impls, but the enclosing package's serde is still generated here —
    /// otherwise pbjson would emit an orphan `impl Serialize for <foreign type>`.
    /// Matching is segment-based, so `.pkg.Foo` does not match `.pkg.FooBar`.
    pub fn pbjson_exclude<S: Into<String>>(
        mut self,
        prefixes: impl IntoIterator<Item = S>,
    ) -> Self {
        self.pbjson_exclude
            .extend(prefixes.into_iter().map(Into::into));
        self
    }

    pub fn generate_default_stubs(self, enable: bool) -> Self {
        self.map_builder(|b| b.generate_default_stubs(enable))
    }

    /// Honor the protobuf `debug_redact` field option: annotated fields
    /// print as `***` in `Debug`. The crate must also depend on `veil`.
    pub fn honor_debug_redact(mut self) -> Self {
        self.honor_debug_redact = true;
        self
    }

    pub fn type_attribute(self, path: impl AsRef<str>, attr: impl AsRef<str>) -> Self {
        self.map_builder(|b| b.type_attribute(path, attr))
    }

    pub fn field_attribute(self, path: impl AsRef<str>, attr: impl AsRef<str>) -> Self {
        self.map_builder(|b| b.field_attribute(path, attr))
    }

    // tonic-build generation of `rerun-if-changed` is lazy and incorrect.
    // - everything is invalidated when anything inside include directories is changed
    // - also they compute paths incorrectly: assuming paths are relative to current directory
    //   rather than
    fn emit_rerun_if_changed<'a>(
        protoc: Option<&Path>,
        protoc_include_dir: Option<&Path>,
        protos: impl IntoIterator<Item = &'a Path>,
        includes: impl IntoIterator<Item = &'a Path>,
    ) -> anyhow::Result<()> {
        let includes = Vec::from_iter(includes);

        if let Some(protoc) = protoc {
            println!(
                "cargo:rerun-if-changed={}",
                protoc.to_str().context("protoc path not UTF-8")?
            );
        }

        // protoc writes the dependency list to a file of ours, not to `/dev/stdout`: Windows has no
        // `/dev/stdout` and no `/dev/null`, and a build script that needed them made the whole
        // workspace fail to build on native Windows (audit RM-15).
        let scratch = tempfile::TempDir::new().context("temporary directory for protoc")?;
        let descriptor_out = scratch.path().join("deps.pb");
        let dependency_out = scratch.path().join("deps.d");
        let descriptor_out_str = descriptor_out
            .to_str()
            .context("temporary path not UTF-8")?;

        // Can only process one input file when using --dependency_out=FILE.
        for proto in protos {
            let mut command = Command::new(protoc.unwrap_or(Path::new("protoc")));
            command
                .arg(format!(
                    "--dependency_out={}",
                    dependency_out
                        .to_str()
                        .context("temporary path not UTF-8")?
                ))
                .arg(format!("--descriptor_set_out={descriptor_out_str}"));

            // Add protoc's well-known types include directory first (if found).
            // This is needed for Bazel sandboxed builds where protoc and its
            // include files are in different locations.
            if let Some(include_dir) = protoc_include_dir {
                command.arg(format!(
                    "-I{}",
                    include_dir.to_str().context("include path not UTF-8")?
                ));
            }

            for include in &includes {
                command.arg(format!("-I{}", include.to_str().context("path not UTF-8")?));
            }

            command.arg(proto);

            command.stdin(Stdio::null());
            command.stdout(Stdio::null());
            command.stderr(Stdio::inherit());

            let status = command.status().context("protoc command failed")?;
            if !status.success() {
                return Err(anyhow::anyhow!("protoc command failed"));
            }

            let output = fs::read_to_string(&dependency_out)
                .context("protoc dependency output not readable or not UTF-8")?;
            for dependency in parse_dependency_file(&output, descriptor_out_str)? {
                if !fs::exists(dependency)? {
                    return Err(anyhow::anyhow!("dependency file not found: {dependency}"));
                }

                println!("cargo:rerun-if-changed={dependency}");
            }
        }

        Ok(())
    }

    pub fn compile_protos(
        self,
        protos: &[impl AsRef<Path>],
        includes: &[impl AsRef<Path>],
    ) -> anyhow::Result<()> {
        for proto in protos {
            let proto = proto.as_ref();
            if proto.is_absolute() {
                return Err(anyhow::anyhow!(
                    "Absolute paths are not allowed: {}",
                    proto.display()
                ));
            }
        }

        let PiProtoBuilder {
            builder,
            gen_pbjson,
            file_descriptor_set_path,
            pbjson_ignore_unknown_fields,
            pbjson_preserve_proto_field_names,
            pbjson_exclude,
            honor_debug_redact,
        } = self;
        let mut config = prost_build::Config::new();
        config.enable_type_names();

        let protoc = find_protoc::find_protoc()?;

        // Use fixed version of `protoc` binary.
        if let Some(protoc) = &protoc {
            config.protoc_executable(protoc);
        }

        // Find the protoc's well-known types include directory.
        // This is needed for Bazel sandboxed builds where protoc and its
        // include files are placed in different sandbox locations.
        let protoc_include_dir = find_protoc_include_dir(protoc.as_deref());

        let mut builder = builder.emit_rerun_if_changed(false);
        // The exact list is an optimization (fewer rebuilds). When it cannot be had, rebuild on any
        // change under the protos and the include directories instead of failing the build.
        if let Err(error) = Self::emit_rerun_if_changed(
            protoc.as_deref(),
            protoc_include_dir.as_deref(),
            protos.iter().map(|p| p.as_ref()),
            includes.iter().map(|i| i.as_ref()),
        ) {
            println!(
                "cargo:warning=pi-proto-build: no exact rerun-if-changed list ({error:#}); \
                 watching the protos and include directories instead"
            );
            for path in protos
                .iter()
                .map(|p| p.as_ref())
                .chain(includes.iter().map(|i| i.as_ref()))
            {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }

        let tempfile;

        let file_descriptor_set_path: Option<PathBuf> =
            if let Some(file_descriptor_set_path) = file_descriptor_set_path {
                Some(file_descriptor_set_path)
            } else if gen_pbjson {
                tempfile = tempfile::TempDir::new()?;
                let file_descriptor_set_path = tempfile.path().join("pi-proto-build.pbbin");
                builder = builder.file_descriptor_set_path(&file_descriptor_set_path);
                Some(file_descriptor_set_path)
            } else {
                None
            };

        // Build the full includes list, prepending the protoc include directory
        // if found (for well-known types like google/protobuf/timestamp.proto).
        let all_includes: Vec<&Path> = protoc_include_dir
            .as_deref()
            .into_iter()
            .chain(includes.iter().map(|i| i.as_ref()))
            .collect();

        let protos: Vec<&Path> = protos.iter().map(|p| p.as_ref()).collect();

        {
            let plain_includes: Vec<&Path> = includes.iter().map(|i| i.as_ref()).collect();
            if honor_debug_redact {
                debug_redact::apply(
                    &mut config,
                    protoc.as_deref(),
                    protoc_include_dir.as_deref(),
                    &plain_includes,
                    &protos,
                )?;
            } else if let Some(field) = debug_redact::first_marked_field(
                protoc.as_deref(),
                protoc_include_dir.as_deref(),
                &plain_includes,
                &protos,
            )? {
                anyhow::bail!(
                    "{field} sets `debug_redact = true` but redaction is not active: \
                     call `.honor_debug_redact()` on the builder"
                );
            }
        }

        builder
            .compile_with_config(config, &protos, &all_includes)
            .context("tonic_build failed")?;

        if gen_pbjson {
            let file_descriptor_set_path =
                file_descriptor_set_path.context("fds must be set at this moment")?;
            let descriptor_set = fs::read(&file_descriptor_set_path).with_context(|| {
                format!(
                    "Failed to read file descriptor set {}",
                    file_descriptor_set_path.display()
                )
            })?;
            let mut builder = pbjson_build::Builder::new();
            builder
                .register_descriptors(&descriptor_set)
                .context("Failed to register descriptors in pbjson_build")?;
            if pbjson_ignore_unknown_fields {
                builder.ignore_unknown_fields();
            }
            if pbjson_preserve_proto_field_names {
                builder.preserve_proto_field_names();
            }
            if !pbjson_exclude.is_empty() {
                builder.exclude(pbjson_exclude);
            }
            builder
                .build(&["."])
                .context("Failed to build descriptor set")?;
        }

        Ok(())
    }
}

pub fn configure() -> PiProtoBuilder {
    let builder = tonic_prost_build::configure()
        .compile_well_known_types(true)
        .extern_path(".google.protobuf", "::pbjson_types")
        .extern_path(".google.protobuf.Empty", "()")
        .protoc_arg("--experimental_allow_proto3_optional");
    PiProtoBuilder {
        builder,
        gen_pbjson: false,
        pbjson_ignore_unknown_fields: false,
        pbjson_preserve_proto_field_names: false,
        pbjson_exclude: Vec::new(),
        file_descriptor_set_path: None,
        honor_debug_redact: false,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_dependency_file;

    #[test]
    fn parses_a_unix_dependency_file() {
        let target = "/tmp/x/deps.pb";
        let output = "/tmp/x/deps.pb: proto/a.proto \\\n  proto/b.proto \\\n  /usr/include/google/protobuf/timestamp.proto\n";
        assert_eq!(
            parse_dependency_file(output, target).unwrap(),
            ["proto/a.proto", "proto/b.proto"]
        );
    }

    #[test]
    fn parses_a_windows_dependency_file_with_a_drive_colon() {
        let target = r"C:\Users\me\AppData\Local\Temp\.tmpAbc\deps.pb";
        let output = "C:\\Users\\me\\AppData\\Local\\Temp\\.tmpAbc\\deps.pb: proto\\a.proto \\\r\n  D:\\protoc\\include\\google\\protobuf\\any.proto \\\r\n  proto\\b.proto\r\n";
        assert_eq!(
            parse_dependency_file(output, target).unwrap(),
            [r"proto\a.proto", r"proto\b.proto"]
        );
    }

    #[test]
    fn a_single_dependency_on_the_first_line() {
        assert_eq!(
            parse_dependency_file("out.pb: a.proto\n", "out.pb").unwrap(),
            ["a.proto"]
        );
    }

    #[test]
    fn refuses_output_for_another_target() {
        assert!(parse_dependency_file("other.pb: a.proto\n", "out.pb").is_err());
    }

    #[test]
    fn refuses_output_with_no_dependency() {
        assert!(parse_dependency_file("out.pb:\n", "out.pb").is_err());
    }
}
