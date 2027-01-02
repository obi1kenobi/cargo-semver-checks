use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use itertools::Itertools;
use serde::Serialize;
use tame_index::IndexKrate;
use trustfall_rustdoc::VersionedStorage;

use crate::GlobalConfig;
use crate::data_generation::{
    CacheSettings, CrateDataRequest, GenerationSettings, IntoTerminalResult as _, PreparedRustdoc,
    ProgressCallbacks, TerminalError,
};
use crate::manifest::Manifest;
use crate::util::atomic_write;

#[derive(Debug, Clone)]
pub(crate) enum CrateSource<'a> {
    Registry {
        versioned_krate: &'a tame_index::IndexVersion,
    },
    ManifestPath {
        manifest: &'a Manifest,
    },
}

impl CrateSource<'_> {
    /// Returns features listed in `[features]` section in the manifest
    /// <https://doc.rust-lang.org/cargo/reference/features.html#the-features-section>
    pub(crate) fn regular_features(&self) -> Vec<String> {
        match self {
            Self::Registry {
                versioned_krate, ..
            } => versioned_krate
                .features()
                .map(|(k, _v)| k)
                .cloned()
                .collect(),
            Self::ManifestPath { manifest } => manifest.parsed.features.keys().cloned().collect(),
        }
    }

    /// Returns features implicitly defined by optional dependencies
    /// <https://doc.rust-lang.org/cargo/reference/features.html#optional-dependencies>
    pub(crate) fn implicit_features(&self) -> std::collections::BTreeSet<String> {
        let mut implicit_features: std::collections::BTreeSet<_> = match self {
            Self::Registry {
                versioned_krate, ..
            } => versioned_krate
                .dependencies()
                .iter()
                .filter(|dep| dep.is_optional())
                .map(|dep| dep.name.to_string())
                .collect(),
            Self::ManifestPath { manifest } => {
                let mut dependencies = manifest.parsed.dependencies.clone();
                for target in manifest.parsed.target.values() {
                    // Fixes https://github.com/obi1kenobi/cargo-semver-checks/issues/369
                    // This part is not relevant to `Self::Registry`, because
                    // it doesn't have a `target` field and doesn't differentiate dependencies
                    // between different targets.
                    dependencies.extend(target.dependencies.clone());
                }
                dependencies
                    .iter()
                    .filter_map(|(name, dep)| {
                        if dep.optional() {
                            Some(name.clone())
                        } else {
                            None
                        }
                    })
                    .collect()
            }
        };

        let feature_defns: Vec<&String> = match self {
            Self::Registry {
                versioned_krate, ..
            } => versioned_krate.features().flat_map(|(_k, v)| v).collect(),
            Self::ManifestPath { manifest } => {
                manifest.parsed.features.values().flatten().collect()
            }
        };

        for feature_defn in feature_defns {
            // "If you specify the optional dependency with the dep: prefix anywhere
            //  in the [features] table, that disables the implicit feature."
            // https://doc.rust-lang.org/cargo/reference/features.html#optional-dependencies
            if let Some(optional_dep) = feature_defn.strip_prefix("dep:") {
                implicit_features.remove(optional_dep);
            }
        }
        implicit_features
    }

    /// Sometimes crates ship types with fields or variants that are included
    /// only when certain features are enabled.
    ///
    /// By default, we want to generate rustdoc with `--all-features`,
    /// but that option isn't available outside of the current crate,
    /// so we have to implement it ourselves.
    pub(crate) fn all_features(&self) -> Vec<String> {
        // Implicit features from optional dependencies have to be added separately
        // from regular features: https://github.com/obi1kenobi/cargo-semver-checks/issues/265
        let mut all_crate_features = self.implicit_features();
        all_crate_features.extend(self.regular_features());
        all_crate_features.into_iter().collect()
    }

    /// Sometimes crates include features that are not meant for public use
    /// or otherwise don't adhere to semver:
    ///  - private features, like `bench` used for internal benchmarking only
    ///  - nightly-only features, like `nightly`
    ///  - unstable features containing experimental code, like `unstable`
    ///
    /// To ensure the best possible out-of-the-box user experience,
    /// this function attempts to heuristically exclude feature names like above.
    ///
    /// The heuristics are based on the name since cargo does not currently include
    /// a mechanism for marking features as private/hidden/unstable. When such
    /// mechanisms are available in cargo, we'll update this functionality to make
    /// use of them. Relevant cargo issues:
    /// - unstable/nightly-only features: <https://github.com/rust-lang/cargo/issues/10881>
    /// - private/hidden features:        <https://github.com/rust-lang/cargo/issues/10882>
    ///
    /// Because of the above, this function filters out features with names:
    /// - `unstable`
    /// - `nightly`
    /// - `bench`
    /// - `no_std`
    ///   and any features with prefix:
    /// - `_`
    /// - `unstable_`
    /// - `unstable-`
    fn heuristically_included_features(&self) -> Vec<String> {
        let features_ignored_by_default = std::collections::HashSet::from([
            String::from("unstable"),
            String::from("nightly"),
            String::from("bench"),
            String::from("no_std"),
        ]);

        let prefix_ignored_by_default = ["_", "unstable-", "unstable_"];

        let filter_feature_names =
            |feature_name: &String| !features_ignored_by_default.contains(feature_name);

        let filter_feature_prefix = |feature_name: &String| {
            !prefix_ignored_by_default
                .iter()
                .any(|p| feature_name.starts_with(p))
        };

        self.all_features()
            .into_iter()
            .filter(filter_feature_names)
            .filter(filter_feature_prefix)
            .collect()
    }

    /// Returns features to explicitly enable. Does not fetch default features,
    /// which are enabled separately.
    ///
    /// For baseline version, the extra features that do not exist are ignored,
    /// because they could be just added to the current version.
    /// A warning is issued in this case.
    pub(crate) fn feature_list_from_config(
        &self,
        global_config: &mut GlobalConfig,
        feature_config: &FeatureConfig,
    ) -> Vec<String> {
        let all_features: std::collections::HashSet<String> =
            self.all_features().into_iter().collect();

        let result = [
            match feature_config.features_group {
                FeaturesGroup::All => self.all_features(),
                FeaturesGroup::Heuristic => self.heuristically_included_features(),
                FeaturesGroup::Default | FeaturesGroup::None => vec![],
            },
            feature_config.extra_features.clone(),
        ]
        .concat();

        result
            .into_iter()
            .filter(|feature_name| {
                if !all_features.contains(feature_name) && feature_config.is_baseline {
                    global_config
                        .shell_warn(format!(
                            "Feature `{feature_name}` is not present in the baseline."
                        ))
                        .expect("print failed");
                    false
                } else {
                    true
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub(crate) enum CrateType {
    Current,
    Baseline {
        /// When the baseline is being generated from registry
        /// and no specific version was chosen, we want to select a version
        /// that is the same or older than the version of the current crate.
        highest_allowed_version: Option<semver::Version>,
    },
}

/// Configuration used to choose features to enable.
/// Separate configs are used for baseline and current versions.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct FeatureConfig {
    /// Feature set chosen as the foundation.
    pub(crate) features_group: FeaturesGroup,
    /// Explicitly enabled features.
    pub(crate) extra_features: Vec<String>,
    pub(crate) is_baseline: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) enum FeaturesGroup {
    All,
    Default,
    Heuristic,
    None,
}

impl FeatureConfig {
    pub(crate) fn default_for_current() -> Self {
        // The default behaviour for both version is the heuristic approach.
        Self {
            features_group: FeaturesGroup::Heuristic,
            extra_features: Vec::new(),
            is_baseline: false,
        }
    }

    pub(crate) fn default_for_baseline() -> Self {
        Self {
            features_group: FeaturesGroup::Heuristic,
            extra_features: Vec::new(),
            is_baseline: true,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CrateDataForRustdoc<'a> {
    pub(crate) crate_type: CrateType,
    pub(crate) name: String,
    pub(crate) feature_config: &'a FeatureConfig,
    pub(crate) build_target: Option<&'a str>,
}

pub(crate) fn generate_data_request<'a>(
    config: &mut GlobalConfig,
    crate_source: CrateSource<'a>,
    crate_data: &CrateDataForRustdoc<'a>,
) -> CrateDataRequest<'a> {
    let extra_features: BTreeSet<Cow<'_, str>> = crate_source
        .feature_list_from_config(config, crate_data.feature_config)
        .into_iter()
        .map(Cow::Owned)
        .collect();
    let default_features = matches!(
        crate_data.feature_config.features_group,
        FeaturesGroup::All | FeaturesGroup::Default | FeaturesGroup::Heuristic
    );

    match crate_source {
        CrateSource::Registry {
            versioned_krate, ..
        } => CrateDataRequest::from_index(
            versioned_krate,
            default_features,
            extra_features,
            crate_data.build_target,
            matches!(
                crate_data.crate_type,
                crate::rustdoc_gen::CrateType::Baseline { .. }
            ),
        ),
        CrateSource::ManifestPath { manifest } => CrateDataRequest::from_local_project(
            manifest,
            default_features,
            extra_features,
            crate_data.build_target,
            matches!(
                crate_data.crate_type,
                crate::rustdoc_gen::CrateType::Baseline { .. }
            ),
        ),
    }
}

fn terminal_context<C>(err: TerminalError, context: C) -> TerminalError
where
    C: std::fmt::Display + Send + Sync + 'static,
{
    match err {
        TerminalError::WithAdvice(err, advice) => {
            TerminalError::WithAdvice(err.context(context), advice)
        }
        TerminalError::Other(err) => TerminalError::Other(err.context(context)),
    }
}

pub(crate) enum RustdocGenerator {
    File(RustdocFromFile),
    ProjectRoot(RustdocFromProjectRoot),
    GitRevision(RustdocFromGitRevision),
    Registry(RustdocFromRegistry),
}

impl From<RustdocFromFile> for RustdocGenerator {
    fn from(value: RustdocFromFile) -> Self {
        Self::File(value)
    }
}

impl From<RustdocFromProjectRoot> for RustdocGenerator {
    fn from(value: RustdocFromProjectRoot) -> Self {
        Self::ProjectRoot(value)
    }
}

impl From<RustdocFromGitRevision> for RustdocGenerator {
    fn from(value: RustdocFromGitRevision) -> Self {
        Self::GitRevision(value)
    }
}

impl From<RustdocFromRegistry> for RustdocGenerator {
    fn from(value: RustdocFromRegistry) -> Self {
        Self::Registry(value)
    }
}

/// A rustdoc generator state machine, to progress through the states of processing
pub(crate) struct StatefulRustdocGenerator<'a, S> {
    coupled_state: S,
    crate_data: &'a CrateDataForRustdoc<'a>,
}

pub(crate) enum CoupledState<'a> {
    File {
        generator: &'a RustdocFromFile,
    },
    ProjectRoot {
        generator: &'a RustdocFromProjectRoot,
    },
    // GitRevision variant exists purely for improved errors
    GitRevision {
        generator: &'a RustdocFromGitRevision,
    },
    // Registry requests need a list of crate versions to query
    Registry {
        generator: &'a RustdocFromRegistry,
        krate: tame_index::IndexKrate,
    },
}

pub(crate) enum ReadyState<'a> {
    // File source is maintained
    File {
        generator: &'a RustdocFromFile,
    },

    // These are the only values needed for rustdoc generation, and generation operations are not
    // generator specific, meaning fallible operations will not gain additional context from the
    // additional source context of multiple variants
    Generator {
        target_root: &'a PathBuf,
        data_request: CrateDataRequest<'a>,
    },
}

