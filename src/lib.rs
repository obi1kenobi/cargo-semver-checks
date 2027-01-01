#![forbid(unsafe_code)]

mod callbacks;
mod check_release;
mod config;
mod data_generation;
mod manifest;
mod query;
mod rustdoc_gen;
mod templating;
mod util;
mod witness_gen;

use anyhow::Context;
use cargo_metadata::PackageId;
use clap::ValueEnum;
use data_generation::{
    CacheSettings, DataStorage, IntoTerminalResult as _, LoadedRustdoc, TerminalError,
};
use directories::ProjectDirs;
use itertools::Itertools;
use serde::Serialize;

use std::collections::{BTreeMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use check_release::{CheckReleaseSettings, LintResult, PendingCrateReport, run_check_release};
use rustdoc_gen::CrateDataForRustdoc;

pub use config::{FeatureFlag, GlobalConfig};
pub use query::{
    ActualSemverUpdate, LintLevel, OverrideMap, OverrideStack, QueryOverride, RequiredSemverUpdate,
    SemverQuery, Witness, WitnessPurpose,
};

/// Test a release for semver violations.
#[non_exhaustive]
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    /// Which packages to analyze.
    scope: Scope,
    current: Rustdoc,
    baseline: Rustdoc,

    /// Whether we should consider stability attributes when determining public API status.
    /// Stability attributes are not currently stable, and are only used internally
    /// in the Rust standard library crates themselves.
    #[serde(skip_serializing_if = "RustdocIndexingMode::is_ordinary")]
    rustdoc_indexing_mode: RustdocIndexingMode,

    release_type: Option<ReleaseType>,
    current_feature_config: rustdoc_gen::FeatureConfig,
    baseline_feature_config: rustdoc_gen::FeatureConfig,
    /// Which `--target` to use, if unset pass no flag
    build_target: Option<String>,
    /// Options for generating [witnesses](Witness).
    witness_generation: WitnessGeneration,
}

/// The kind of release we're making.
///
/// Affects which lints are executed.
/// Non-exhaustive in case we want to add "pre-release" as an option in the future.
#[non_exhaustive]
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ReleaseType {
    Major,
    Minor,
    Patch,
}

#[non_exhaustive]
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Rustdoc {
    source: RustdocSource,
}

/// How rustdoc JSON should be indexed for semver checking.
#[doc(hidden)]
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum RustdocIndexingMode {
    /// Index rustdoc JSON using ordinary crate public API rules.
    #[default]
    Ordinary,
    /// Index rustdoc JSON while honoring structured stability metadata.
    StabilityAware,
}

impl RustdocIndexingMode {
    fn is_ordinary(&self) -> bool {
        matches!(self, Self::Ordinary)
    }
}

impl Rustdoc {
    /// Use an existing rustdoc file.
    pub fn from_path(rustdoc_path: impl Into<PathBuf>) -> Self {
        Self {
            source: RustdocSource::Rustdoc(rustdoc_path.into()),
        }
    }

    /// Generate the rustdoc file from the project root directory,
    /// i.e. the directory containing the crate source.
    /// It can be a workspace or a single package.
    /// Same as [`Rustdoc::from_git_revision()`], but with the current git revision.
    pub fn from_root(project_root: impl Into<PathBuf>) -> Self {
        Self {
            source: RustdocSource::Root(project_root.into()),
        }
    }

    /// Generate the rustdoc file from the project at a given git revision.
    pub fn from_git_revision(
        project_root: impl Into<PathBuf>,
        revision: impl Into<String>,
    ) -> Self {
        Self {
            source: RustdocSource::Revision(project_root.into(), revision.into()),
        }
    }

    /// Generate the rustdoc file from the largest-numbered non-yanked non-prerelease version
    /// published to the cargo registry. If no such version, uses
    /// the largest-numbered version including yanked and prerelease versions.
    pub fn from_registry_latest_crate_version() -> Self {
        Self {
            source: RustdocSource::VersionFromRegistry(None),
        }
    }

