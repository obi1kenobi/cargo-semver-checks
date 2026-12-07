use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use itertools::Itertools;

use crate::data_generation::request::RequestKind;
use crate::util::atomic_write;

use super::error::{IntoTerminalResult as _, TerminalError};
use super::progress::{CrateInfo, ProgressCallbacks};
use super::request::CrateDataRequest;

const EXTRA_RUSTDOCFLAGS: &str = "-Z unstable-options --document-private-items --document-hidden-items --output-format=json --cap-lints=allow";

#[derive(Debug, Clone)]
pub(crate) struct RustdocBuildEnvironment {
    pub(crate) target_triple: String,
    pub(crate) cargo_rustflags: Cow<'static, str>,
    pub(crate) cargo_rustdocflags: Cow<'static, str>,
    pub(crate) toolchain_version: String,
}

impl RustdocBuildEnvironment {
    pub(crate) fn from_env_and_config_for_target(
        build_target: Option<&str>,
    ) -> anyhow::Result<Self> {
        let flags = Flags::from_env_and_config_for_target(build_target)?;
        Self::from_flags(flags)
    }

    fn from_flags(flags: Flags) -> anyhow::Result<Self> {
        // Generating rustdoc JSON for a crate also involves checking that crate's dependencies.
        // The check is done by rustc, not rustdoc, so it's subject to `RUSTFLAGS` not
        // `RUSTDOCFLAGS`. We don't want rustc to fail that check if the user has set
        // `RUSTFLAGS="-Dwarnings"` here.
        // This fixes: https://github.com/obi1kenobi/cargo-semver-checks/issues/589
        //
        // Cargo probes target support by parsing unsupported-crate-type warnings,
        // appending `-Wwarnings` to enable them. A `warn` cap lets that override work;
        // an `allow` cap would hide the probe's warnings and break some targets.
        // `-Awarnings` suppresses warnings during compilation, including when Cargo's
        // `build.warnings` setting denies them.
        // https://github.com/obi1kenobi/cargo-semver-checks/issues/1068
        let cargo_rustflags = if flags.rustflags.is_empty() {
            Cow::Borrowed("--cap-lints=warn -Awarnings")
        } else {
            Cow::Owned(format!("{} --cap-lints=warn -Awarnings", flags.rustflags))
        };

        // Preserve user rustdoc flags, including `--cfg <custom-value>` settings that toggle
        // what functionality is compiled into the scanned crate.
        // Suggested in: https://github.com/obi1kenobi/cargo-semver-checks/discussions/1012
        let cargo_rustdocflags = if flags.rustdocflags.is_empty() {
            Cow::Borrowed(EXTRA_RUSTDOCFLAGS)
        } else {
            Cow::Owned(format!("{} {}", flags.rustdocflags, EXTRA_RUSTDOCFLAGS))
        };

        // Include the rustdoc toolchain version in artifact identity, since rustdoc JSON may
        // change across toolchains.
        let cmd_output = std::process::Command::new("rustdoc")
            .arg("--version")
            .output()
            .context("'rustdoc --version' failed, is Rust installed correctly?")?;
        if !cmd_output.status.success() {
            anyhow::bail!(
                "'rustdoc --version' exited with status {}",
                cmd_output.status
            );
        }
        let mut toolchain_version = String::from_utf8(cmd_output.stdout)
            .context("'rustdoc --version' output is not legal UTF-8")?;
        toolchain_version.truncate(toolchain_version.trim_end().len());
        let prefix = "rustdoc ";
        anyhow::ensure!(
            toolchain_version.starts_with(prefix),
            "'rustdoc --version' output did not start with 'rustdoc '",
        );
        toolchain_version.drain(..prefix.len());

        Ok(Self {
            target_triple: flags.target_triple,
            cargo_rustflags,
            cargo_rustdocflags,
            toolchain_version,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GenerationSettings {
    /// Whether to allow `cargo` invocations to print directly to our stderr (`true`)
    /// or pipe the output to a buffer available after-the-fact (`false`).
    pub(crate) pass_through_stderr: bool,

    /// On `true`, pass `--color=always` to `cargo` invocations. On `false`, pass `--color=never`.
    pub(crate) use_color: bool,
}

impl GenerationSettings {
    fn stderr(&self) -> std::process::Stdio {
        if self.pass_through_stderr {
            // Print cargo update progress
            std::process::Stdio::inherit()
        } else {
            std::process::Stdio::piped()
        }
    }

    fn color_flag(&self) -> &'static str {
        if self.use_color {
            "--color=always"
        } else {
            "--color=never"
        }
    }
}

/// Each build owns a separate JSON file, even with a shared Cargo target directory.
pub(super) struct GeneratedRustdoc {
    pub(super) json: PathBuf,
    /// Metadata for the placeholder project, which depends on the crate being checked.
    pub(super) metadata: cargo_metadata::Metadata,
    /// Dropping this directory deletes the JSON. Keep it if loading fails
    /// so the generated file remains available for inspection.
    pub(super) output_dir: tempfile::TempDir,
}

/// `krate` must describe `request`. Cargo uses its name and version to select
/// the package to document from the placeholder project's dependencies.
pub(super) fn generate_rustdoc(
    request: &CrateDataRequest<'_>,
    krate: &CrateInfo<'_>,
    build_dir: &Path,
    settings: GenerationSettings,
    build_environment: &RustdocBuildEnvironment,
    callbacks: &mut dyn ProgressCallbacks,
) -> Result<GeneratedRustdoc, TerminalError> {
    let crate_name = krate.name;
    let version = &krate.version;

    // Generate an empty placeholder project with a dependency on the crate
    // whose rustdoc we need. We take this indirect generation path to avoid issues like:
    // https://github.com/obi1kenobi/cargo-semver-checks/issues/167#issuecomment-1382367128
    callbacks.generate_placeholder_project_start(krate);
    let placeholder_manifest = create_placeholder_rustdoc_manifest(request)
        .context("failed to create placeholder manifest")
        .into_terminal_result()?;
    let placeholder_manifest_path =
        save_placeholder_rustdoc_manifest(build_dir, placeholder_manifest)
            .context("failed to save placeholder rustdoc manifest")
            .into_terminal_result()?;
    callbacks.generate_placeholder_project_success(krate);

    if matches!(request.kind, RequestKind::LocalProject(..)) {
        // We have to run `cargo update` inside the newly-generated project, to ensure
        // all dependencies of the library we're scanning are up-to-date.
        //
        // Otherwise, we risk having a newer version of a dependency in the baseline arm,
        // and an older version of the same dependency in the current arm. If that dependency
        // started providing stronger guarantees in the newer version, such as newly starting
        // to implementing an auto-trait on an existing type, the baseline could contain
        // types that inherit that stronger guarantee whereas the current would not.
        // That would be reported as a breaking change -- incorrectly so.
        //
        // There is a still-unresolved problem here, due to the fact that
        // cargo does not guarantee it'll update dependencies to a newer lockfile
        // if our dependency is using a path dependency. This bit us in this case:
        //   https://github.com/obi1kenobi/cargo-semver-checks/issues/167#issuecomment-2324959305
        // That issue is tracked here: https://github.com/obi1kenobi/cargo-semver-checks/issues/902
        match run_cargo_update(
            crate_name,
            version.as_ref(),
            request,
            placeholder_manifest_path.as_path(),
            &settings,
        ) {
            CargoUpdateResult::Success => {}
            CargoUpdateResult::IoError(e) => {
                let error = anyhow::Error::new(e)
                    .context("IO error while running 'cargo update' on placeholder project");
                return Err(TerminalError::Other(error));
            }
            CargoUpdateResult::ErrorReturned(_exit_status, message) => {
                let error = anyhow::anyhow!(
                    "aborting due to failure to run 'cargo update' for crate {crate_name} v{version}"
                );
                return Err(TerminalError::WithAdvice(error, message));
            }
        }
    }

    let metadata = cargo_metadata::MetadataCommand::new()
        .manifest_path(&placeholder_manifest_path)
        .exec()?;

    // With a shared target directory, both "current" and "baseline" builds
    // could possibly write to `doc/<lib>.json`, clobbering each other.
    //
    // Isolate each output so it cannot overwrite the other version
    // before parsing or clobber an explicit `--baseline-rustdoc` input.
    // Keep it outside the placeholder directory, which another check of the
    // same registry crate can remove after populating the cache.
    let tmp_dir = build_dir.with_file_name("tmp");
    fs_err::create_dir_all(&tmp_dir)?;
    let output_dir = tempfile::Builder::new()
        .prefix(&format!("{crate_name}-{version}-"))
        .tempdir_in(tmp_dir)?;
    let json = run_cargo_doc(
        request,
        krate,
        &metadata,
        &placeholder_manifest_path,
        output_dir.path(),
        &settings,
        build_environment,
        callbacks,
    )?;

    Ok(GeneratedRustdoc {
        json,
        metadata,
        output_dir,
    })
}

fn produce_repro_workspace_shell_commands(request: &CrateDataRequest<'_>) -> String {
    let selector = match &request.kind {
        RequestKind::Registry { .. } => format!(
            "{}@={}",
            request.kind.name().expect("failed to get crate name"),
            request
                .kind
                .version()
                .expect("failed to get crate version")
                .as_ref()
        ),
        RequestKind::LocalProject(project) => format!(
            "--path {}",
            project
                .manifest
                .path
                .parent()
                .expect("source Cargo.toml had no parent path")
                .canonicalize()
                .expect("failed to canonicalize path")
                .to_str()
                .expect("failed to create path string")
        ),
    };
    let no_default_features = if !request.default_features {
        "--no-default-features "
    } else {
        ""
    };
    let feature_list = if request.extra_features.is_empty() {
        "".to_string()
    } else {
        format!("--features {} ", request.extra_features.iter().join(","))
    };
    format!(
        "      \
    cargo new --lib example &&
          cd example &&
          echo '[workspace]' >> Cargo.toml &&
          cargo add {selector} {no_default_features}{feature_list}&&
          "
    )
}

enum CargoUpdateResult {
    Success,
    IoError(std::io::Error),
    ErrorReturned(std::process::ExitStatus, String),
}

/// Determine the default target triple configured in the environment.
fn get_default_build_target_triple(config: &cargo_config2::Config) -> anyhow::Result<String> {
    // If `CARGO_BUILD_TARGET` is set, it dominates other options.
    if let Ok(value) = std::env::var("CARGO_BUILD_TARGET") {
        return Ok(value);
    }

    // `build.target` from (merged) cargo config following its precedence rules is next.
    //
    // Cargo supports multiple build targets, but `cargo-semver-checks` does not.
    // If the cargo config sets multiple targets, we only look at the first one.
    // Tracking issue: https://github.com/obi1kenobi/cargo-semver-checks/issues/1470
    if let Some(first_build_target) = config
        .build
        .target
        .iter()
        .flat_map(|triples| triples.iter())
        .next()
    {
        return Ok(first_build_target.triple().to_string());
    }

    // No build target set in cargo config. We're using the implied host target then,
    // ask rustc what that is:
    // ```
    // $ rustc --print host-tuple
    // x86_64-unknown-linux-gnu
    // ```
    let cmd_output = std::process::Command::new("rustc")
        .args(["--print", "host-tuple"])
        .output()
        .context("'rustc --print host-tuple' failed, is Rust installed correctly?")?;

    let mut triple = String::from_utf8(cmd_output.stdout)
        .context("'rustc --print host-tuple' output is not legal UTF-8")?;
    triple.truncate(triple.trim_end().len());

    Ok(triple)
}

struct Flags {
    target_triple: String,
    rustflags: String,
    rustdocflags: String,
}

fn decode_cargo_flags(encoded: String) -> String {
    const SEPARATOR: char = char::from_u32(0x1f).unwrap();
    if !encoded.contains(SEPARATOR) {
        // Only a single flag, nothing to do.
        return encoded;
    }

    encoded.split(SEPARATOR).join(" ")
}

impl Flags {
    // Matching cargo's behavior:
    // https://doc.rust-lang.org/cargo/reference/config.html#buildrustflags
    // https://doc.rust-lang.org/cargo/reference/environment-variables.html
    fn determine_rustflags(
        config: &cargo_config2::Config,
        target_triple: &str,
    ) -> anyhow::Result<String> {
        // First, check env vars.
        // `CARGO_BUILD_RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS` or `RUSTFLAGS`
        if let Ok(rustflags) = std::env::var("CARGO_BUILD_RUSTFLAGS") {
            return Ok(rustflags);
        }
        if let Ok(encoded_rustflags) = std::env::var("CARGO_ENCODED_RUSTFLAGS") {
            // Flags are separated by `0x1f` (ASCII Unit Separator).
            // https://doc.rust-lang.org/cargo/reference/environment-variables.html
            //
            // HACK(predrag): We decode the flags for now. This is arguably incorrect,
            // and we should maybe instead encode all our flags to the `0x1f`-separated form.
            return Ok(decode_cargo_flags(encoded_rustflags));
        }
        if let Ok(rustflags) = std::env::var("RUSTFLAGS") {
            return Ok(rustflags);
        }

        // Nothing in env vars. Per the cargo docs, the next option is:
        // All matching `target.<triple>.rustflags` and `target.<cfg>.rustflags` config entries
        // joined together.
        if let Some(flags) = config.rustflags(target_triple)? {
            return Ok(flags.encode_space_separated()?);
        }

        // Nothing in target-specific rustflags. Per the cargo docs,
        // the last option is `build.rustflags`.
        Ok(config
            .build
            .rustflags
            .as_ref()
            .map(|flags| flags.encode_space_separated())
            .transpose()?
            .unwrap_or_default())
    }

    // Matching cargo's behavior:
    // https://doc.rust-lang.org/cargo/reference/config.html#buildrustdocflags
    // https://doc.rust-lang.org/cargo/reference/environment-variables.html
    fn determine_rustdocflags(
        config: &cargo_config2::Config,
        target_triple: &str,
    ) -> anyhow::Result<String> {
        // First, check env vars.
        // `CARGO_BUILD_RUSTDOCFLAGS` or `CARGO_ENCODED_RUSTDOCFLAGS` or `RUSTDOCFLAGS`
        if let Ok(rustdocflags) = std::env::var("CARGO_BUILD_RUSTDOCFLAGS") {
            return Ok(rustdocflags);
        }
        if let Ok(encoded_rustdocflags) = std::env::var("CARGO_ENCODED_RUSTDOCFLAGS") {
            // Flags are separated by `0x1f` (ASCII Unit Separator).
            // https://doc.rust-lang.org/cargo/reference/environment-variables.html
            //
            // HACK(predrag): We decode the flags for now. This is arguably incorrect,
            // and we should maybe instead encode all our flags to the `0x1f`-separated form.
            return Ok(decode_cargo_flags(encoded_rustdocflags));
        }
        if let Ok(rustdocflags) = std::env::var("RUSTDOCFLAGS") {
            return Ok(rustdocflags);
        }

        // Nothing in env vars. Per the cargo docs, the next option is:
        // All matching `target.<triple>.rustdocflags` config entries joined together.
        if let Some(flags) = config.rustdocflags(target_triple)? {
            return Ok(flags.encode_space_separated()?);
        }

        // Nothing in target-specific rustdocflags. Per the cargo docs,
        // the last option is `build.rustdocflags`.
        Ok(config
            .build
            .rustdocflags
            .as_ref()
            .map(|flags| flags.encode_space_separated())
            .transpose()?
            .unwrap_or_default())
    }

    fn from_env_and_config_for_target(build_target: Option<&str>) -> anyhow::Result<Self> {
        let config = cargo_config2::Config::load().context("failed to inspect cargo config")?;
        let triple = match build_target {
            Some(build_target) => build_target.to_owned(),
            None => get_default_build_target_triple(&config)?,
        };

        Ok(Self {
            rustflags: Self::determine_rustflags(&config, &triple)?,
            rustdocflags: Self::determine_rustdocflags(&config, &triple)?,
            target_triple: triple,
        })
    }
}

fn extract_cfg_related_flags(flags: &str) -> Vec<String> {
    // TODO: This parser currently splits a flattened flags string on
    // whitespace, which loses original argument boundaries for quoted or
    // value-bearing cfg flags like `--cfg 'api="v 2"'` or
    // `--check-cfg 'cfg(api, values("v 2"))'`. When we revisit witness flag
    // fidelity, preserve rustflags/rustdocflags as token vectors instead of
    // flattening and reparsing them here.
    let tokens = flags.split_whitespace().collect::<Vec<_>>();
    let mut extracted = Vec::new();
    let mut index = 0usize;
    while index < tokens.len() {
        let token = tokens[index];
        if matches!(token, "--cfg" | "--check-cfg") {
            if let Some(value) = tokens.get(index + 1) {
                extracted.push(token.to_owned());
                extracted.push((*value).to_owned());
                index += 2;
                continue;
            }
        } else if token.starts_with("--cfg=") || token.starts_with("--check-cfg=") {
            extracted.push(token.to_owned());
        }
        index += 1;
    }
    extracted
}

fn combine_witness_rustflags(mut rustflags: String, rustdocflags: &str) -> Option<String> {
    let cfg_related = extract_cfg_related_flags(rustdocflags);
    if cfg_related.is_empty() {
        return (!rustflags.is_empty()).then_some(rustflags);
    }

    if !rustflags.is_empty() {
        rustflags.push(' ');
    }
    rustflags.push_str(&cfg_related.join(" "));
    Some(rustflags)
}

/// Returns the effective `RUSTFLAGS` to use when compiling witness scripts for
/// the given request.
///
/// Witnesses are checked with `cargo check`, not `cargo doc`, so cfg-sensitive
/// behavior that originally came from rustdoc flags has to be replayed here as
/// rustc flags. Callers should use this helper when they want witness
/// compilation to preserve the same conditional API surface as the rustdoc
/// generation step by carrying over ordinary `RUSTFLAGS` plus any cfg-related
/// settings from the effective `RUSTDOCFLAGS`.
pub(crate) fn effective_witness_rustflags(
    request: &CrateDataRequest<'_>,
) -> anyhow::Result<Option<String>> {
    let flags = Flags::from_env_and_config_for_target(request.build_target())?;
    Ok(combine_witness_rustflags(
        flags.rustflags,
        &flags.rustdocflags,
    ))
}

/// Run `cargo update` inside a placeholder workspace.
fn run_cargo_update(
    crate_name: &str,
    version: &str,
    request: &CrateDataRequest<'_>,
    placeholder_manifest_path: &Path,
    settings: &GenerationSettings,
) -> CargoUpdateResult {
    let mut cmd = std::process::Command::new("cargo");
    cmd.stdout(std::process::Stdio::null()) // Don't pollute output
        .stderr(settings.stderr())
        .arg("update")
        .arg("--manifest-path")
        .arg(placeholder_manifest_path);

    // Respect our configured color choice.
    cmd.arg(settings.color_flag());

    let output = match cmd.output() {
        Ok(output) => output,
        Err(e) => return CargoUpdateResult::IoError(e),
    };

    if !output.status.success() {
        let mut message = String::with_capacity(1024);
        if settings.pass_through_stderr {
            writeln!(message, "error: running 'cargo update' on crate '{crate_name}' v{version} failed, see stderr output above").expect("formatting failed");
        } else {
            let delimiter = "-----";
            writeln!(
                message,
                "\
                error: running 'cargo update' on crate '{crate_name}' failed with output:\n\
                {delimiter}\n{}\n{delimiter}\n\
                error: failed to update dependencies for crate {crate_name} v{version}",
                String::from_utf8_lossy(&output.stderr)
            )
            .expect("formatting failed");
        }
        writeln!(
            message,
            "note: this is unlikely to be a bug in cargo-semver-checks,"
        )
        .expect("formatting failed");
        writeln!(
            message,
            "      and is probably an issue with the crate's Cargo.toml"
        )
        .expect("formatting failed");
        writeln!(
            message,
            "note: the following command can be used to reproduce the compilation error:"
        )
        .expect("formatting failed");
        let repro_base = produce_repro_workspace_shell_commands(request);
        writeln!(message, "{repro_base}cargo update").expect("formatting failed");

        return CargoUpdateResult::ErrorReturned(output.status, message);
    }

    CargoUpdateResult::Success
}

#[allow(clippy::too_many_arguments)]
fn run_cargo_doc(
    request: &CrateDataRequest<'_>,
    krate: &CrateInfo<'_>,
    metadata: &cargo_metadata::Metadata,
    placeholder_manifest_path: &Path,
    target_dir: &Path,
    settings: &GenerationSettings,
    build_environment: &RustdocBuildEnvironment,
    callbacks: &mut dyn ProgressCallbacks,
) -> Result<PathBuf, TerminalError> {
    let crate_name = krate.name;
    let version = krate.version.as_ref();
    let pkg_spec = format!("{crate_name}@{version}");

    let subject_lib_target = metadata
        .packages
        .iter()
        .find(|dep| dep.name.as_str() == crate_name)
        .and_then(|subject_crate| {
            subject_crate
                .targets
                .iter()
                .find(|target| crate::is_lib_like_checkable_target(target))
        });
    let is_proc_macro = subject_lib_target.is_some_and(cargo_metadata::Target::is_proc_macro);

    // Run the rustdoc generation command on the placeholder crate,
    // specifically requesting the rustdoc of *only* the crate specified in `pkg_spec`.
    //
    // N.B.: Passing `--all-features` here would have no effect, since that only applies to
    //       the top-level project i.e. the placeholder, which has no features.
    //       To generate rustdoc for our intended crate with features enabled,
    //       those features must be enabled on the dependency in the `Cargo.toml`
    //       of the placeholder project.
    callbacks.generate_rustdoc_start(krate);
    let start = std::time::Instant::now();
    let mut cmd = std::process::Command::new("cargo");

    // Cargo defaults `build.build-dir` to `build.target-dir`. Keep using
    // the original directory for dependencies when redirecting rustdoc
    // output. An independently configured build directory stays in effect.
    let build_dir = metadata
        .build_directory
        .as_deref()
        .context("missing Cargo build directory, which requires Cargo 1.91 or newer")
        .into_terminal_result()?;

    // Cargo treats braces in `build.build-dir` as template variables.
    // For paths with literal braces, leave Cargo's choice in effect
    // even if that means rebuilding dependencies.
    if build_dir == metadata.target_directory && !build_dir.as_str().contains(['{', '}']) {
        // Setting `CARGO_BUILD_BUILD_DIR` would also affect the build script's environment.
        let path = toml::Value::from(build_dir.as_str());
        cmd.arg("--config").arg(format!("build.build-dir={path}"));
    }

    cmd.env("RUSTC_BOOTSTRAP", "1")
        .env("RUSTFLAGS", build_environment.cargo_rustflags.as_ref())
        .stdout(std::process::Stdio::null()) // Don't pollute output
        .stderr(settings.stderr());
    if is_proc_macro {
        // Cargo always compiles and documents proc-macro targets for the host, placing output
        // in `<target-dir>/doc/` rather than `<target-dir>/<triple>/doc/`. Moreover, whenever
        // a build target is configured (`--target`, `CARGO_BUILD_TARGET`, or `build.target`),
        // `cargo doc` does not forward `RUSTDOCFLAGS` to host units (`target-applies-to-host`
        // defaults to `false`), which would drop `--output-format=json` and emit HTML instead.
        // Invoking `cargo rustdoc -- ...` passes the flags directly to `rustdoc` for the
        // proc-macro while clearing env/config `rustdocflags` so flags aren't passed twice
        // on untargeted builds.
        cmd.env_remove("CARGO_BUILD_RUSTDOCFLAGS")
            .env_remove("RUSTDOCFLAGS")
            .env("CARGO_ENCODED_RUSTDOCFLAGS", "")
            .arg("rustdoc")
            .arg("--manifest-path")
            .arg(placeholder_manifest_path)
            .arg("--target-dir")
            .arg(target_dir)
            .arg("--package")
            .arg(pkg_spec)
            .arg("--lib");
        if let Some(build_target) = request.build_target {
            cmd.arg("--target").arg(build_target);
        }
        cmd.arg(settings.color_flag())
            .arg("--")
            .args(build_environment.cargo_rustdocflags.split_whitespace());
    } else {
        cmd.env(
            "RUSTDOCFLAGS",
            build_environment.cargo_rustdocflags.as_ref(),
        )
        .arg("doc")
        .arg("--manifest-path")
        .arg(placeholder_manifest_path)
        .arg("--target-dir")
        .arg(target_dir)
        .arg("--package")
        .arg(pkg_spec)
        .arg("--lib");
        if let Some(build_target) = request.build_target {
            cmd.arg("--target").arg(build_target);
        }
        cmd.arg("--no-deps");

        // Respect our configured color choice
        cmd.arg(settings.color_flag());
    }

    let output = cmd.output()?;
    if !output.status.success() {
        let mut message = String::with_capacity(1024);
        if settings.pass_through_stderr {
            writeln!(message, "error: running cargo-doc on crate {crate_name} v{version} failed, see stderr output above").expect("formatting failed");
        } else {
            let delimiter = "-----";
            writeln!(
                message,
                "error: running cargo-doc on crate '{crate_name}' failed with output:"
            )
            .expect("formatting failed");
            writeln!(
                message,
                "{delimiter}\n{}\n{delimiter}\n",
                String::from_utf8_lossy(&output.stderr)
            )
            .expect("formatting failed");
            writeln!(
                message,
                "error: failed to build rustdoc for crate {crate_name} v{version}"
            )
            .expect("formatting failed");
        }

        writeln!(
            message,
            "note: this is usually due to a compilation error in the crate,"
        )
        .expect("formatting failed");
        writeln!(
            message,
            "      and is unlikely to be a bug in cargo-semver-checks"
        )
        .expect("formatting failed");

        if build_environment.cargo_rustflags.contains("--cfg") {
            writeln!(
                message,
                "note: RUSTFLAGS appears to contain '--cfg' arguments."
            )
            .expect("formatting failed");
            writeln!(
                message,
                "      Rustdoc only uses '--cfg' options in RUSTDOCFLAGS."
            )
            .expect("formatting failed");
            writeln!(
                message,
                "      Setting the same flags in RUSTDOCFLAGS may resolve the problem."
            )
            .expect("formatting failed");
        }

        writeln!(
            message,
            "note: the following command can be used to reproduce the error:"
        )
        .expect("formatting failed");

        let repro_base = produce_repro_workspace_shell_commands(request);
        let build_target_flag = if let Some(build_target) = request.build_target {
            format!(" --target {build_target}")
        } else {
            String::new()
        };
        writeln!(
            message,
            "\
{repro_base}cargo check{build_target_flag} &&
          cargo doc{build_target_flag}"
        )
        .expect("formatting failed");

        return Err(TerminalError::WithAdvice(
            anyhow::anyhow!(
                "aborting due to failure to build rustdoc for crate {crate_name} v{version}"
            ),
            message,
        ));
    }

    let rustdoc_dir = if is_proc_macro {
        target_dir.join("doc")
    } else {
        determine_rustdoc_dir(request, target_dir, crate_name, version)?
    };

    // There's no great way to figure out whether that crate version has a lib target.
    // We can't easily do it via the index, and we can't reliably do it via metadata.
    // We're reduced to this heuristic:
    // - the crate is not in the metadata (since it isn't a valid dependency -- no lib target),
    // - and if we captured stderr, we saw the telltale error message (else, assume it happened)
    // then it must have been lacking a lib target.
    //
    // In an ideal world, we would ignore crate versions without a lib target while
    // choosing a baseline version, and raise this error sooner. Alas, until the index
    // can give us that data more easily, we can't do that in a reasonable way.
    let observed_stderr_but_lib_msg_not_present = if !settings.pass_through_stderr {
        let stderr_output = String::from_utf8_lossy(&output.stderr);
        !stderr_output.contains("ignoring invalid dependency ")
            || !stderr_output.contains(" which is missing a lib target")
    } else {
        false
    };
    let subject_crate = metadata
        .packages
        .iter()
        .find(|dep| dep.name.as_str() == crate_name)
        .ok_or_else(|| {
            if !observed_stderr_but_lib_msg_not_present {
                anyhow::anyhow!("crate {crate_name} v{version} has no lib target, nothing to check")
            } else {
                panic!(
                    "We declared a dependency on crate '{crate_name}', but it doesn't exist \
in the metadata and stderr didn't mention it was lacking a lib target. This is probably a bug.",
                );
            }
        })
        .into_terminal_result()?;

    // Figure out the name of the JSON file where rustdoc will produce the output we want.
    // The name is:
    // - the name of the library-like target of the crate, not the crate's name
    // - but with all `-` chars replaced with `_` instead.
    // Related: https://github.com/obi1kenobi/cargo-semver-checks/issues/432
    if let Some(lib_target) = subject_crate
        .targets
        .iter()
        .find(|target| crate::is_lib_like_checkable_target(target))
    {
        let lib_name = lib_target.name.as_str();
        let rustdoc_json_file_name = lib_name.replace('-', "_");

        let json_path = rustdoc_dir.join(format!("{rustdoc_json_file_name}.json"));
        if json_path.exists() {
            callbacks.generate_rustdoc_success(krate, start.elapsed());
            return Ok(json_path);
        } else {
            return Err(TerminalError::Other(anyhow::anyhow!(
                "could not find expected rustdoc output for `{}`: {}",
                crate_name,
                json_path.display()
            )));
        }
    }

    Err(TerminalError::Other(anyhow::anyhow!(
        "crate {crate_name} v{version} has no lib target, so there's nothing to check",
    )))
}

fn determine_rustdoc_dir(
    request: &CrateDataRequest<'_>,
    target_dir: &Path,
    crate_name: &str,
    version: &str,
) -> Result<PathBuf, TerminalError> {
    // If the build target is explicitly specified, the rustdoc JSON is inside its directory.
    if let Some(build_target) = request.build_target {
        return Ok(target_dir.join(build_target).join("doc"));
    }

    // Check if cargo might be configured with a build target different than the host.
    // Even if no explicit `--target` flag is passed, cargo may choose a different target
    // based on its config files and environment variables. The best way to check this
    // is to ask cargo itself.
    let build_target = {
        let output = std::process::Command::new("cargo")
            .env("RUSTC_BOOTSTRAP", "1")
            .args([
                "config",
                "-Zunstable-options",
                "--color=never",
                "get",
                "--format=json-value",
                "build.target",
            ])
            .output()?;
        if output.status.success() {
            serde_json::from_slice::<Option<String>>(&output.stdout)?
        } else if std::str::from_utf8(&output.stderr)
            .expect("non-utf8 cargo output")
            // this is the only way to detect a not set config value currently:
            //      https://github.com/rust-lang/cargo/issues/13223
            .contains("config value `build.target` is not set")
        {
            None
        } else {
            let mut message = String::with_capacity(1024);
            let delimiter = "-----";
            writeln!(
                message,
                "error: running cargo-config on crate '{crate_name}' failed with output:"
            )
            .expect("formatting failed");
            writeln!(
                message,
                "{delimiter}\n{}\n{delimiter}\n",
                String::from_utf8_lossy(&output.stderr)
            )
            .expect("formatting failed");

            writeln!(
                message,
                "error: unexpected cargo config output for crate {crate_name} v{version}\n"
            )
            .expect("formatting failed");
            writeln!(
                message,
                "note: this may be a bug in cargo, or a bug in cargo-semver-checks;"
            )
            .expect("formatting failed");
            writeln!(
                message,
                "      if unsure, feel free to open a GitHub issue on cargo-semver-checks"
            )
            .expect("formatting failed");
            writeln!(
                message,
                "note: running the following command on the crate should reproduce the error:"
            )
            .expect("formatting failed");
            writeln!(
                message,
                "      cargo config -Zunstable-options get --format=json-value build.target",
            )
            .expect("formatting failed");

            return Err(TerminalError::WithAdvice(
                anyhow::anyhow!(
                    "aborting due to cargo-config failure on crate {crate_name} v{version}"
                ),
                message,
            ));
        }
    };

    let rustdoc_dir = if let Some(build_target) = build_target {
        target_dir.join(build_target).join("doc")
    } else {
        target_dir.join("doc")
    };
    Ok(rustdoc_dir)
}

/// To get the rustdoc of the project, we first create a placeholder project somewhere
/// with the project as a dependency, and run `cargo rustdoc` on it.
fn create_placeholder_rustdoc_manifest(
    request: &CrateDataRequest<'_>,
) -> anyhow::Result<cargo_toml::Manifest<()>> {
    use cargo_toml::*;

    Ok(Manifest::<()> {
        package: {
            let mut package = Package::new(
                "placeholder",
                "0.0.0"
                    .parse()
                    .expect("hardcoded semver version should parse"),
            );
            package.publish = Inheritable::Set(Publish::Flag(false));
            Some(package)
        },
        workspace: Some(Workspace::<()>::default()),
        lib: {
            let product = Product {
                path: Some("lib.rs".to_string()),
                ..Product::default()
            };
            Some(product)
        },
        dependencies: {
            let project_with_features: DependencyDetail = match &request.kind {
                RequestKind::Registry { .. } => DependencyDetail {
                    // We need the *exact* version as a dependency, or else cargo will
                    // give us the latest semver-compatible version which is not we want.
                    // Fixes: https://github.com/obi1kenobi/cargo-semver-checks/issues/261
                    version: Some(
                        format!("={}", request.kind.version()?.as_ref())
                            .parse()
                            .context("failed to parse exact dependency version requirement")?,
                    ),
                    default_features: request.default_features,
                    features: request
                        .extra_features
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                    ..DependencyDetail::default()
                },
                RequestKind::LocalProject(local_request) => {
                    DependencyDetail {
                        path: Some({
                            let dir_path = crate::manifest::get_project_dir_from_manifest_path(
                                &local_request.manifest.path,
                            )?;
                            // The manifest will be saved in some other directory,
                            // so for convenience, we're using absolute paths.
                            dir_path
                                .canonicalize()
                                .context("failed to canonicalize manifest path")?
                                .to_str()
                                .context("manifest path is not valid UTF-8")?
                                .to_string()
                        }),
                        features: request
                            .extra_features
                            .iter()
                            .map(ToString::to_string)
                            .collect(),
                        default_features: request.default_features,
                        ..DependencyDetail::default()
                    }
                }
            };

            let mut deps = DepsSet::new();
            deps.insert(
                request.kind.name()?.to_string(),
                Dependency::Detailed(Box::new(project_with_features)),
            );
            deps
        },
        ..Default::default()
    })
}

fn save_placeholder_rustdoc_manifest(
    placeholder_build_dir: &Path,
    placeholder_manifest: cargo_toml::Manifest<()>,
) -> anyhow::Result<PathBuf> {
    fs_err::create_dir_all(placeholder_build_dir).context("failed to create build dir")?;
    let placeholder_manifest_path = placeholder_build_dir.join("Cargo.toml");

    // Possibly fixes https://github.com/libp2p/rust-libp2p/pull/2647#issuecomment-1280221217
    let _: std::io::Result<()> = fs_err::remove_file(placeholder_build_dir.join("Cargo.lock"));

    let placeholder_manifest = toml::to_string(&placeholder_manifest)?;
    atomic_write(&placeholder_manifest_path, |writer| {
        writer.write_all(placeholder_manifest.as_bytes())?;
        Ok(())
    })
    .context("failed to write placeholder manifest")?;
    atomic_write(placeholder_build_dir.join("lib.rs"), |_writer| Ok(()))
        .context("failed to create empty lib.rs")?;
    Ok(placeholder_manifest_path)
}

#[cfg(test)]
mod tests {
    use super::{Flags, RustdocBuildEnvironment, combine_witness_rustflags};

    #[test]
    fn rustflags_allow_cargo_target_probe_and_suppress_lints() {
        for rustflags in ["", "-Dwarnings"] {
            let environment = RustdocBuildEnvironment::from_flags(Flags {
                target_triple: "wasm32-unknown-unknown".to_owned(),
                rustflags: rustflags.to_owned(),
                rustdocflags: String::new(),
            })
            .expect("failed to construct rustdoc build environment");

            // Cargo needs this warning to match file names to supported crate types.
            // Printing file names does not require the target's standard library.
            assert_cmd::Command::new("rustc")
                .args([
                    "-",
                    "--crate-name=probe",
                    "--print=file-names",
                    "--crate-type=rlib,dylib",
                    "--target",
                    &environment.target_triple,
                ])
                .args(environment.cargo_rustflags.split_whitespace())
                .arg("-Wwarnings")
                .assert()
                .success()
                .stdout(predicates::str::contains("libprobe.rlib"))
                .stderr(predicates::str::contains(
                    "dropping unsupported crate type `dylib`",
                ));

            // Compile for the host so this check needs no additional target libraries.
            assert_cmd::Command::new("rustc")
                .args(["-", "--crate-type=lib", "--emit=metadata", "-o", "-"])
                .args(environment.cargo_rustflags.split_whitespace())
                .write_stdin("#[forbid(unused_variables)]\npub fn example() { let unused = 0; }\n")
                .assert()
                .success()
                .stderr("");
        }
    }

    #[test]
    fn combine_witness_rustflags_preserves_existing_rustflags() {
        assert_eq!(
            combine_witness_rustflags("--cfg existing".to_owned(), ""),
            Some("--cfg existing".to_owned())
        );
    }

    #[test]
    fn combine_witness_rustflags_appends_cfg_related_rustdocflags() {
        assert_eq!(
            combine_witness_rustflags(
                "--cfg existing".to_owned(),
                "--cfg extra --check-cfg=cfg(extra) --document-private-items"
            ),
            Some("--cfg existing --cfg extra --check-cfg=cfg(extra)".to_owned())
        );
    }

    #[test]
    fn combine_witness_rustflags_returns_none_when_no_flags_apply() {
        assert_eq!(combine_witness_rustflags(String::new(), ""), None);
    }
}