impl<S> StatefulRustdocGenerator<'_, S> {
    /// Retrieve the crate data for this generator
    pub(crate) fn get_crate_data(&self) -> &CrateDataForRustdoc<'_> {
        self.crate_data
    }
}

impl<'a> StatefulRustdocGenerator<'a, CoupledState<'a>> {
    /// Prepare a [`RustdocGenerator`] for rustdoc generation, coupling it with necessary data.
    pub(crate) fn couple_data(
        generator: &'a RustdocGenerator,
        config: &mut GlobalConfig,
        crate_data: &'a CrateDataForRustdoc<'a>,
    ) -> Result<Self, TerminalError> {
        let coupled_data = match generator {
            RustdocGenerator::File(generator) => CoupledState::File { generator },

            RustdocGenerator::ProjectRoot(generator) => CoupledState::ProjectRoot { generator },

            RustdocGenerator::GitRevision(generator) => CoupledState::GitRevision { generator },

            RustdocGenerator::Registry(generator) => {
                let krate = generator.get_krate(config, crate_data).map_err(|err| {
                    terminal_context(
                        err,
                        "failed to retrieve index of crate versions from registry",
                    )
                })?;
                CoupledState::Registry { generator, krate }
            }
        };

        Ok(Self {
            coupled_state: coupled_data,
            crate_data,
        })
    }

    /// Prepare a [`CoupledState`] for rustdoc generation, extracting necessary internal data,
    /// and creating an appropriate data request
    pub(crate) fn prepare_generator(
        &self,
        config: &mut GlobalConfig,
    ) -> Result<StatefulRustdocGenerator<'_, ReadyState<'_>>, TerminalError> {
        let crate_data = self.crate_data;

        let (crate_source, target_root) = match &self.coupled_state {
            CoupledState::File { generator } => {
                return Ok(StatefulRustdocGenerator {
                    coupled_state: ReadyState::File { generator },
                    crate_data,
                });
            }
            CoupledState::ProjectRoot { generator } => {
                let source = generator
                    .get_crate_source(crate_data)
                    .map_err(|err| terminal_context(err, "failed to retrieve local crate data"))?;
                (source, &generator.target_root)
            }
            CoupledState::GitRevision { generator } => {
                let source = generator.get_crate_source(crate_data).map_err(|err| {
                    terminal_context(err, "failed to retrieve local crate data from git revision")
                })?;
                (source, &generator.path.target_root)
            }
            CoupledState::Registry { generator, krate } => {
                let source = generator
                    .get_crate_source(crate_data, krate)
                    .map_err(|err| {
                        terminal_context(err, "failed to retrieve crate data from registry")
                    })?;
                (source, &generator.target_root)
            }
        };

        let data_request = generate_data_request(config, crate_source, crate_data);

        Ok(StatefulRustdocGenerator {
            coupled_state: ReadyState::Generator {
                target_root,
                data_request,
            },
            crate_data,
        })
    }
}

impl<'a> StatefulRustdocGenerator<'a, ReadyState<'a>> {
    /// Get the computed data request for this generator, if one exists
    pub(crate) fn get_data_request(&self) -> Option<&CrateDataRequest<'_>> {
        match &self.coupled_state {
            ReadyState::File { .. } => None,
            ReadyState::Generator { data_request, .. } => Some(data_request),
        }
    }

    /// Select or generate the rustdoc JSON file without parsing it.
    ///
    /// For registry crates, this method looks for cached JSON and Cargo metadata.
    /// If either file is missing or the metadata can't be read or parsed,
    /// it builds the crate and tries to cache both files.
    pub(crate) fn prepare_rustdoc(
        &self,
        callbacks: &mut dyn ProgressCallbacks,
        settings: GenerationSettings,
    ) -> Result<PreparedRustdoc<'_>, TerminalError> {
        self.prepare_with_cache_settings(callbacks, settings, CacheSettings::ReadWrite(()))
    }

    fn prepare_with_cache_settings(
        &self,
        callbacks: &mut dyn ProgressCallbacks,
        generation_settings: GenerationSettings,
        cache_settings: CacheSettings<()>,
    ) -> Result<PreparedRustdoc<'_>, TerminalError> {
        match &self.coupled_state {
            ReadyState::File { generator } => Ok(PreparedRustdoc::from_file(&generator.path)),
            ReadyState::Generator {
                target_root,
                data_request,
            } => data_request.prepare(
                target_root,
                cache_settings.with_path(&target_root.join("cache")),
                generation_settings,
                callbacks,
            ),
        }
    }

    /// Return the loaded data or rebuild the crate if its cached JSON failed to load.
    ///
    /// The caller should pass the `Ok` value from `RustdocLoadResult::finish()`
    /// for a load prepared by [`Self::prepare_rustdoc`] on this generator.
    /// Before passing `None`, the caller must wait for other loads to finish
    /// reading the same cache entry, because [`Self::reload_rustdoc`] can replace it.
    pub(crate) fn rebuild_if_cache_read_failed(
        &self,
        callbacks: &mut dyn ProgressCallbacks,
        settings: GenerationSettings,
        data: Option<VersionedStorage>,
    ) -> Result<VersionedStorage, TerminalError> {
        match data {
            Some(data) => Ok(data),
            None => self.reload_rustdoc(callbacks, settings),
        }
    }

    /// Reread an explicit file or rebuild the crate rustdoc without reading the cache.
    ///
    /// For registry crates, the caller must wait for other loads to finish
    /// reading the same cache entry before calling this method. Otherwise,
    /// the rebuild could replace the JSON after another load has already
    /// read the old metadata.
    pub(crate) fn reload_rustdoc(
        &self,
        callbacks: &mut dyn ProgressCallbacks,
        settings: GenerationSettings,
    ) -> Result<VersionedStorage, TerminalError> {
        self.prepare_with_cache_settings(callbacks, settings, CacheSettings::WriteOnly(()))?
            .load_without_cache_recovery(callbacks)
    }
}