    /// Generate the rustdoc file from a specific crate version.
    pub fn from_registry(crate_version: impl Into<String>) -> Self {
        Self {
            source: RustdocSource::VersionFromRegistry(Some(crate_version.into())),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
enum RustdocSource {
    /// Path to the Rustdoc json file.
    /// Use this option when you have already generated the rustdoc file.
    Rustdoc(PathBuf),
    /// Project root directory, i.e. the directory containing the crate source.
    /// It can be a workspace or a single package.
    Root(PathBuf),
    /// Project root directory and Git Revision.
    Revision(PathBuf, String),
    /// Version from cargo registry to lookup. E.g. "1.0.0".
    /// If `None`, uses the largest-numbered non-yanked non-prerelease version
    /// published to the cargo registry. If no such version, uses
    /// the largest-numbered version including yanked and prerelease versions.
    VersionFromRegistry(Option<String>),
}

/// Which packages to analyze.
#[derive(Default, Debug, PartialEq, Eq, Serialize)]
struct Scope {
    mode: ScopeMode,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
enum ScopeMode {
    /// All packages except the excluded ones.
    DenyList(PackageSelection),
    /// Packages to process (see `cargo help pkgid`)
    AllowList(Vec<String>),
}

impl Default for ScopeMode {
    fn default() -> Self {
        Self::DenyList(PackageSelection::default())
    }
}

#[non_exhaustive]
#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PackageSelection {
    selection: ScopeSelection,
    explicitly_included_packages: Vec<String>,
    excluded_packages: Vec<String>,
}

impl PackageSelection {
    pub fn new(selection: ScopeSelection) -> Self {
        Self {
            selection,
            explicitly_included_packages: vec![],
            excluded_packages: vec![],
        }
    }

    pub fn set_explicitly_included_packages(&mut self, packages: Vec<String>) -> &mut Self {
        self.explicitly_included_packages = packages;
        self
    }

    pub fn set_excluded_packages(&mut self, packages: Vec<String>) -> &mut Self {
        self.excluded_packages = packages;
        self
    }
}

#[non_exhaustive]
#[derive(Default, Debug, PartialEq, Eq, Clone, Serialize)]
pub enum ScopeSelection {
    /// All packages in the workspace. Equivalent to `--workspace`.
    Workspace,
    /// Default members of the workspace.
    #[default]
    DefaultMembers,
}

impl Scope {
    /// Returns `(selected, skipped)` packages
    fn selected_packages<'m>(
        &self,
        meta: &'m cargo_metadata::Metadata,
    ) -> (
        Vec<&'m cargo_metadata::Package>,
        Vec<&'m cargo_metadata::Package>,
    ) {
        let workspace_members: HashSet<&PackageId> = meta.workspace_members.iter().collect();
        let base_ids: HashSet<&PackageId> = match &self.mode {
            ScopeMode::DenyList(PackageSelection {
                selection,
                explicitly_included_packages: _,
                excluded_packages,
            }) => {
                let packages = match selection {
                    ScopeSelection::Workspace => workspace_members,
                    ScopeSelection::DefaultMembers => {
                        // Deviating from cargo because Metadata doesn't have default members
                        let resolve = meta.resolve.as_ref().expect("no-deps is unsupported");
                        match &resolve.root {
                            Some(root) => {
                                let mut base_ids = HashSet::new();
                                base_ids.insert(root);
                                base_ids
                            }
                            None => workspace_members,
                        }
                    }
                };

                packages
                    .iter()
                    .filter(|p| !excluded_packages.contains(&meta[p].name))
                    .copied()
                    .collect()
            }
            ScopeMode::AllowList(patterns) => {
                meta.packages
                    .iter()
                    // Deviating from cargo by not supporting patterns
                    // Deviating from cargo by only checking workspace members
                    .filter(|p| workspace_members.contains(&p.id) && patterns.contains(&p.name))
                    .map(|p| &p.id)
                    .collect()
            }
        };

        meta.packages
            .iter()
            .filter(|&p| {
                // The package has to not have been explicitly excluded
                base_ids.contains(&p.id)
            })
            .partition(|&p| p.targets.iter().any(is_lib_like_checkable_target))
    }
}

struct CrateToCheck<'a> {
    overrides: OverrideStack,
    current_crate_data: CrateDataForRustdoc<'a>,
    baseline_crate_data: CrateDataForRustdoc<'a>,
}

/// Is the specified target able to be semver-checked as a library, of any sort.
///
/// This is a broader definition than cargo's own "lib" definition, since we can also
/// semver-check rlib, dylib, cdylib, staticlib, and proc-macro targets as well.
#[expect(
    clippy::unneeded_struct_pattern,
    reason = "we don't want a breaking change if the target variants change from unit variants to a different kind"
)]
fn is_lib_like_checkable_target(target: &cargo_metadata::Target) -> bool {
    target.is_lib()
        || target.kind.iter().any(|kind| {
            matches!(
                kind,
                cargo_metadata::TargetKind::RLib { .. }
                    | cargo_metadata::TargetKind::DyLib { .. }
                    | cargo_metadata::TargetKind::CDyLib { .. }
                    | cargo_metadata::TargetKind::StaticLib { .. }
                    | cargo_metadata::TargetKind::ProcMacro { .. }
            )
        })
}

impl Check {
    pub fn new(current: Rustdoc) -> Self {
        Self {
            scope: Scope::default(),
            current,
            baseline: Rustdoc::from_registry_latest_crate_version(),
            rustdoc_indexing_mode: RustdocIndexingMode::default(),
            release_type: None,
            current_feature_config: rustdoc_gen::FeatureConfig::default_for_current(),
            baseline_feature_config: rustdoc_gen::FeatureConfig::default_for_baseline(),
            build_target: None,
            witness_generation: WitnessGeneration::default(),
        }
    }

    pub fn set_package_selection(&mut self, selection: PackageSelection) -> &mut Self {
        self.scope.mode = ScopeMode::DenyList(selection);
        self
    }

    pub fn set_packages(&mut self, packages: Vec<String>) -> &mut Self {
        self.scope.mode = ScopeMode::AllowList(packages);
        self
    }

    pub fn set_baseline(&mut self, baseline: Rustdoc) -> &mut Self {
        self.baseline = baseline;
        self
    }

    pub fn set_release_type(&mut self, release_type: ReleaseType) -> &mut Self {
        self.release_type = Some(release_type);
        self
    }

    #[doc(hidden)]
    pub fn set_rustdoc_indexing_mode(&mut self, mode: RustdocIndexingMode) -> &mut Self {
        self.rustdoc_indexing_mode = mode;
        self
    }

    pub fn with_only_explicit_features(&mut self) -> &mut Self {
        self.current_feature_config.features_group = rustdoc_gen::FeaturesGroup::None;
        self.baseline_feature_config.features_group = rustdoc_gen::FeaturesGroup::None;
        self
    }