#[derive(Debug)]
pub(crate) struct RustdocFromFile {
    path: PathBuf,
}

impl RustdocFromFile {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

#[derive(Debug)]
pub(crate) struct RustdocFromProjectRoot {
    project_root: PathBuf,
    manifests: HashMap<String, Manifest>,
    manifest_errors: HashMap<PathBuf, anyhow::Error>,
    duplicate_packages: HashMap<String, Vec<PathBuf>>,
    target_root: PathBuf,
}

impl RustdocFromProjectRoot {
    /// # Arguments
    /// * `project_root` - Path to a directory with the manifest or with subdirectories with the manifests.
    /// * `target_root` - Path to a directory where the placeholder manifest / rustdoc can be created.
    /// * `directory_symlinks` - Materialized directory aliases to exclude from manifest discovery.
    pub(crate) fn new(
        project_root: &std::path::Path,
        target_root: &std::path::Path,
        directory_symlinks: BTreeSet<PathBuf>,
    ) -> anyhow::Result<Self> {
        let mut manifests_by_path: HashMap<PathBuf, Manifest> = HashMap::new();
        let mut manifest_errors = HashMap::new();

        // First, scan the contents of the root directory for `Cargo.toml` files.
        // Parse such files' contents into `Manifest` values.
        // Directory aliases must remain available to Cargo without discovering their manifests
        // again as separate definitions of the same packages.
        let walker = ignore::WalkBuilder::new(project_root)
            .filter_entry(move |entry| !directory_symlinks.contains(entry.path()))
            .build();
        for result in walker {
            let entry = result?;
            if entry.file_name() == "Cargo.toml" {
                let path = entry.into_path();
                match crate::manifest::Manifest::parse(path.clone()) {
                    Ok(manifest) => {
                        manifests_by_path.insert(path, manifest);
                    }
                    Err(e) => {
                        manifest_errors.insert(path, e);
                    }
                }
            }
        }

        // Then, figure out which packages are defined by those manifests.
        // If some package name is defined by more than one manifest, record an error.
        let mut package_manifests: HashMap<String, (PathBuf, Manifest)> = HashMap::new();
        let mut duplicate_packages: HashMap<String, Vec<PathBuf>> = Default::default();
        for (path, manifest) in manifests_by_path.into_iter() {
            let name = match crate::manifest::get_package_name(&manifest) {
                Ok(name) => name.to_string(),
                Err(e) => {
                    manifest_errors.insert(path.clone(), e);
                    continue;
                }
            };

            if let Some(duplicates) = duplicate_packages.get_mut(&name) {
                // This package is defined in multiple manifests already.
                // Add to the list of duplicate manifests that define it.
                duplicates.push(path);
            } else if let Some((prev_path, _)) =
                package_manifests.insert(name.clone(), (path, manifest))
            {
                // This is the first duplicate entry for this package.
                // Remove it from the `package_manifests` and add both
                // conflicting manifests to the duplicates list.
                let (path, _) = package_manifests
                    .remove(&name)
                    .expect("elements we just inserted weren't present");
                duplicate_packages.insert(name, vec![prev_path, path]);
            }
        }
        for paths in duplicate_packages.values_mut() {
            paths.sort_unstable();
        }

        let manifests = package_manifests
            .into_iter()
            .map(|(package, (_, manifest))| (package, manifest))
            .collect();

        Ok(Self {
            project_root: project_root.to_owned(),
            manifests,
            manifest_errors,
            duplicate_packages,
            target_root: target_root.to_owned(),
        })
    }

    fn get_crate_source(
        &self,
        crate_data: &CrateDataForRustdoc<'_>,
    ) -> Result<CrateSource<'_>, TerminalError> {
        let manifest = self.manifests.get(&crate_data.name).ok_or_else(|| {
            if let Some(duplicates) = self.duplicate_packages.get(&crate_data.name) {
                let duplicates = duplicates.iter().map(|p| p.display()).join("\n  ");
                let err = anyhow::anyhow!(
                    "package `{}` is ambiguous: it is defined by in multiple manifests within the root path {}\n\ndefined in:\n  {duplicates}",
                    crate_data.name,
                    self.project_root.display(),
                );
                err
            } else {
                let err = anyhow::anyhow!(
                    "package `{}` not found in {}",
                    crate_data.name,
                    self.project_root.display(),
                );
                if self.manifest_errors.is_empty() {
                    err
                } else {
                    let cause_list = self
                        .manifest_errors
                        .values()
                        .map(|error| format!("  {error:#},"))
                        .join("\n");
                    let possible_causes = format!("possibly due to errors: [\n{cause_list}\n]");
                    err.context(possible_causes)
                }
            }
        }).into_terminal_result()?;

        Ok(CrateSource::ManifestPath { manifest })
    }
}

#[derive(Debug)]
pub(crate) struct RustdocFromGitRevision {
    path: RustdocFromProjectRoot,
}

impl RustdocFromGitRevision {
    pub fn with_rev(
        source: &std::path::Path,
        target: &std::path::Path,
        rev: &str,
        config: &mut GlobalConfig,
    ) -> anyhow::Result<Self> {
        config.shell_status("Cloning", rev)?;
        let repo = gix::ThreadSafeRepository::discover_with_environment_overrides(source)
            .map(gix::Repository::from)?;

        let tree_id = repo.rev_parse_single(&*format!("{rev}^{{tree}}"))?;
        let (tree_dir, directory_symlinks) = extract_revision_tree(tree_id, target, config)?;

        let path = RustdocFromProjectRoot::new(&tree_dir, target, directory_symlinks)?;
        Ok(Self { path })
    }