    pub fn with_default_features(&mut self) -> &mut Self {
        self.current_feature_config.features_group = rustdoc_gen::FeaturesGroup::Default;
        self.baseline_feature_config.features_group = rustdoc_gen::FeaturesGroup::Default;
        self
    }

    pub fn with_heuristically_included_features(&mut self) -> &mut Self {
        self.current_feature_config.features_group = rustdoc_gen::FeaturesGroup::Heuristic;
        self.baseline_feature_config.features_group = rustdoc_gen::FeaturesGroup::Heuristic;
        self
    }

    pub fn with_all_features(&mut self) -> &mut Self {
        self.current_feature_config.features_group = rustdoc_gen::FeaturesGroup::All;
        self.baseline_feature_config.features_group = rustdoc_gen::FeaturesGroup::All;
        self
    }

    pub fn set_extra_features(
        &mut self,
        extra_current_features: Vec<String>,
        extra_baseline_features: Vec<String>,
    ) -> &mut Self {
        self.current_feature_config.extra_features = extra_current_features;
        self.baseline_feature_config.extra_features = extra_baseline_features;
        self
    }

    /// Set what `--target` to build the documentation with, by default will not pass any flag
    /// relying on the users cargo configuration.
    pub fn set_build_target(&mut self, build_target: String) -> &mut Self {
        self.build_target = Some(build_target);
        self
    }

    /// Set the options for generating witness code.  See [`WitnessGeneration`] for more.
    pub fn set_witness_generation(&mut self, witness_generation: WitnessGeneration) -> &mut Self {
        self.witness_generation = witness_generation;
        self
    }

    /// Some `RustdocSource`s don't contain a path to the project root,
    /// so they don't have a target directory. We try to deduce the target directory
    /// on a "best effort" basis -- when the source contains a target dir,
    /// we use it, otherwise when the other source contains one, we use it,
    /// otherwise we just use a standard cache folder as specified by XDG.
    /// We cannot use a temporary directory, because the rustdocs from registry
    /// are being cached in the target directory.
    fn get_target_dir(&self, source: &RustdocSource) -> anyhow::Result<PathBuf> {
        Ok(
            if let Some(path) = get_target_dir_from_project_root(source)? {
                path
            } else if let Some(path) = get_target_dir_from_project_root(&self.current.source)? {
                path
            } else if let Some(path) = get_target_dir_from_project_root(&self.baseline.source)? {
                path
            } else {
                get_cache_dir()?
            },
        )
    }

    fn get_rustdoc_generator(
        &self,
        config: &mut GlobalConfig,
        source: &RustdocSource,
    ) -> anyhow::Result<rustdoc_gen::RustdocGenerator> {
        let target_dir = self.get_target_dir(source)?;
        Ok(match source {
            RustdocSource::Rustdoc(path) => {
                rustdoc_gen::RustdocFromFile::new(path.to_owned()).into()
            }
            RustdocSource::Root(root) => {
                rustdoc_gen::RustdocFromProjectRoot::new(root, &target_dir, Default::default())?
                    .into()
            }
            RustdocSource::Revision(root, rev) => {
                let metadata = manifest_metadata_no_deps(root)?;
                let source = metadata.workspace_root.as_std_path();
                rustdoc_gen::RustdocFromGitRevision::with_rev(source, &target_dir, rev, config)?
                    .into()
            }
            RustdocSource::VersionFromRegistry(version) => {
                let mut registry = rustdoc_gen::RustdocFromRegistry::new(&target_dir, config)?;
                if let Some(ver) = version {
                    let semver = semver::Version::parse(ver)?;
                    registry.set_version(semver);
                }
                registry.into()
            }
        })
    }

    pub fn check_release(&self, config: &mut GlobalConfig) -> anyhow::Result<Report> {
        self.check_release_inner(config, false)
    }

    /// For the CLI, which exits immediately after handling the result.
    /// Leaves the final crate's rustdoc data and indexes for the OS to reclaim.
    #[doc(hidden)]
    pub fn check_release_for_cli(&self, config: &mut GlobalConfig) -> anyhow::Result<Report> {
        self.check_release_inner(config, true)
    }

    fn check_release_inner(
        &self,
        config: &mut GlobalConfig,
        caller_will_exit: bool,
    ) -> anyhow::Result<Report> {
        let generation_settings = data_generation::GenerationSettings {
            use_color: config.err_color_choice(),
            pass_through_stderr: config.is_verbose(),
        };

        // If both the current and baseline rustdoc are given explicitly as a file path,
        // we don't need to use the installed rustc, and this check can be skipped.
        if !(matches!(self.current.source, RustdocSource::Rustdoc(_))
            && matches!(self.baseline.source, RustdocSource::Rustdoc(_)))
        {
            let rustc_version_needed = config.minimum_rustc_version();
            match rustc_version::version() {
                Ok(rustc_version) => {
                    if rustc_version < *rustc_version_needed {
                        let help = "HELP: to use the latest rustc, run `rustup update stable && cargo +stable semver-checks <args>`";
                        anyhow::bail!(
                            "rustc version is not high enough: >={rustc_version_needed} needed, got {rustc_version}\n\n{help}"
                        );
                    }
                }
                Err(error) => {
                    let help = format!(
                        "HELP: to avoid errors please ensure rustc >={rustc_version_needed} is used"
                    );
                    config.shell_warn(format_args!(
                        "failed to determine the current rustc version: {error}\n\n{help}"
                    ))?;
                }
            };
        }

        let crates_to_check: Vec<CrateToCheck<'_>> = match &self.current.source {
            RustdocSource::Rustdoc(_)
            | RustdocSource::Revision(_, _)
            | RustdocSource::VersionFromRegistry(_) => {
                let names = match &self.scope.mode {
                    ScopeMode::DenyList(_) => match &self.current.source {
                        RustdocSource::Rustdoc(_) => {
                            // This is a user-facing string.
                            // For example, it appears when two pre-generated rustdoc files
                            // are semver-checked against each other.
                            vec!["<unknown>".to_string()]
                        }
                        _ => anyhow::bail!(
                            "couldn't deduce crate name, specify one through the package allow list"
                        ),
                    },
                    ScopeMode::AllowList(lst) => lst.clone(),
                };
                names
                    .into_iter()
                    .map(|name| {
                        let version = None;
                        CrateToCheck {
                            overrides: OverrideStack::new(),
                            current_crate_data: CrateDataForRustdoc {
                                crate_type: rustdoc_gen::CrateType::Current,
                                name: name.clone(),
                                feature_config: &self.current_feature_config,
                                build_target: self.build_target.as_deref(),
                            },
                            baseline_crate_data: CrateDataForRustdoc {
                                crate_type: rustdoc_gen::CrateType::Baseline {
                                    highest_allowed_version: version,
                                },
                                name,
                                feature_config: &self.baseline_feature_config,
                                build_target: self.build_target.as_deref(),
                            },
                        }
                    })
                    .collect()
            }
            RustdocSource::Root(project_root) => {
                let metadata = manifest_metadata(project_root)?;
                let (selected, skipped) = self.scope.selected_packages(&metadata);
                if selected.is_empty() {
                    let help = if skipped.is_empty() {
                        "".to_string()
                    } else {
                        let skipped = skipped.iter().map(|&p| &p.name).join(", ");
                        format!(
                            "
note: only library targets contain an API surface that can be checked for semver
note: skipped the following crates since they have no library target: {skipped}"
                        )
                    };
                    anyhow::bail!(
                        "no crates with library targets selected, nothing to semver-check{help}"
                    );
                }

                let workspace_overrides =
                    manifest::deserialize_lint_table(&metadata.workspace_metadata)
                        .context("[workspace.metadata.cargo-semver-checks] table is invalid")?
                        .map(|table| table.into_stack());

                selected
                    .iter()
                    .map(|selected| {
                        let crate_name = &selected.name;
                        let version = &selected.version;

                        // If the manifest we're using points to a workspace, then
                        // ignore `publish = false` crates unless they are specifically selected.
                        // If the manifest points to a specific crate, then check the crate
                        // even if `publish = false` is set.
                        let is_explicitly_included = match &self.scope.mode {
                            ScopeMode::AllowList(packages) => packages.contains(&selected.name),
                            ScopeMode::DenyList(PackageSelection {
                                explicitly_included_packages,
                                ..
                            }) => explicitly_included_packages.contains(&selected.name),
                        };
                        let is_implied = !is_explicitly_included
                            && metadata.workspace_members.len() > 1
                            && selected.publish == Some(vec![]);
                        if is_implied {
                            config.log_verbose(|config| {
                                config.shell_status(
                                    "Skipping",
                                    format_args!("{crate_name} v{version} (current)"),
                                )
                            })?;
                            Ok(None)
                        } else {
                            let overrides = overrides_for_workspace_package(
                                selected,
                                workspace_overrides.as_deref(),
                            )?;

                            Ok(Some(CrateToCheck {
                                overrides,
                                current_crate_data: CrateDataForRustdoc {
                                    crate_type: rustdoc_gen::CrateType::Current,
                                    name: crate_name.to_string(),
                                    feature_config: &self.current_feature_config,
                                    build_target: self.build_target.as_deref(),
                                },
                                baseline_crate_data: CrateDataForRustdoc {
                                    crate_type: rustdoc_gen::CrateType::Baseline {
                                        highest_allowed_version: Some(version.clone()),
                                    },
                                    name: crate_name.to_string(),
                                    feature_config: &self.baseline_feature_config,
                                    build_target: self.build_target.as_deref(),
                                },
                            }))
                        }
                    })
                    .filter_map(|res| res.transpose())
                    .collect::<Result<Vec<_>, anyhow::Error>>()?
            }
        };

        let current_loader = self.get_rustdoc_generator(config, &self.current.source)?;
        let baseline_loader = self.get_rustdoc_generator(config, &self.baseline.source)?;
        let witness_target_dir = self.get_target_dir(&self.current.source)?;