    pub(crate) fn get_crate_source(
        &self,
        crate_data: &CrateDataForRustdoc<'_>,
    ) -> Result<CrateSource<'_>, TerminalError> {
        // As a wrapper around RustdocFromProjectRoot, this just serves to provide additional error context
        self.path.get_crate_source(crate_data).map_err(|err| {
            terminal_context(
                err,
                "failed to retrieve manifest file from git revision source",
            )
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SymlinkMode {
    /// Represent symlinked data with a symlink. Requires OS / filesystem support.
    Native,
    /// Represent symlinked data by materializing a new copy of the data in the symlink's target.
    ///
    /// Does not require particular OS / filesystem support. However, some data configurations
    /// representable by cyclic symlinks are not representable in this mode and will error out.
    Copy,
}

fn extract_revision_tree(
    tree: gix::Id<'_>,
    target: &std::path::Path,
    config: &mut GlobalConfig,
) -> anyhow::Result<(PathBuf, BTreeSet<PathBuf>)> {
    fs_err::create_dir_all(target)?;
    // Earlier versions of cargo-semver-checks extracted copied files and directories
    // under the tree ID. Keep compatibility: the original location is for `SymlinkMode::Copy`
    // extractions and for trees whose contents need no links.
    let (mode, base) = if tree_has_symlinks(tree)? && can_follow_symlinks(target)? {
        (SymlinkMode::Native, target.join("native"))
    } else {
        (SymlinkMode::Copy, target.to_owned())
    };
    let tree_dir = base.join(tree.to_string());
    fs_err::create_dir_all(&tree_dir)?;
    let directory_symlinks = extract_tree(tree, &tree_dir, mode, config)?;
    Ok((tree_dir, directory_symlinks))
}

fn tree_has_symlinks(tree: gix::Id<'_>) -> anyhow::Result<bool> {
    for entry in tree.object()?.try_into_tree()?.iter() {
        let entry = entry?;
        if entry.mode().is_link() || (entry.mode().is_tree() && tree_has_symlinks(entry.id())?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// In gix 0.90.0 and 0.91.0 (gix-fs 0.24.1 and 1.0.0), `Capabilities::probe_dir`
/// inspects a dangling link with `symlink_metadata`. That succeeds on Linux
/// `nosymfollow` mounts, where Cargo cannot open files through a symlink.
/// A link to `.` lets us check traversal using the cache directory itself.
fn can_follow_symlinks(dir: &Path) -> anyhow::Result<bool> {
    let probe = dir.join(format!(
        ".semver-checks-link-{:032x}",
        rand::random::<u128>()
    ));
    if gix::fs::symlink::create(Path::new("."), &probe).is_err() {
        return Ok(false);
    }

    let follows = fs_err::metadata(&probe).is_ok_and(|metadata| metadata.is_dir());
    gix::fs::symlink::remove(&probe)
        .with_context(|| format!("failed to remove symlink probe {}", probe.display()))?;
    Ok(follows)
}

fn extract_tree(
    tree: gix::Id<'_>,
    target: &std::path::Path,
    mode: SymlinkMode,
    config: &mut GlobalConfig,
) -> anyhow::Result<BTreeSet<PathBuf>> {
    let mut symlinks = Vec::new();
    extract_tree_entries(tree, target, &mut symlinks)?;
    expand_symlinks(target, symlinks, mode, config)
}

fn extract_tree_entries(
    tree: gix::Id<'_>,
    target: &std::path::Path,
    symlinks: &mut Vec<(PathBuf, PathBuf)>,
) -> anyhow::Result<()> {
    for entry in tree.object()?.try_into_tree()?.iter() {
        let entry = entry?;
        let mode = entry.mode();
        let path = target.join(bytes2str(entry.filename()));
        if mode.is_tree() {
            fs_err::create_dir_all(&path)?;
            extract_tree_entries(entry.id(), &path, symlinks)?;
        } else if mode.is_blob() || mode.is_link() {
            let blob = entry.object()?;
            assert!(
                blob.kind.is_blob(),
                "we are not working on a corrupted repository"
            );
            if mode.is_link() {
                // Use the same target spelling as a gix checkout, including intermediate
                // directory aliases that a build script can observe with read_link().
                let target =
                    gix::path::to_native_path_on_windows(gix::bstr::BStr::new(&blob.data))?;
                symlinks.push((path, target.into_owned()));
            } else {
                write_file_if_changed(&path, &blob.data)?;
            }
        }
    }

    Ok(())
}

/// Returns `Ok(None)` when resolution must wait for a pending symlink to be materialized.
fn resolve_symlink_target(
    root: &std::path::Path,
    symlink: &std::path::Path,
    target: &std::path::Path,
    pending_symlinks: &BTreeSet<PathBuf>,
    directory_symlinks: &BTreeMap<PathBuf, PathBuf>,
) -> anyhow::Result<Option<PathBuf>> {
    if target.is_absolute() {
        bail!("cannot expand absolute symlink target {}", target.display());
    }

    let relative_parent = symlink
        .parent()
        .and_then(|parent| parent.strip_prefix(root).ok())
        .with_context(|| {
            format!(
                "symlink path is outside the extracted tree: {}",
                symlink.display()
            )
        })?;
    let mut resolved_target = root.to_path_buf();
    for component in relative_parent.join(target).components() {
        match component {
            std::path::Component::Normal(component) => {
                resolved_target.push(component);
                if pending_symlinks.contains(&resolved_target) {
                    return Ok(None);
                }
                // Follow the directory alias before applying any subsequent `..`.
                // When aliases are copied, their original targets exist only in this map.
                if let Some(source) = directory_symlinks.get(&resolved_target) {
                    resolved_target.clone_from(source);
                }
            }
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if resolved_target == root {
                    bail!(
                        "symlink target points outside the extracted tree: {}",
                        target.display()
                    );
                }
                resolved_target.pop();
            }
            std::path::Component::Prefix(_) | std::path::Component::RootDir => {
                bail!("cannot expand absolute symlink target {}", target.display());
            }
        }
    }

    Ok(Some(resolved_target))
}

fn expand_symlinks(
    root: &std::path::Path,
    mut symlinks: Vec<(PathBuf, PathBuf)>,
    mode: SymlinkMode,
    config: &mut GlobalConfig,
) -> anyhow::Result<BTreeSet<PathBuf>> {
    let native_root = (mode == SymlinkMode::Native)
        .then(|| fs_err::canonicalize(root))
        .transpose()?;
    let mut directory_symlinks = BTreeMap::new();
    while !symlinks.is_empty() {
        let symlink_paths: BTreeSet<_> = symlinks.iter().map(|(path, _)| path.clone()).collect();
        let mut deferred = Vec::new();
        let mut missing = Vec::new();
        let mut materialized_any = false;

        for (path, unresolved_target) in symlinks {
            // Wait for links along the target path and inside directories being copied.
            // Component lookups and one range lookup take O(depth * log N) path comparisons
            // per target, though a chain of links can still require one pass per link.
            let Some(mut target) = resolve_symlink_target(
                root,
                &path,
                &unresolved_target,
                &symlink_paths,
                &directory_symlinks,
            )?
            else {
                deferred.push((path, unresolved_target));
                continue;
            };

            // Copies need the target's contents first. A native link to an ancestor
            // can be created immediately, even when the target contains the link itself.
            // Paths sort by component, so the first candidate suffices to find a descendant.
            if mode == SymlinkMode::Copy
                && symlink_paths
                    .range::<PathBuf, _>(&target..)
                    .next()
                    .is_some_and(|pending| pending.starts_with(&target))
            {
                deferred.push((path, unresolved_target));
                continue;
            }

            let metadata = if let Some(native_root) = &native_root {
                let Some(actual) = native_link_referent(root, &path, &unresolved_target)? else {
                    missing.push((path, unresolved_target));
                    continue;
                };
                let relative = actual.strip_prefix(native_root).with_context(|| {
                    format!(
                        "symlink target points outside the extracted tree: {}",
                        unresolved_target.display()
                    )
                })?;
                target = root.join(relative);
                fs_err::metadata(&actual)?
            } else {
                match fs_err::metadata(&target) {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        missing.push((path, unresolved_target));
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            match mode {
                SymlinkMode::Native => {
                    create_native_symlink(&unresolved_target, &path).map_err(anyhow::Error::from)
                }
                SymlinkMode::Copy => copy_symlink_target(&target, &path),
            }
            .with_context(|| {
                format!(
                    "failed to materialize symlink {} pointing to {}",
                    path.display(),
                    target.display()
                )
            })?;
            if metadata.is_dir() {
                directory_symlinks.insert(path, target);
            }
            materialized_any = true;
        }

        if mode == SymlinkMode::Native && materialized_any {
            // The host may resolve `alias/../file` through a different directory.
            // Give links missing on disk another pass after other links have been installed.
            deferred.extend(missing);
        } else if !missing.is_empty() {
            for (path, target) in missing {
                config.shell_warn(format_args!(
                    "skipping dangling symlink {} pointing to {}",
                    path.display(),
                    path.with_file_name(target).display()
                ))?;
            }
        } else if !materialized_any {
            let paths = deferred.iter().map(|(path, _)| path.display()).join(", ");
            bail!(
                "cannot expand cyclic symlinks. Unresolved links: {paths}\n\
                 Use --baseline-root with a checkout that preserves these symlinks."
            );
        }
        symlinks = deferred;
    }

    Ok(directory_symlinks.into_keys().collect())
}

/// Resolve the link as the host would at its final location.
fn native_link_referent(
    _root: &Path,
    path: &Path,
    target: &Path,
) -> anyhow::Result<Option<PathBuf>> {
    #[cfg(windows)]
    let referent = {
        use std::os::windows::fs::FileTypeExt as _;

        match fs_err::read_link(path) {
            Ok(previous) => {
                anyhow::ensure!(
                    previous.as_os_str() == target.as_os_str(),
                    "existing symlink {} points to {} instead of {}",
                    path.display(),
                    previous.display(),
                    target.display()
                );
                fs_err::canonicalize(path)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Opening parent.join(target) directly applies Win32 path normalization.
                // Follow a reparse point instead, prefixing the Git target with the route
                // to its parent so the temporary link stays outside the extracted source.
                let probe = _root.with_file_name(format!(
                    ".semver-checks-link-{:032x}",
                    rand::random::<u128>()
                ));
                let probe_dir = probe.parent().expect("the extracted tree has a parent");
                let from_probe = path.strip_prefix(probe_dir)?.with_file_name(target);
                gix::fs::symlink::create(&from_probe, &probe).with_context(|| {
                    format!("failed to create a probe for symlink {}", path.display())
                })?;
                let referent = fs_err::canonicalize(&probe);
                if fs_err::symlink_metadata(&probe)?
                    .file_type()
                    .is_symlink_dir()
                {
                    fs_err::remove_dir(&probe)?;
                } else {
                    fs_err::remove_file(&probe)?;
                }
                referent
            }
            Err(error) => return Err(error.into()),
        }
    };
    #[cfg(not(windows))]
    let referent = fs_err::canonicalize(path.with_file_name(target));
    match referent {
        Ok(actual) => Ok(Some(actual)),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn create_native_symlink(target: &std::path::Path, path: &std::path::Path) -> std::io::Result<()> {
    match gix::fs::symlink::create(target, path) {
        Err(error) if gix::fs::symlink::is_collision_error(&error) => {
            // Repeated or concurrent extractions of the same Git tree use the same links.
            if fs_err::read_link(path)
                .is_ok_and(|existing| existing.as_os_str() == target.as_os_str())
            {
                Ok(())
            } else {
                Err(error)
            }
        }
        result => result,
    }
}

fn copy_symlink_target(
    source: &std::path::Path,
    destination: &std::path::Path,
) -> anyhow::Result<()> {
    if fs_err::metadata(source)?.is_dir() {
        fs_err::create_dir_all(destination)?;
        for entry in fs_err::read_dir(source)? {
            let entry = entry?;
            copy_symlink_target(&entry.path(), &destination.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        write_file_if_changed(destination, &fs_err::read(source)?)
    }
}

fn write_file_if_changed(path: &std::path::Path, contents: &[u8]) -> anyhow::Result<()> {
    let existing = fs_err::read(path).ok();
    if existing.as_deref() != Some(contents) {
        atomic_write(path, |writer| {
            writer.write_all(contents)?;
            Ok(())
        })?;
    }
    Ok(())
}

// From git2 crate
#[cfg(unix)]
fn bytes2str(b: &[u8]) -> &std::ffi::OsStr {
    use std::os::unix::prelude::*;
    std::ffi::OsStr::from_bytes(b)
}

// From git2 crate
#[cfg(windows)]
fn bytes2str(b: &[u8]) -> &std::ffi::OsStr {
    use std::str;
    std::ffi::OsStr::new(str::from_utf8(b).unwrap())
}

pub(crate) struct RustdocFromRegistry {
    target_root: PathBuf,
    version: Option<semver::Version>,
    index: tame_index::SparseIndex,
    client: reqwest::blocking::Client,
}

impl core::fmt::Debug for RustdocFromRegistry {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RustdocFromRegistry")
            .field("target_root", &self.target_root)
            .field("version", &self.version)
            .field("index", &"<elided>")
            .finish()
    }
}

impl RustdocFromRegistry {
    pub fn new(target_root: &std::path::Path, _config: &mut GlobalConfig) -> anyhow::Result<Self> {
        let index_url = tame_index::IndexUrl::crates_io(
            // This is the config root, where .cargo/config.toml configuration files
            // are crawled to determine if crates.io has been source replaced
            // <https://doc.rust-lang.org/cargo/reference/source-replacement.html>
            // if not specified it defaults to the current working directory,
            // which is the same default that cargo uses, though note this can be
            // extremely confusing if one can specify the manifest path of the
            // crate from a different current working directory, though AFAICT
            // this is not how this binary works
            None,
            // If set this overrides the CARGO_HOME that is used for both finding
            // the "global" default config if not overriden during directory
            // traversal to the root, as well as where the various registry
            // indices/git sources are rooted. This is generally only useful
            // for testing
            None,
            // If set, overrides the version of the cargo binary used, this is used
            // as a fallback to determine if the version is 1.70.0+, which means
            // the default crates.io registry to use is the sparse registry, else
            // it is the old git registry
            None,
        )
        .context("failed to obtain crates.io url")?;

        if !index_url.is_sparse() {
            bail!(
                "registry index `{}` is not sparse; only sparse HTTP indexes are supported: \
                set CARGO_REGISTRIES_CRATES_IO_PROTOCOL=sparse or update cargo config",
                index_url.as_str()
            );
        }

        let index = tame_index::SparseIndex::new(tame_index::IndexLocation::new(index_url))
            .context("failed to open crates.io sparse index")?;
        let client = reqwest::blocking::Client::builder()
            .build()
            .context("failed to build HTTP client")?;

        Ok(Self {
            target_root: target_root.to_owned(),
            version: None,
            index,
            client,
        })
    }

    pub fn set_version(&mut self, version: semver::Version) {
        self.version = Some(version);
    }

    pub(crate) fn get_krate(
        &self,
        config: &mut GlobalConfig,
        crate_data: &CrateDataForRustdoc<'_>,
    ) -> Result<IndexKrate, TerminalError> {
        let lock = acquire_cargo_global_package_lock(config).into_terminal_result()?;
        let validated_name = crate_data
            .name
            .as_str()
            .try_into()
            .expect("this should be impossible");
        let krate = self.fetch_krate(validated_name, &lock)
            .with_context(|| {
                format!("failed to read index metadata for crate '{}'", crate_data.name)
            }).into_terminal_result()?
            .with_context(|| {
            anyhow::format_err!(
                "{} not found in registry (crates.io). \
        For workarounds check \
        https://github.com/obi1kenobi/cargo-semver-checks#does-the-crate-im-checking-have-to-be-published-on-cratesio",
                crate_data.name
            )
        }).into_terminal_result()?;
        drop(lock);

        Ok(krate)
    }

    fn fetch_krate(
        &self,
        name: tame_index::KrateName<'_>,
        lock: &tame_index::index::FileLock,
    ) -> anyhow::Result<Option<IndexKrate>> {
        let request = self.index.make_remote_request(name, None, lock)?;
        let response = self
            .client
            .request(request.method, request.uri)
            .headers(request.headers.into_iter().collect())
            .send()?;
        let response = tame_index::index::sparse::Response {
            status_code: response.status(),
            // We only read Cargo's cache, so we don't need to save this response's revision.
            revision: None,
            body: &response.bytes()?,
        };
        self.index
            .parse_remote_response(name, response, false, lock)?
            .map(|entry| entry.deserialize())
            .transpose()
            .map_err(Into::into)
    }

    fn get_crate_source<'a>(
        &self,
        crate_data: &CrateDataForRustdoc<'_>,
        krate: &'a IndexKrate,
    ) -> Result<CrateSource<'a>, TerminalError> {
        let base_version = if let Some(base) = &self.version {
            base.clone()
        } else {
            choose_baseline_version(
                krate,
                match &crate_data.crate_type {
                    CrateType::Current => None,
                    CrateType::Baseline {
                        highest_allowed_version,
                    } => highest_allowed_version.as_ref(),
                },
            )
            .into_terminal_result()?
        };

        let versioned_krate = krate
            .versions
            .iter()
            .find(|v| {
                semver::Version::parse(v.version.as_str()).ok().as_ref() == Some(&base_version)
            })
            .with_context(|| {
                anyhow::format_err!(
                    "crate {} version {} not found in registry",
                    crate_data.name,
                    base_version
                )
            })
            .into_terminal_result()?;

        Ok(CrateSource::Registry { versioned_krate })
    }
}

fn choose_baseline_version(
    krate: &IndexKrate,
    version_current: Option<&semver::Version>,
) -> anyhow::Result<semver::Version> {
    // Try to avoid pre-releases
    // - Breaking changes are allowed between them
    // - Most likely the user cares about the last official release
    if let Some(current) = version_current {
        let mut instances = krate
            .versions
            .iter()
            .map(|iv| (iv.version.clone(), iv.is_yanked()))
            // For unpublished changes when the user doesn't increment the version
            // post-release, allow using the current version as a baseline.
            .filter_map(|(v, yanked)| semver::Version::parse(v.as_str()).ok().map(|v| (v, yanked)))
            .filter(|(v, _)| v <= current)
            .collect::<Vec<_>>();
        instances.sort();
        instances
            .iter()
            .rev()
            .find(|(v, yanked)| v.pre.is_empty() && !yanked)
            .or_else(|| instances.last())
            .map(|(v, _)| v.clone())
            .with_context(|| {
                anyhow::format_err!(
                    "No available baseline versions for {}@{}",
                    krate.name(),
                    current
                )
            })
    } else {
        let instance = semver::Version::parse(
            krate
                .highest_normal_version()
                .unwrap_or_else(|| {
                    // If there is no normal version (not yanked and not a pre-release)
                    // choosing the latest one anyway is more reasonable than throwing an
                    // error, as there is still a chance that it is what the user expects.
                    krate.highest_version()
                })
                .version
                .as_str(),
        )?;
        Ok(instance)
    }
}

fn acquire_cargo_global_package_lock(
    config: &mut GlobalConfig,
) -> anyhow::Result<tame_index::index::FileLock> {
    let lock_options = tame_index::flock::LockOptions::cargo_package_lock(None)
        .expect("failed to create the global cargo package lock, is $CARGO_HOME set?");
    match lock_options.try_lock() {
        Ok(lock) => Ok(lock),
        Err(_) => {
            config.shell_status("Blocking", "waiting for cargo global package lock")?;
            Ok(lock_options.lock(|_| None)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use tame_index::{IndexKrate, IndexVersion};

    use super::{
        SymlinkMode, can_follow_symlinks, choose_baseline_version, expand_symlinks,
        extract_revision_tree, extract_tree, resolve_symlink_target,
    };
    use crate::GlobalConfig;

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "cargo-semver-checks-{name}-{}-{:032x}",
                std::process::id(),
                rand::random::<u128>(),
            ));
            fs_err::create_dir(&path).expect("failed to create test temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }

        fn symlink_modes(&self) -> impl Iterator<Item = SymlinkMode> {
            let supports_links = can_follow_symlinks(self.path())
                .expect("failed to clean up the test directory's symlink probe");
            std::iter::once(SymlinkMode::Copy).chain(supports_links.then_some(SymlinkMode::Native))
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs_err::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn extract_revision_tree_handles_recursive_directory_links() -> anyhow::Result<()> {
        use gix::objs::tree::EntryKind;

        let temp_dir = TestDir::new("recursive-directory-links");
        let repo = gix::init_bare(temp_dir.path().join("repo"))?;
        let mut tree = repo.empty_tree().edit()?;
        let manifest = r#"[package]
name = "recursive-links"
version = "0.1.0"

[lib]
path = "flag"
"#;
        let flag = "pub struct Flag;";
        tree.upsert(
            "layout/assets/Cargo.toml",
            EntryKind::Blob,
            repo.write_blob(manifest)?,
        )?;
        tree.upsert(
            "layout/assets/flag",
            EntryKind::Blob,
            repo.write_blob(flag)?,
        )?;

        let target = temp_dir.path();
        let plain = tree.write()?;
        let (extracted, _) = extract_revision_tree(plain, target, &mut GlobalConfig::new())?;
        assert_eq!(extracted, target.join(plain.to_string()));
        assert_eq!(
            fs_err::read_to_string(extracted.join("layout/assets/flag"))?,
            flag
        );

        tree.upsert(
            "layout/assets/again",
            EntryKind::Link,
            repo.write_blob(".")?,
        )?;
        tree.upsert("layout/public", EntryKind::Link, repo.write_blob("assets")?)?;
        let recursive = tree.write()?;
        if !can_follow_symlinks(target)? {
            // A false negative from the probe would skip the native-mode assertions.
            // Check whether we can open the known fixture file through a directory link.
            let reference = target.join("reference");
            if gix::fs::symlink::create(Path::new(&plain.to_string()), &reference).is_ok() {
                let can_open = fs_err::File::open(reference.join("layout/assets/flag")).is_ok();
                gix::fs::symlink::remove(&reference)?;
                assert!(!can_open, "the probe missed a usable directory symlink");
            }

            let error = extract_revision_tree(recursive, target, &mut GlobalConfig::new())
                .expect_err("a recursive directory cannot be copied");
            assert!(error.to_string().contains("cannot expand cyclic symlinks"));
            return Ok(());
        }

        let native_dir = target.join("native").join(recursive.to_string());
        for _ in 0..2 {
            let (extracted, aliases) =
                extract_revision_tree(recursive, target, &mut GlobalConfig::new())?;
            assert_eq!(extracted, native_dir);
            assert!(fs_err::symlink_metadata(extracted.join("layout/public"))?.is_symlink());
            assert_eq!(
                fs_err::read_to_string(extracted.join("layout/public/again/flag"))?,
                flag
            );
            let project = super::RustdocFromProjectRoot::new(&extracted, target, aliases)?;
            assert!(project.manifests.contains_key("recursive-links"));
            assert!(project.duplicate_packages.is_empty());
        }

        let public = native_dir.join("layout/public");
        gix::fs::symlink::remove(&public)?;
        gix::fs::symlink::create(Path::new("."), &public)?;
        let error = extract_revision_tree(recursive, target, &mut GlobalConfig::new())
            .expect_err("an existing link to another target cannot satisfy this Git entry");
        assert!(
            error
                .to_string()
                .contains(public.to_string_lossy().as_ref())
        );
        Ok(())
    }

    #[test]
    fn extract_tree_materializes_directory_symlinks() -> anyhow::Result<()> {
        use gix::objs::{
            Tree,
            tree::{Entry, EntryKind},
        };

        let temp_dir = TestDir::new("extract-unrelated-directory-symlink");
        let repo = gix::init_bare(temp_dir.path().join("repo"))?;
        let manifest = r#"[package]
name = "unrelated-symlink"
version = "0.1.0"
edition = "2024"

[lib]
path = "lib.rs"
"#;
        let link_name = "docs";
        let source = format!(
            r#"pub const ARTIFACT: &[u8] = include_bytes!("{link_name}/data/artifact.bin");"#
        );
        let directory_name = "documentation";
        let contents = b"\x00\x80\xffartifact\n";
        let data = repo.write_object(&Tree {
            entries: vec![Entry {
                mode: EntryKind::Blob.into(),
                filename: "artifact.bin".into(),
                oid: repo.write_blob(contents)?.detach(),
            }],
        })?;

        let documentation = repo.write_object(&Tree {
            entries: [
                ("data", EntryKind::Tree, data),
                (
                    "linked.bin",
                    EntryKind::Link,
                    repo.write_blob("data/artifact.bin")?,
                ),
            ]
            .into_iter()
            .map(|(filename, kind, id)| Entry {
                mode: kind.into(),
                filename: filename.into(),
                oid: id.detach(),
            })
            .collect(),
        })?;

        // Store the link directly in Git so this also works without OS symlink privileges.
        let tree = repo.write_object(&Tree {
            entries: [
                ("Cargo.toml", EntryKind::Blob, repo.write_blob(manifest)?),
                (
                    "artifact",
                    EntryKind::Link,
                    repo.write_blob(format!("{link_name}/data/artifact.bin"))?,
                ),
                (link_name, EntryKind::Link, repo.write_blob(directory_name)?),
                (directory_name, EntryKind::Tree, documentation),
                ("lib.rs", EntryKind::Blob, repo.write_blob(&source)?),
            ]
            .into_iter()
            .map(|(filename, kind, id)| Entry {
                mode: kind.into(),
                filename: filename.into(),
                oid: id.detach(),
            })
            .collect(),
        })?;
        let extracted = temp_dir.path().join("extracted");
        fs_err::create_dir(&extracted)?;

        extract_tree(
            tree,
            &extracted,
            SymlinkMode::Copy,
            &mut GlobalConfig::new(),
        )?;

        assert_eq!(
            fs_err::read_to_string(extracted.join("Cargo.toml"))?,
            manifest
        );
        assert_eq!(fs_err::read_to_string(extracted.join("lib.rs"))?, source);
        assert_eq!(
            fs_err::read(extracted.join(link_name).join("data/artifact.bin"))?,
            contents
        );
        assert_eq!(
            fs_err::read(extracted.join(link_name).join("linked.bin"))?,
            contents
        );
        assert_eq!(fs_err::read(extracted.join("artifact"))?, contents);
        assert!(fs_err::symlink_metadata(extracted.join(link_name))?.is_dir());
        Ok(())
    }

    #[test]
    fn extract_tree_preserves_directory_aliases_in_native_link_targets() -> anyhow::Result<()> {
        use gix::objs::{
            Tree,
            tree::{Entry, EntryKind},
        };

        let temp_dir = TestDir::new("symlink-parent-components");
        let repo = gix::init_bare(temp_dir.path().join("repo"))?;
        let root_source = "pub struct AtRoot;\n";
        let nested_source = "pub struct Nested;\n";
        let keep = "keep this directory in Git\n";
        let subdir = repo.write_object(&Tree {
            entries: vec![Entry {
                mode: EntryKind::Blob.into(),
                filename: "keep".into(),
                oid: repo.write_blob(keep)?.detach(),
            }],
        })?;
        let nested = repo.write_object(&Tree {
            entries: [
                ("api.rs", EntryKind::Blob, repo.write_blob(nested_source)?),
                ("subdir", EntryKind::Tree, subdir),
            ]
            .into_iter()
            .map(|(filename, kind, id)| Entry {
                mode: kind.into(),
                filename: filename.into(),
                oid: id.detach(),
            })
            .collect(),
        })?;
        let tree = repo.write_object(&Tree {
            entries: [
                // A host that resolves `unrelated_alias/../api.rs` to the root file
                // can reach the directory alias before this link chain is complete.
                ("api.rs", EntryKind::Link, repo.write_blob("release.rs")?),
                ("nested", EntryKind::Tree, nested),
                (
                    "ordinary",
                    EntryKind::Link,
                    repo.write_blob("unrelated_alias/keep")?,
                ),
                (
                    "picked.rs",
                    EntryKind::Link,
                    repo.write_blob("unrelated_alias/../api.rs")?,
                ),
                (
                    "release.rs",
                    EntryKind::Link,
                    repo.write_blob("version.rs")?,
                ),
                ("source.rs", EntryKind::Blob, repo.write_blob(root_source)?),
                (
                    "unrelated_alias",
                    EntryKind::Link,
                    repo.write_blob("nested/subdir")?,
                ),
                ("version.rs", EntryKind::Link, repo.write_blob("source.rs")?),
            ]
            .into_iter()
            .map(|(filename, kind, id)| Entry {
                mode: kind.into(),
                filename: filename.into(),
                oid: id.detach(),
            })
            .collect(),
        })?;
        for mode in temp_dir.symlink_modes() {
            let extracted = temp_dir.path().join(format!("{mode:?}"));
            fs_err::create_dir(&extracted)?;
            extract_tree(tree, &extracted, mode, &mut GlobalConfig::new())?;

            assert_eq!(
                fs_err::read_to_string(extracted.join("unrelated_alias/keep"))?,
                keep
            );
            assert_eq!(fs_err::read_to_string(extracted.join("ordinary"))?, keep);
            let picked = fs_err::read_to_string(extracted.join("picked.rs"))?;
            if mode == SymlinkMode::Copy {
                assert_eq!(picked, nested_source);
            } else {
                let alias = Path::new("unrelated_alias");
                let picked_target = alias.join("..").join("api.rs");
                assert_eq!(
                    fs_err::read_link(extracted.join("picked.rs"))?.as_os_str(),
                    picked_target.as_os_str()
                );
                assert_eq!(
                    fs_err::read_link(extracted.join("ordinary"))?.as_os_str(),
                    alias.join("keep").as_os_str()
                );

                // Check the prediction for a fresh link against the file the host
                // actually opens through the installed link in the same directory.
                let fresh = extracted.join("fresh.rs");
                assert_eq!(
                    super::native_link_referent(&extracted, &fresh, &picked_target)?,
                    Some(fs_err::canonicalize(extracted.join("picked.rs"))?)
                );
            }
            assert_eq!(
                fs_err::read_to_string(extracted.join("api.rs"))?,
                root_source
            );
        }
        Ok(())
    }

    #[test]
    fn extract_tree_allows_unrelated_dangling_symlink() -> anyhow::Result<()> {
        use gix::objs::{
            Tree,
            tree::{Entry, EntryKind},
        };

        let temp_dir = TestDir::new("extract-unrelated-dangling-symlink");
        let repo = gix::init_bare(temp_dir.path().join("repo"))?;
        let manifest = r#"[package]
name = "unrelated-symlink"
version = "0.1.0"
edition = "2024"

[lib]
path = "lib.rs"
"#;
        let source = "pub struct Example;\n";
        let dangling_link = "docs";

        // Store the link directly in Git so this also works without OS symlink privileges.
        let tree = repo.write_object(&Tree {
            entries: [
                ("Cargo.toml", EntryKind::Blob, repo.write_blob(manifest)?),
                (
                    dangling_link,
                    EntryKind::Link,
                    repo.write_blob("missing-documentation")?,
                ),
                (
                    "docs-alias",
                    EntryKind::Link,
                    repo.write_blob(dangling_link)?,
                ),
                ("lib.rs", EntryKind::Blob, repo.write_blob(source)?),
                (
                    "missing-component",
                    EntryKind::Link,
                    repo.write_blob("missing/../lib.rs")?,
                ),
                (
                    "non-directory-component",
                    EntryKind::Link,
                    repo.write_blob("Cargo.toml/../lib.rs")?,
                ),
            ]
            .into_iter()
            .map(|(filename, kind, id)| Entry {
                mode: kind.into(),
                filename: filename.into(),
                oid: id.detach(),
            })
            .collect(),
        })?;
        let warning_path = temp_dir.path().join("warnings.txt");
        for mode in temp_dir.symlink_modes() {
            let extracted = temp_dir.path().join(format!("{mode:?}"));
            fs_err::create_dir(&extracted)?;
            let mut config = GlobalConfig::new();
            config.set_log_level(Some(log::Level::Info));
            config.set_stderr(Box::new(fs_err::File::create(&warning_path)?));
            config.set_err_color_choice(false);
            extract_tree(tree, &extracted, mode, &mut config)?;
            drop(config);

            let warnings = fs_err::read_to_string(&warning_path)?;
            assert!(warnings.contains("skipping dangling symlink"));
            assert!(warnings.contains("missing-documentation"));
            assert!(warnings.contains("docs-alias"));

            if cfg!(unix) && mode == SymlinkMode::Native {
                for (link, target) in [
                    ("missing-component", "missing/../lib.rs"),
                    ("non-directory-component", "Cargo.toml/../lib.rs"),
                ] {
                    let path = extracted.join(link);
                    assert!(warnings.contains(&format!(
                        "skipping dangling symlink {} pointing to {}",
                        path.display(),
                        extracted.join(target).display()
                    )));
                    assert_eq!(
                        fs_err::symlink_metadata(path)
                            .expect_err("dangling link was skipped")
                            .kind(),
                        std::io::ErrorKind::NotFound
                    );
                }
            }
            assert_eq!(
                fs_err::read_to_string(extracted.join("Cargo.toml"))?,
                manifest
            );
            assert_eq!(fs_err::read_to_string(extracted.join("lib.rs"))?, source);
        }
        Ok(())
    }

    #[test]
    fn directory_symlinks_do_not_duplicate_package_manifests() -> anyhow::Result<()> {
        use gix::objs::{
            Tree,
            tree::{Entry, EntryKind},
        };

        let temp_dir = TestDir::new("directory-symlink-manifests");
        let repo = gix::init_bare(temp_dir.path().join("repo"))?;
        let manifest = r#"[package]
name = "directory-alias"
version = "0.1.0"
edition = "2024"

[lib]
path = "lib.rs"
"#;
        let original_name = "original";
        let alias_name = "alias";
        let original = repo.write_object(&Tree {
            entries: [("Cargo.toml", manifest), ("lib.rs", "pub struct Example;")]
                .into_iter()
                .map(|(filename, contents)| {
                    Ok(Entry {
                        mode: EntryKind::Blob.into(),
                        filename: filename.into(),
                        oid: repo.write_blob(contents)?.detach(),
                    })
                })
                .collect::<anyhow::Result<_>>()?,
        })?;
        let tree = repo.write_object(&Tree {
            entries: [
                (alias_name, EntryKind::Link, repo.write_blob(original_name)?),
                (original_name, EntryKind::Tree, original),
            ]
            .into_iter()
            .map(|(filename, kind, id)| Entry {
                mode: kind.into(),
                filename: filename.into(),
                oid: id.detach(),
            })
            .collect(),
        })?;
        let extracted = temp_dir.path().join("extracted");
        fs_err::create_dir(&extracted)?;
        let aliases = extract_tree(
            tree,
            &extracted,
            SymlinkMode::Copy,
            &mut GlobalConfig::new(),
        )?;

        assert_eq!(
            fs_err::read_to_string(extracted.join(alias_name).join("Cargo.toml"))?,
            manifest
        );
        let project = super::RustdocFromProjectRoot::new(&extracted, temp_dir.path(), aliases)?;
        assert!(project.manifests.contains_key("directory-alias"));
        assert!(project.duplicate_packages.is_empty());
        Ok(())
    }

    #[test]
    fn symlinks_are_expanded_as_regular_files() -> anyhow::Result<()> {
        let temp_dir = TestDir::new("expand-symlinks");
        let foo = temp_dir.path().join("foo.rs");
        let bar = temp_dir.path().join("bar.rs");
        let baz = temp_dir.path().join("baz.rs");
        fs_err::write(&foo, "pub struct Foo;\n")?;

        expand_symlinks(
            temp_dir.path(),
            vec![
                (baz.clone(), PathBuf::from("bar.rs")),
                (bar.clone(), PathBuf::from("foo.rs")),
            ],
            SymlinkMode::Copy,
            &mut GlobalConfig::new(),
        )?;

        for path in [&bar, &baz] {
            assert_eq!(fs_err::read(path)?, fs_err::read(&foo)?);
            assert!(fs_err::symlink_metadata(path)?.is_file());
        }
        Ok(())
    }

    #[test]
    fn cyclic_symlinks_are_rejected() {
        let temp_dir = TestDir::new("reject-cyclic-symlinks");
        for mode in temp_dir.symlink_modes() {
            let first = temp_dir.path().join("first");
            let second = temp_dir.path().join("second");
            let error = expand_symlinks(
                temp_dir.path(),
                vec![
                    (first, PathBuf::from("second")),
                    (second, PathBuf::from("first")),
                ],
                mode,
                &mut GlobalConfig::new(),
            )
            .expect_err("cyclic symlinks should be rejected");
            assert!(error.to_string().contains("cannot expand cyclic symlinks"));
        }
    }

    #[test]
    fn recursive_directory_symlinks_cannot_be_copied() {
        let temp_dir = TestDir::new("reject-recursive-directory-symlink");
        let root = temp_dir.path().to_owned();
        let error = expand_symlinks(
            &root,
            vec![(root.join("recursive"), PathBuf::from("."))],
            SymlinkMode::Copy,
            &mut GlobalConfig::new(),
        )
        .expect_err("recursive directory symlinks should be rejected");
        assert!(error.to_string().contains("cannot expand cyclic symlinks"));
    }

    // Guard against materializing files from paths outside the extracted tree.
    #[test]
    fn absolute_symlink_targets_are_rejected() {
        let temp_dir = TestDir::new("reject-absolute-symlink-target");
        let bar = temp_dir.path().join("bar.rs");
        let absolute_target = temp_dir
            .path()
            .join("outside.rs")
            .to_string_lossy()
            .into_owned();

        let error = resolve_symlink_target(
            temp_dir.path(),
            &bar,
            Path::new(&absolute_target),
            &Default::default(),
            &Default::default(),
        )
        .expect_err("absolute symlink targets should be rejected");

        assert!(
            error
                .to_string()
                .contains("cannot expand absolute symlink target")
        );
    }

    #[test]
    fn symlink_targets_outside_the_extracted_tree_are_rejected() {
        let temp_dir = TestDir::new("reject-parent-symlink-target");
        let bar = temp_dir.path().join("nested").join("bar.rs");

        let error = resolve_symlink_target(
            temp_dir.path(),
            &bar,
            Path::new("../../outside.rs"),
            &Default::default(),
            &Default::default(),
        )
        .expect_err("symlink targets outside the extracted tree should be rejected");

        assert!(
            error
                .to_string()
                .contains("symlink target points outside the extracted tree")
        );
    }

    #[test]
    fn directory_symlink_parent_components_cannot_escape_the_tree() -> anyhow::Result<()> {
        let temp_dir = TestDir::new("reject-escape-through-directory-symlink");
        fs_err::write(temp_dir.path().join("outside.rs"), "pub struct Outside;\n")?;
        for mode in temp_dir.symlink_modes() {
            let root = temp_dir.path().join(format!("{mode:?}"));
            fs_err::create_dir_all(root.join("nested"))?;
            fs_err::create_dir(root.join("target"))?;
            fs_err::write(root.join("outside.rs"), "pub struct Inside;\n")?;
            let alias = root.join("nested/alias");

            // Following the alias shortens the path: two `..` components escape the tree,
            // although collapsing them lexically would select the file inside the tree.
            let error = expand_symlinks(
                &root,
                vec![
                    (
                        root.join("picked.rs"),
                        PathBuf::from("nested/alias/../../outside.rs"),
                    ),
                    (alias.clone(), PathBuf::from("../target")),
                ],
                mode,
                &mut GlobalConfig::new(),
            )
            .expect_err("parent components after a directory alias must not escape the tree");

            assert!(fs_err::metadata(&alias)?.is_dir());
            assert_eq!(
                fs_err::symlink_metadata(alias)?.is_symlink(),
                mode == SymlinkMode::Native
            );
            assert!(
                error
                    .to_string()
                    .contains("symlink target points outside the extracted tree")
            );
        }
        Ok(())
    }

    fn new_mock_version(version: semver::Version, yanked: bool) -> IndexVersion {
        let mut iv = IndexVersion::fake("test-crate", version.to_string());
        iv.yanked = yanked;
        iv
    }

    fn assert_correctly_picks_baseline_version(
        versions: Vec<(&str, bool)>,
        current_version_name: Option<&str>,
        expected: &str,
    ) {
        let krate = IndexKrate {
            versions: versions
                .into_iter()
                .map(|(version, yanked)| new_mock_version(version.parse().unwrap(), yanked))
                .collect(),
        };
        let current_version = current_version_name.map(|version_name| {
            semver::Version::parse(version_name)
                .expect("current_version_name used in assertion should encode a valid version")
        });
        let chosen_baseline = choose_baseline_version(&krate, current_version.as_ref())
            .expect("choose_baseline_version should not return any error in the test case");
        assert_eq!(chosen_baseline, expected.parse().unwrap());
    }

    #[test]
    fn baseline_choosing_logic_skips_yanked() {
        assert_correctly_picks_baseline_version(
            vec![("1.2.0", false), ("1.2.1", true)],
            Some("1.2.2"),
            "1.2.0",
        );
    }

    #[test]
    fn baseline_choosing_logic_skips_greater_than_current() {
        assert_correctly_picks_baseline_version(
            vec![("1.2.0", false), ("1.2.1", false)],
            Some("1.2.0"),
            "1.2.0",
        );
    }

    #[test]
    fn baseline_choosing_logic_skips_pre_releases() {
        assert_correctly_picks_baseline_version(
            vec![("1.2.0", false), ("1.2.1-rc1", false)],
            Some("1.2.1-rc2"),
            "1.2.0",
        );
    }

    #[test]
    fn baseline_choosing_logic_without_current_picks_latest_normal() {
        assert_correctly_picks_baseline_version(
            vec![("1.2.0", false), ("1.2.1-rc1", false), ("1.3.1", true)],
            None,
            "1.2.0",
        );
    }

    #[test]
    fn baseline_choosing_logic_picks_pre_release_if_there_is_no_normal() {
        assert_correctly_picks_baseline_version(
            vec![("1.2.0", true), ("1.2.1-rc1", false)],
            Some("1.2.1"),
            "1.2.1-rc1",
        );
    }

    #[test]
    fn baseline_choosing_logic_picks_yanked_if_there_is_no_normal() {
        assert_correctly_picks_baseline_version(
            vec![("1.2.1-rc1", false), ("1.2.1", true)],
            Some("1.2.1"),
            "1.2.1",
        );
    }
}