        let crate_count = crates_to_check.len();
        // Create a report for each crate.
        // We want to run all the checks, even if one returns `Err`.
        let all_outcomes: Vec<anyhow::Result<(String, PendingCrateReport)>> = crates_to_check
            .into_iter()
            .enumerate()
            .map(|(index, selected)| {
                let start = std::time::Instant::now();
                let name = selected.current_crate_data.name.clone();

                let current_loader = rustdoc_gen::StatefulRustdocGenerator::couple_data(
                    &current_loader,
                    config,
                    &selected.current_crate_data,
                )
                .map_err(|err| log_terminal_error(config, err))?;
                let baseline_loader = rustdoc_gen::StatefulRustdocGenerator::couple_data(
                    &baseline_loader,
                    config,
                    &selected.baseline_crate_data,
                )
                .map_err(|err| log_terminal_error(config, err))?;

                let current_loader = current_loader
                    .prepare_generator(config)
                    .map_err(|err| log_terminal_error(config, err))?;
                let baseline_loader = baseline_loader
                    .prepare_generator(config)
                    .map_err(|err| log_terminal_error(config, err))?;

                let witness_data = witness_gen::WitnessGenerationData::new(
                    baseline_loader.get_data_request(),
                    current_loader.get_data_request(),
                    witness_target_dir.clone(),
                );

                let data_storage = generate_crate_data(
                    config,
                    generation_settings,
                    &current_loader,
                    &baseline_loader,
                )
                .map_err(|err| log_terminal_error(config, err))?;

                // Dropping the parsed crates and their indexes can take seconds.
                // Only the CLI can rely on process exit to reclaim that memory,
                // and earlier crates must free it for the rest of the workspace.
                let skip_rustdoc_drop = caller_will_exit && index + 1 == crate_count;
                let report = run_check_release(
                    config,
                    &data_storage,
                    &name,
                    CheckReleaseSettings {
                        release_type: self.release_type,
                        rustdoc_indexing_mode: self.rustdoc_indexing_mode,
                        skip_rustdoc_drop,
                    },
                    &selected.overrides,
                    &self.witness_generation,
                    witness_data,
                )?;
                if skip_rustdoc_drop {
                    std::mem::forget(data_storage);
                }
                config.shell_status(
                    "Finished",
                    format_args!("[{:>8.3}s] {name}", start.elapsed().as_secs_f32()),
                )?;
                Ok((name, report))
            })
            .collect();
        let crate_reports: BTreeMap<String, CrateReport> = {
            let mut reports = BTreeMap::new();
            let mut witness_run_reports = Vec::new();
            for outcome in all_outcomes {
                let (name, outcome) = outcome?;
                witness_run_reports.push(outcome.witness_run_report);
                reports.insert(name, outcome.report);
            }

            match witness_gen::finalize_retained_artifacts(config.run_id(), &witness_run_reports) {
                Ok(retained_artifact_dirs) => {
                    if !retained_artifact_dirs.is_empty() {
                        if retained_artifact_dirs.len() == 1 {
                            config.shell_note(format_args!(
                                "retained witness artifacts in {}",
                                retained_artifact_dirs[0].display()
                            ))?;
                        } else {
                            config.shell_note("retained witness artifacts in:")?;
                            for dir in retained_artifact_dirs {
                                writeln!(config.stderr(), "{:12}{}", "", dir.display())?;
                            }
                        }
                    }
                }
                Err(error) => {
                    config.shell_warn(format_args!(
                        "failed to retain witness artifacts: {error:#}"
                    ))?;
                }
            }
            reports
        };

        Ok(Report { crate_reports })
    }
}

fn overrides_for_workspace_package(
    package: &cargo_metadata::Package,
    workspace_overrides: Option<&[BTreeMap<String, QueryOverride>]>,
) -> Result<OverrideStack, anyhow::Error> {
    let lint_table = manifest::deserialize_lint_table(&package.metadata).with_context(|| {
        format!(
            "package `{}`'s [package.metadata.cargo-semver-checks] table is invalid (at {})",
            package.name, package.manifest_path,
        )
    })?;
    let selected_manifest =
        manifest::Manifest::parse_standalone(package.manifest_path.clone().into_std_path_buf())?;

    // N.B.: Do not use `==` here, because `==` is false for inherited values.
    let use_workspace_lints = matches!(
        selected_manifest.parsed.lints,
        cargo_toml::Inheritable::Inherited
    );
    let metadata_workspace_key = lint_table.as_ref().is_some_and(|x| x.workspace);

    let mut overrides = OverrideStack::new();
    if (use_workspace_lints || metadata_workspace_key)
        && let Some(workspace) = workspace_overrides
    {
        for level in workspace {
            overrides.push(level);
        }
    }
    if let Some(lint_table) = lint_table {
        for level in lint_table.into_stack() {
            overrides.push(&level);
        }
    }
    Ok(overrides)
}

#[cold]
fn log_terminal_error(config: &mut GlobalConfig, err: TerminalError) -> anyhow::Error {
    match err {
        TerminalError::WithAdvice(err, advice) => {
            if let Err(err) = config.log_error(|config| {
                writeln!(config.stderr(), "{advice}")?;
                Ok(())
            }) {
                return err;
            }
            err
        }
        TerminalError::Other(err) => err,
    }
}

/// Summary of version bumps from queries
#[derive(Debug)]
struct Bumps {
    major: u32,
    minor: u32,
}

impl Bumps {
    /// Minimum bump required to respect semver.
    /// For example, if the crate contains breaking changes, this is `Some(RequiredSemverUpdate::Major)`.
    /// If no additional bump is required, this is [`Option::None`].
    pub fn update_type(&self) -> Option<RequiredSemverUpdate> {
        if self.major > 0 {
            Some(RequiredSemverUpdate::Major)
        } else if self.minor > 0 {
            Some(RequiredSemverUpdate::Minor)
        } else {
            None
        }
    }
}

/// Report of semver check of one crate.
#[non_exhaustive]
#[derive(Debug)]
pub struct CrateReport {
    /// Bump between the current version and the baseline one.
    detected_bump: ActualSemverUpdate,
    /// Minimum additional bump (on top of `detected_bump`) required to respect semver.
    required_bumps: Bumps,
    /// Numbers of warning-level lints requiring minor and major bumps
    suggested_bumps: Bumps,
    /// Detailed information about individual lints
    lint_results: Vec<LintResult>,
    /// How long it took to run the selected queries
    checks_duration: Duration,
    /// Number of queries run
    selected_checks: usize,
    /// Number of ignored queries
    skipped_checks: usize,
    /// Witness statistics produced while evaluating this crate, if any.
    witness_statistics: Option<WitnessStatistics>,
}

impl CrateReport {
    /// Check whether this crate passed the semver check itself.
    ///
    /// This only reports whether the crate's authoritative lint results require
    /// a larger semver bump than was detected. It does not include witness
    /// execution failures; inspect [`Self::has_required_witness_errors`] or
    /// [`Self::witness_statistics`] separately when those matter.
    pub fn success(&self) -> bool {
        match self.required_bumps.update_type().map(ReleaseType::from) {
            // If `None`, no additional bump is required.
            None => true,
            // If `Some`, additional bump is required, so the report is not successful.
            Some(required_bump) => {
                // By design, `required_bump` should always be > `detected_bump`.
                // Let's assert that.
                match self.detected_bump {
                    // If user bumped the major version, any breaking change is accepted.
                    // So `required_bump` should be `None`.
                    ActualSemverUpdate::Major => {
                        panic!("detected_bump is major, while required_bump is {required_bump:?}")
                    }
                    ActualSemverUpdate::Minor => {
                        assert_eq!(required_bump, ReleaseType::Major);
                    }
                    ActualSemverUpdate::Patch | ActualSemverUpdate::NotChanged => {
                        assert!(matches!(
                            required_bump,
                            ReleaseType::Major | ReleaseType::Minor
                        ));
                    }
                }
                false
            }
        }
    }

    /// Whether required witness validation encountered an execution error.
    pub fn has_required_witness_errors(&self) -> bool {
        self.witness_statistics
            .as_ref()
            .is_some_and(|statistics| statistics.required_witness_errors() > 0)
    }

    /// Minimum bump required to respect semver.
    /// It's [`Option::None`] if no bump is required beyond the already-detected bump.
    pub fn required_bump(&self) -> Option<ReleaseType> {
        self.required_bumps.update_type().map(ReleaseType::from)
    }

    /// Bump between the current version and the baseline one.
    pub fn detected_bump(&self) -> ActualSemverUpdate {
        self.detected_bump
    }

    /// Additional witness-related statistics for this crate, if any were produced.
    pub fn witness_statistics(&self) -> Option<&WitnessStatistics> {
        self.witness_statistics.as_ref()
    }
}

/// Report of the whole analysis.
/// Contains a report for each crate checked.
#[non_exhaustive]
#[derive(Debug)]
pub struct Report {
    /// Collection containing the name and the report of each crate checked.
    crate_reports: BTreeMap<String, CrateReport>,
}

impl Report {
    /// `true` if none of the crates violate SemVer according to authoritative
    /// lint results.
    pub fn success(&self) -> bool {
        self.crate_reports.values().all(|report| report.success())
    }

    /// Whether any crate encountered a required witness execution error.
    pub fn has_required_witness_errors(&self) -> bool {
        self.crate_reports
            .values()
            .any(|report| report.has_required_witness_errors())
    }

    /// Reports of each crate checked, sorted by crate name.
    pub fn crate_reports(&self) -> &BTreeMap<String, CrateReport> {
        &self.crate_reports
    }
}

/// Options for generating **witness code**.  A witness is a minimal buildable
/// example of how downstream code could break for a specific breaking change.
///
/// See also: [`Witness`]
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct WitnessGeneration {
    /// Whether to print witness hints, short examples that show why a change is breaking,
    /// while not necessarily buildable standalone programs.  See [`Witness::hint_template`].
    pub show_hints: bool,
    /// Whether to run witness-based consistency checks for lints whose witness purpose is
    /// [`WitnessPurpose::ConsistencyCheck`]. Witnesses whose purpose is
    /// [`WitnessPurpose::RequiredForCorrectness`] always run.
    pub run_consistency_checks: bool,
}

impl WitnessGeneration {
    /// Creates a new [`WitnessGeneration`] instance with all optional witness output disabled.
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            show_hints: false,
            run_consistency_checks: false,
        }
    }
}

/// Witness-related statistics produced while checking one crate.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WitnessStatistics {
    not_confirmed_by_witness: usize,
    consistency_check_mismatches: usize,
    consistency_check_errors: usize,
    required_witness_errors: usize,
}

impl WitnessStatistics {
    pub(crate) const fn new(
        not_confirmed_by_witness: usize,
        consistency_check_mismatches: usize,
        consistency_check_errors: usize,
        required_witness_errors: usize,
    ) -> Self {
        Self {
            not_confirmed_by_witness,
            consistency_check_mismatches,
            consistency_check_errors,
            required_witness_errors,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.not_confirmed_by_witness == 0
            && self.consistency_check_mismatches == 0
            && self.consistency_check_errors == 0
            && self.required_witness_errors == 0
    }

    /// Number of `RequiredForCorrectness` candidate query results that were
    /// suppressed because the witness also compiled on the current crate,
    /// disproving the breakage.
    pub fn not_confirmed_by_witness(&self) -> usize {
        self.not_confirmed_by_witness
    }

    /// Number of `ConsistencyCheck` query results whose witness still compiled
    /// on the current crate. This is unexpected and indicates likely false-positives.
    pub fn consistency_check_mismatches(&self) -> usize {
        self.consistency_check_mismatches
    }

    /// Number of witness execution failures encountered while running
    /// `ConsistencyCheck` witnesses.
    pub fn consistency_check_errors(&self) -> usize {
        self.consistency_check_errors
    }

    /// Number of witness execution failures encountered while running
    /// `RequiredForCorrectness` witnesses.
    pub fn required_witness_errors(&self) -> usize {
        self.required_witness_errors
    }
}

fn generate_crate_data(
    config: &mut GlobalConfig,
    generation_settings: data_generation::GenerationSettings,
    current_loader: &rustdoc_gen::StatefulRustdocGenerator<'_, rustdoc_gen::ReadyState<'_>>,
    baseline_loader: &rustdoc_gen::StatefulRustdocGenerator<'_, rustdoc_gen::ReadyState<'_>>,
) -> Result<DataStorage, TerminalError> {
    load_matching_rustdocs(
        config,
        &current_loader.get_crate_data().name,
        &baseline_loader.get_crate_data().name,
        |cfg, cache| current_loader.load_rustdoc(cfg, generation_settings, cache),
        |cfg, cache| baseline_loader.load_rustdoc(cfg, generation_settings, cache),
    )
}

fn load_matching_rustdocs(
    config: &mut GlobalConfig,
    current_crate_name: &str,
    baseline_crate_name: &str,
    mut load_current: impl FnMut(
        &mut GlobalConfig,
        CacheSettings<()>,
    ) -> Result<LoadedRustdoc, TerminalError>,
    mut load_baseline: impl FnMut(
        &mut GlobalConfig,
        CacheSettings<()>,
    ) -> Result<LoadedRustdoc, TerminalError>,
) -> Result<DataStorage, TerminalError> {
    let mut current = load_current(config, CacheSettings::ReadWrite(()))?;
    let mut baseline = load_baseline(config, CacheSettings::ReadWrite(()))?;

    // A cached rustdoc JSON may have been produced by a different toolchain; if its
    // format version doesn't match the other crate, regenerate the cached artifact.
    //
    // Fix for: https://github.com/obi1kenobi/cargo-semver-checks/issues/415
    if baseline.storage.version() != current.storage.version() && baseline.from_cache {
        config
            .shell_status(
                "Removing",
                format_args!("stale cached baseline rustdoc for {baseline_crate_name}"),
            )
            .into_terminal_result()?;
        baseline = load_baseline(config, CacheSettings::WriteOnly(()))?;
    }
    if baseline.storage.version() != current.storage.version() && current.from_cache {
        config
            .shell_status(
                "Removing",
                format_args!("stale cached current rustdoc for {current_crate_name}"),
            )
            .into_terminal_result()?;
        current = load_current(config, CacheSettings::WriteOnly(()))?;
    }

    let (cur, base) = (current.storage.version(), baseline.storage.version());
    if base != cur {
        return Err(TerminalError::Other(anyhow::anyhow!(
            "cannot compare rustdoc JSON with mismatched format versions: \
             current is v{cur}, baseline is v{base}\n\
             note: both current and baseline rustdoc JSON must use the same format version \
             (for example, by using the same Rust toolchain to generate both)"
        )));
    }

    Ok(DataStorage::new(current.storage, baseline.storage))
}

fn manifest_path(project_root: &Path) -> anyhow::Result<PathBuf> {
    if project_root.is_dir() {
        let manifest_path = project_root.join("Cargo.toml");
        // Checking whether the file exists here is not necessary
        // (it will nevertheless be checked while parsing the manifest),
        // but it should give a nicer error message for the user.
        if manifest_path.exists() {
            Ok(manifest_path)
        } else {
            anyhow::bail!(
                "couldn't find Cargo.toml in directory {}",
                project_root.display()
            )
        }
    } else if project_root.ends_with("Cargo.toml") {
        // Even though the `project_root` should be a directory,
        // someone could by accident directly pass the path to the manifest
        // and we're kind enough to accept it.
        Ok(project_root.to_path_buf())
    } else {
        anyhow::bail!(
            "path '{}' is not a directory or a manifest",
            project_root.display()
        )
    }
}

fn manifest_metadata(project_root: &Path) -> anyhow::Result<cargo_metadata::Metadata> {
    let manifest_path = manifest_path(project_root)?;
    let mut command = cargo_metadata::MetadataCommand::new();
    let metadata = command.manifest_path(manifest_path).exec()?;
    Ok(metadata)
}

fn manifest_metadata_no_deps(project_root: &Path) -> anyhow::Result<cargo_metadata::Metadata> {
    let manifest_path = manifest_path(project_root)?;
    let mut command = cargo_metadata::MetadataCommand::new();
    let metadata = command.manifest_path(manifest_path).no_deps().exec()?;
    Ok(metadata)
}

fn get_cache_dir() -> anyhow::Result<PathBuf> {
    let project_dirs =
        ProjectDirs::from("", "", "cargo-semver-checks").context("can't determine project dirs")?;
    let cache_dir = project_dirs.cache_dir();
    std::fs::create_dir_all(cache_dir).context("can't create cache dir")?;
    Ok(cache_dir.to_path_buf())
}

fn get_target_dir_from_project_root(source: &RustdocSource) -> anyhow::Result<Option<PathBuf>> {
    Ok(match source {
        RustdocSource::Root(root) => {
            let metadata = manifest_metadata_no_deps(root)?;
            let target = metadata.target_directory.as_std_path().join(util::SCOPE);
            Some(target)
        }
        RustdocSource::Revision(root, rev) => {
            let metadata = manifest_metadata_no_deps(root)?;
            let target = metadata.target_directory.as_std_path().join(util::SCOPE);
            let target = target.join(format!("git-{}", util::slugify(rev)));
            Some(target)
        }
        RustdocSource::Rustdoc(_path) => None,
        RustdocSource::VersionFromRegistry(_version) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type LoadSeq<'a> = &'a [(u32, bool)];
    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs_err::remove_dir_all(&self.0);
        }
    }

    fn run_with_stderr<T>(dir: &Path, f: impl FnOnce(&mut GlobalConfig) -> T) -> (T, String) {
        let log = dir.join("stderr.txt");
        let mut cfg = GlobalConfig::new();
        let file = fs_err::File::create(&log).expect("failed to create stderr file");
        cfg.set_log_level(Some(log::Level::Info));
        cfg.set_stderr(Box::new(file)).set_err_color_choice(false);
        let res = f(&mut cfg);
        drop(cfg);
        let err = fs_err::read_to_string(&log).expect("failed to read captured stderr");
        (res, err)
    }

    #[test]
    fn mismatched_rustdoc_format_versions_and_stale_cache_handling() {
        let dir = TempDir(std::env::temp_dir().join(format!("csc-{:x}", rand::random::<u128>())));
        fs_err::create_dir(&dir.0).expect("failed to create test temp dir");
        let path = |v: u32| dir.0.join(format!("v{v}.json"));
        for v in [60, 61] {
            let json = format!(
                r#"{{"root":0,"includes_private":false,"index":{{"0":{{"id":0,"crate_id":0,"name":"demo","visibility":"public","links":{{}},"attrs":[],
"inner":{{"module":{{"is_crate":true,"items":[],"is_stripped":false}}}}}}}},"paths":{{"0":{{"crate_id":0,"path":["demo"],"kind":"module"}},
"1":{{"crate_id":1,"path":["core","marker","Sized"],"kind":"trait"}}}},"external_crates":{{"1":{{"name":"core","path":""}}}},"target":{{"triple":"x86_64-unknown-linux-gnu","target_features":[]}},"format_version":{v}}}"#
            );
            fs_err::write(path(v), json).expect("failed to write rustdoc fixture");
        }
        let assert_mismatch = |err: &anyhow::Error, cur: u32, base: u32| {
            let msg = format!("{err:#}");
            let expected = format!("current is v{cur}, baseline is v{base}");
            assert!(msg.contains("mismatched format versions"), "{msg}");
            assert!(msg.contains(&expected), "{msg}");
        };

        for (cur, base) in [(60, 60), (61, 61), (60, 61), (61, 60)] {
            let (res, stderr) = run_with_stderr(&dir.0, |cfg| {
                let mut check = Check::new(Rustdoc::from_path(path(cur)));
                check
                    .set_baseline(Rustdoc::from_path(path(base)))
                    .check_release(cfg)
            });
            match res {
                Ok(report) if cur == base => assert!(report.success()),
                Err(err) if cur != base => assert_mismatch(&err, cur, base),
                other => panic!("unexpected result for ({cur}, {base}): {other:?}"),
            }
            assert!(!stderr.contains("stale cached"), "{stderr}");
        }

        let cases: &[(LoadSeq<'_>, LoadSeq<'_>, &str)] = &[
            (&[(61, false)], &[(60, true), (61, false)], "baseline"),
            (&[(60, true), (61, false)], &[(61, false)], "current"),
            (&[(60, false)], &[(61, true), (61, false)], "baseline"),
            (&[(61, false)], &[(60, false)], ""),
        ];
        for &(cur_seq, base_seq, stale_kind) in cases {
            let next = |seq: LoadSeq<'_>, idx: &mut usize, cache: CacheSettings<()>| {
                assert_eq!(matches!(cache, CacheSettings::ReadWrite(())), *idx == 0);
                assert_eq!(matches!(cache, CacheSettings::WriteOnly(())), *idx > 0);
                let &(ver, from_cache) = seq.get(*idx).expect("unexpected extra load");
                *idx += 1;
                let data = trustfall_rustdoc::load_rustdoc(&path(ver), None).expect("load rustdoc");
                Ok(LoadedRustdoc::new(data, from_cache))
            };
            let (mut ci, mut bi) = (0, 0);
            let (res, stderr) = run_with_stderr(&dir.0, |cfg| {
                let cur_fn = |_: &mut GlobalConfig, c| next(cur_seq, &mut ci, c);
                let base_fn = |_: &mut GlobalConfig, c| next(base_seq, &mut bi, c);
                load_matching_rustdocs(cfg, "demo", "demo", cur_fn, base_fn)
            });
            assert_eq!((ci, bi), (cur_seq.len(), base_seq.len()));
            let (cv, bv) = (cur_seq[ci - 1].0, base_seq[bi - 1].0);
            match res {
                Ok(s) if cv == bv => {
                    assert_eq!(s.current_crate().version(), cv);
                    assert_eq!(s.baseline_crate().version(), bv);
                }
                Err(TerminalError::Other(err)) if cv != bv => assert_mismatch(&err, cv, bv),
                other => panic!("unexpected result for ({cv}, {bv}): {other:?}"),
            }
            let hits = stderr.matches("stale cached").count();
            assert_eq!(hits, usize::from(!stale_kind.is_empty()), "{stderr}");
            let msg = format!("stale cached {stale_kind} rustdoc for demo");
            assert!(stale_kind.is_empty() || stderr.contains(&msg), "{stderr}");
        }
    }
}
