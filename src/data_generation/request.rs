use std::{
    borrow::Cow,
    collections::BTreeSet,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use anyhow::Context;
use sha2::Digest as _;
use trustfall_rustdoc::{LoadingError, VersionedStorage};

use crate::manifest::Manifest;
use crate::util::{atomic_write, slugify};

use super::error::{IntoTerminalResult, TerminalError};
use super::generate::{GenerationSettings, RustdocBuildEnvironment};
use super::progress::{CrateInfo, ProgressCallbacks};

#[derive(Debug, Clone)]
pub(crate) struct RegistryRequest<'a> {
    index_entry: &'a tame_index::IndexVersion,
}

#[derive(Debug, Clone)]
pub(crate) struct ProjectRequest<'a> {
    pub(super) manifest: &'a Manifest,
}

#[derive(Debug, Clone)]
pub(crate) enum RequestKind<'a> {
    Registry(RegistryRequest<'a>),
    LocalProject(ProjectRequest<'a>),
}

impl RequestKind<'_> {
    pub(super) fn name(&self) -> anyhow::Result<&str> {
        Ok(match self {
            Self::Registry(RegistryRequest { index_entry }) => &index_entry.name,
            Self::LocalProject(ProjectRequest { manifest }) => {
                crate::manifest::get_package_name(manifest)?
            }
        })
    }

    pub(super) fn version(&self) -> anyhow::Result<Cow<'_, str>> {
        Ok(match self {
            Self::Registry(RegistryRequest { index_entry }) => {
                Cow::Borrowed(index_entry.version.as_str())
            }
            Self::LocalProject(ProjectRequest { manifest }) => {
                Cow::Owned(crate::manifest::get_package_version(manifest)?)
            }
        })
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) enum CacheSettings<T> {
    /// No caching at all.
    None,

    /// A read-only cache. We do *not* populate it on cache miss.
    ReadOnly(T),

    /// A read-write cache, populated on cache miss.
    ReadWrite(T),

    /// A cache that will ignore present data (because maybe it's invalid or stale!),
    /// but will write newly generated items, overwriting anything present at that path.
    WriteOnly(T),
}

impl CacheSettings<()> {
    pub(crate) fn with_path<'a>(&self, path: &'a Path) -> CacheSettings<&'a Path> {
        match self {
            CacheSettings::None => CacheSettings::None,
            CacheSettings::ReadOnly(_) => CacheSettings::ReadOnly(path),
            CacheSettings::ReadWrite(_) => CacheSettings::ReadWrite(path),
            CacheSettings::WriteOnly(_) => CacheSettings::WriteOnly(path),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CacheUse<'a> {
    /// Invariant: always `None` if the cache settings are [`CacheSettings::None`],
    /// and always `Some` otherwise.
    json_cache_location: Option<PathBuf>,

    /// Invariant: always `None` if the cache settings are [`CacheSettings::None`],
    /// and always `Some` otherwise.
    metadata_cache_location: Option<PathBuf>,

    settings: CacheSettings<&'a Path>,
}

#[derive(Debug, Clone)]
struct CacheEntry<'a> {
    json: &'a Path,
    metadata: &'a Path,
}

impl<'a> CacheUse<'a> {
    fn new(
        request: &CrateDataRequest<'a>,
        build_environment: &RustdocBuildEnvironment,
        settings: CacheSettings<&'a Path>,
    ) -> anyhow::Result<Self> {
        // We can only cache registry crates. For local crates, we have no idea of the state
        // of the local filesystem: it can point to an arbitrary git commit, have dirty repo state,
        // or might not be part of a git repository at all. We cannot guarantee consistency,
        // so we don't offer caching.
        let settings = if matches!(request.kind, RequestKind::LocalProject(..)) {
            CacheSettings::None
        } else {
            settings
        };

        let key = request.artifact_slug(build_environment)?;

        let (json_cache_location, metadata_cache_location) = {
            match settings {
                CacheSettings::None => (None, None),
                CacheSettings::ReadOnly(path)
                | CacheSettings::ReadWrite(path)
                | CacheSettings::WriteOnly(path) => (
                    Some(path.join(format!("{key}.json"))),
                    Some(path.join(format!("{key}.metadata.json"))),
                ),
            }
        };

        Ok(Self {
            json_cache_location,
            metadata_cache_location,
            settings,
        })
    }

    fn read(&self) -> anyhow::Result<Option<CacheEntry<'_>>> {
        match self.settings {
            CacheSettings::ReadWrite(..) | CacheSettings::ReadOnly(..) => {
                let json_path = self
                    .json_cache_location
                    .as_ref()
                    .expect("invariant violation: no cache path for readable cache");
                let metadata_path = self
                    .metadata_cache_location
                    .as_ref()
                    .expect("invariant violation: no metadata path for readable cache");

                if json_path.exists() && metadata_path.exists() {
                    return Ok(Some(CacheEntry {
                        json: json_path,
                        metadata: metadata_path,
                    }));
                }
            }
            CacheSettings::WriteOnly(..) | CacheSettings::None => {}
        }

        Ok(None)
    }

    /// If the cache policy allows writing to the cache, attempt to cache a path.
    ///
    /// If the cache policy does not allow writing, this returns `Ok(..)`.
    /// Errors are genuine failures to write to the cache, such as I/O errors.
    fn populate(
        &self,
        rustdoc_json: &Path,
        metadata: &cargo_metadata::Metadata,
    ) -> anyhow::Result<bool> {
        match self.settings {
            CacheSettings::ReadWrite(path) | CacheSettings::WriteOnly(path) => {
                let json_path = self
                    .json_cache_location
                    .as_ref()
                    .expect("invariant violation: no cache path for readable cache");
                let metadata_path = self
                    .metadata_cache_location
                    .as_ref()
                    .expect("invariant violation: no metadata path for readable cache");

                fs_err::create_dir_all(path)?;
                // Do not use `fs_err::copy` or `std::fs::copy` here. Those APIs open the
                // destination path themselves and stream bytes into it directly, so another process
                // can observe a partially copied cache file if it reads while the copy is in
                // progress or if the copy fails partway through. Routing the copy through
                // `atomic_write` publishes only a completed temp-file copy.
                atomic_write(json_path, |writer| {
                    let mut rustdoc_json_file = fs_err::File::open(rustdoc_json)?;
                    std::io::copy(&mut rustdoc_json_file, writer).with_context(|| {
                        format!(
                            "failed to copy rustdoc JSON cache file from {} to {}",
                            rustdoc_json.display(),
                            json_path.display()
                        )
                    })?;
                    Ok(())
                })?;
                atomic_write(metadata_path, |writer| {
                    serde_json::to_writer(writer, metadata)?;
                    Ok(())
                })?;
                Ok(true)
            }
            CacheSettings::None | CacheSettings::ReadOnly(..) => Ok(false),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CrateDataRequest<'a> {
    pub(crate) kind: RequestKind<'a>,

    // N.B.: `--no-default-features --feature default` is not the same as using default features,
    //       since it will fail if the crate has no "default" feature definition.
    pub(super) default_features: bool,

    pub(super) extra_features: BTreeSet<Cow<'a, str>>,
    pub(super) build_target: Option<&'a str>,

    /// Purely for progress reporting purposes. Does not change behavior.
    pub(super) is_baseline: bool,
}

impl<'a> CrateDataRequest<'a> {
    pub(crate) fn from_index(
        index_entry: &'a tame_index::IndexVersion,
        default_features: bool,
        extra_features: BTreeSet<Cow<'a, str>>,
        build_target: Option<&'a str>,
        is_baseline: bool,
    ) -> Self {
        Self {
            kind: RequestKind::Registry(RegistryRequest { index_entry }),
            default_features,
            extra_features,
            build_target,
            is_baseline,
        }
    }

    pub(crate) fn from_local_project(
        manifest: &'a Manifest,
        default_features: bool,
        extra_features: BTreeSet<Cow<'a, str>>,
        build_target: Option<&'a str>,
        is_baseline: bool,
    ) -> Self {
        Self {
            kind: RequestKind::LocalProject(ProjectRequest { manifest }),
            default_features,
            extra_features,
            build_target,
            is_baseline,
        }
    }

    pub(crate) fn package_name(&self) -> anyhow::Result<&str> {
        self.kind.name()
    }

    pub(crate) fn exact_version(&self) -> anyhow::Result<String> {
        Ok(format!("={}", self.kind.version()?.as_ref()))
    }

    pub(crate) fn local_project_dir(&self) -> anyhow::Result<Option<PathBuf>> {
        match &self.kind {
            RequestKind::Registry(..) => Ok(None),
            RequestKind::LocalProject(ProjectRequest { manifest }) => Ok(Some(
                crate::manifest::get_project_dir_from_manifest_path(&manifest.path)?,
            )),
        }
    }

    pub(crate) fn default_features_enabled(&self) -> bool {
        self.default_features
    }

    pub(crate) fn extra_features(&self) -> impl Iterator<Item = &str> + '_ {
        self.extra_features.iter().map(Cow::as_ref)
    }

    pub(crate) fn build_target(&self) -> Option<&str> {
        self.build_target
    }

    /// Best-effort Rust import name for this crate as it would appear in
    /// downstream code. This is intentionally not always the same as the Cargo
    /// package name: local projects may customize their library target name,
    /// while registry packages with dashes are imported with underscores.
    pub(crate) fn fallback_import_name(&self) -> anyhow::Result<String> {
        match &self.kind {
            RequestKind::Registry(..) => Ok(self.package_name()?.replace('-', "_")),
            RequestKind::LocalProject(ProjectRequest { manifest }) => {
                crate::manifest::get_library_target_name(manifest)
            }
        }
    }

    /// Load the Cargo metadata and locate or generate the rustdoc JSON without parsing it.
    ///
    /// `target_root` is the directory where we'll perform any necessary code generation
    /// to load the data. The specific operations performed there are not public API.
    ///
    /// `cache_settings` controls cache reads and writes for registry crates.
    /// Local projects bypass the rustdoc cache.
    ///
    /// This method reads cached Cargo metadata before the load task opens
    /// the corresponding rustdoc JSON. Before forcing an update with
    /// [`CacheSettings::WriteOnly`], the caller must wait for any other loads to finish
    /// reading the same entry. Otherwise, another load could pair new JSON
    /// with old metadata.
    pub(crate) fn prepare(
        &self,
        target_root: &Path,
        cache_settings: CacheSettings<&Path>,
        generation_settings: GenerationSettings,
        callbacks: &mut dyn ProgressCallbacks,
    ) -> Result<PreparedRustdoc<'_>, TerminalError> {
        let version = self
            .kind
            .version()
            .context("failed to get crate version")
            .into_terminal_result()?;
        let krate = CrateInfo {
            name: self
                .kind
                .name()
                .context("failed to get crate name")
                .into_terminal_result()?,
            version,
            is_baseline: self.is_baseline,
        };

        // We treat failures to even set up a cache to use as fatal,
        // since they almost always indicate a serious bug in our mental model.
        // An example of a failure here would be "crates don't always have a name, actually"
        // which is something we want to know about ASAP.
        let build_environment =
            RustdocBuildEnvironment::from_env_and_config_for_target(self.build_target())
                .into_terminal_result()?;
        let cache =
            CacheUse::new(self, &build_environment, cache_settings).into_terminal_result()?;

        // Can we satisfy the request from cache?
        match cache.read() {
            // Cache hit!
            Ok(Some(entry)) => {
                callbacks.rustdoc_cache_hit(&krate);
                match fs_err::read_to_string(entry.metadata) {
                    Ok(text) => match serde_json::from_str(&text) {
                        Ok(metadata) => {
                            return Ok(PreparedRustdoc {
                                json_path: Cow::Owned(entry.json.to_owned()),
                                metadata: Some(metadata),
                                origin: Origin::CacheHit(krate),
                            });
                        }
                        Err(e) => {
                            callbacks.non_fatal_error(
                                &krate,
                                anyhow::anyhow!(e).context("failed to parse cached metadata"),
                            );
                        }
                    },
                    Err(e) => callbacks.non_fatal_error(
                        &krate,
                        anyhow::anyhow!(e).context("failed to read cached metadata file"),
                    ),
                }
            }

            // Cache miss. Move on.
            Ok(None) => {}

            // Error in the cache lookup. Record it, then move on as if cache miss.
            Err(e) => {
                callbacks.non_fatal_error(
                    &krate,
                    e.context("failed to perform cache lookup, continuing as if cache miss"),
                );
            }
        }

        // Generate the data we need.
        let build_dir = target_root.join(
            self.build_path_slug(&build_environment)
                .into_terminal_result()?,
        );
        let doc = super::generate::generate_rustdoc(
            self,
            &krate,
            &build_dir,
            generation_settings,
            &build_environment,
            callbacks,
        )?;

        // Check if we need to populate the cache.
        // If the cache doesn't need to be populated, this returns `Ok(false)`.
        // Errors are genuine failures to populate the cache, such as I/O problems.
        let placeholder_to_remove = match cache.populate(&doc.json, &doc.metadata) {
            // Populated the cache.
            Ok(true) => {
                callbacks.rustdoc_cache_populated(&krate);
                Some(build_dir)
            }

            // Did not populate the cache.
            Ok(false) => None,

            // Encountered an error while attempting to populate the cache.
            Err(e) => {
                callbacks.non_fatal_error(&krate, e.context("failed to populate rustdoc cache"));
                None
            }
        };

        Ok(PreparedRustdoc {
            json_path: Cow::Owned(doc.json),
            metadata: Some(doc.metadata),
            origin: Origin::Generated {
                krate,
                output_dir: doc.output_dir,
                placeholder_to_remove,
            },
        })
    }

    /// A path-safe unique identifier for the placeholder build directory.
    fn build_path_slug(
        &self,
        build_environment: &RustdocBuildEnvironment,
    ) -> anyhow::Result<String> {
        Ok(format!(
            "{}-{}",
            match &self.kind {
                RequestKind::Registry { .. } => "registry",
                RequestKind::LocalProject { .. } => "local",
            },
            self.artifact_slug(build_environment)?,
        ))
    }

    /// A path-safe key for registry cache entries and placeholder directories.
    /// The key omits local source paths and contents, so two builds with
    /// the same key can produce different rustdoc JSON.
    fn artifact_slug(&self, build_environment: &RustdocBuildEnvironment) -> anyhow::Result<String> {
        Ok(format!(
            "{}-{}-{}-{}",
            slugify(self.kind.name()?),
            slugify(self.kind.version()?.as_ref()),
            slugify(&build_environment.target_triple),
            self.artifact_fingerprint(build_environment)?,
        ))
    }

    fn artifact_fingerprint(
        &self,
        build_environment: &RustdocBuildEnvironment,
    ) -> anyhow::Result<String> {
        // Bump this when the fields or semantics hashed into rustdoc artifact identity change, so
        // old cache entries and placeholder build directories cannot collide with the new
        // interpretation.
        const RUSTDOC_ARTIFACT_FINGERPRINT_SCHEMA: &str = "rustdoc-artifact-v1";

        let mut hasher = sha2::Sha256::new();
        update_artifact_hash(&mut hasher, "schema", RUSTDOC_ARTIFACT_FINGERPRINT_SCHEMA);
        update_artifact_hash(
            &mut hasher,
            "source",
            match &self.kind {
                RequestKind::Registry { .. } => "registry",
                RequestKind::LocalProject { .. } => "local",
            },
        );
        update_artifact_hash(&mut hasher, "name", self.kind.name()?);
        update_artifact_hash(&mut hasher, "version", self.kind.version()?.as_ref());
        update_artifact_hash(
            &mut hasher,
            "default_features",
            if self.default_features {
                "true"
            } else {
                "false"
            },
        );
        for feature in &self.extra_features {
            update_artifact_hash(&mut hasher, "feature", feature);
        }
        update_artifact_hash(&mut hasher, "target", &build_environment.target_triple);
        update_artifact_hash(
            &mut hasher,
            "rustflags",
            build_environment.cargo_rustflags.as_ref(),
        );
        update_artifact_hash(
            &mut hasher,
            "rustdocflags",
            build_environment.cargo_rustdocflags.as_ref(),
        );
        update_artifact_hash(
            &mut hasher,
            "toolchain_version",
            &build_environment.toolchain_version,
        );

        // First 16 hex characters are good enough for our use case.
        // For birthday paradox to occur, a single crate version must be run
        // with approximately 2**32 artifact configurations.
        let digest = hasher.finalize();
        let mut hash = String::with_capacity(16);
        for byte in digest.as_slice().iter().take(8) {
            write!(&mut hash, "{byte:02x}").expect("writing to a String should not fail");
        }
        Ok(hash)
    }
}

/// Inputs for one rustdoc JSON load.
///
/// Its existence indicates any necessary Cargo build has finished,
/// but the loader has yet to open the file for parsing.
pub(crate) struct PreparedRustdoc<'a> {
    json_path: Cow<'a, Path>,
    /// Only explicit JSON files lack Cargo metadata, otherwise this is always `Some`.
    /// A cache entry must supply both the JSON file and its matching metadata.
    metadata: Option<cargo_metadata::Metadata>,
    origin: Origin<'a>,
}

/// Indication of where the rustdoc JSON comes from.
///
/// The source of the JSON determines which progress callbacks to run
/// and whether the caller can rebuild the crate if loading fails.
enum Origin<'a> {
    /// The caller supplied only a path, so we have no crate to rebuild.
    ExplicitFile,
    /// A cached rustdoc JSON file.
    ///
    /// The caller can rebuild the registry crate if its cached JSON fails to load.
    CacheHit(CrateInfo<'a>),
    /// A freshly generated rustdoc JSON file.
    ///
    /// A failed load of freshly generated JSON is fatal, even if we cached it.
    Generated {
        krate: CrateInfo<'a>,
        /// [`RustdocLoadResult::finish`] keeps this directory if loading fails
        /// so the generated JSON remains available for inspection.
        output_dir: tempfile::TempDir,
        /// [`CrateDataRequest::prepare`] sets this path only after publishing both cache files.
        /// [`RustdocLoadResult::finish`] removes the placeholder project only if
        /// loading the generated JSON also succeeds.
        placeholder_to_remove: Option<PathBuf>,
    },
}

impl<'a> PreparedRustdoc<'a> {
    pub(crate) fn from_file(path: &'a Path) -> Self {
        Self {
            json_path: Cow::Borrowed(path),
            metadata: None,
            origin: Origin::ExplicitFile,
        }
    }

    /// Return a closure that reads and parses the rustdoc JSON.
    /// For cached or generated files, this method reports the start of parsing
    /// before it returns. The caller must invoke [`RustdocLoadResult::finish`]
    /// on every result, including failures.
    ///
    /// The closure can run on a Rayon worker because it doesn't capture `callbacks`.
    /// [`crate::GlobalConfig::set_stderr`] lets callers redirect progress messages
    /// to a writer that isn't `Send`.
    pub(crate) fn into_load_task(
        self,
        callbacks: &mut dyn ProgressCallbacks,
    ) -> impl FnOnce() -> RustdocLoadResult<'a> + use<'a> {
        match &self.origin {
            Origin::ExplicitFile => {}
            Origin::CacheHit(krate) => callbacks.parse_rustdoc_start(krate, true),
            Origin::Generated { krate, .. } => callbacks.parse_rustdoc_start(krate, false),
        }
        move || {
            let start = std::time::Instant::now();
            let mut metadata_warning = None;
            let data = match trustfall_rustdoc::load_rustdoc(&self.json_path, self.metadata) {
                Err(e @ LoadingError::MetadataParsing(..)) => {
                    // If we can't identify the package in Cargo metadata,
                    // we can still run checks that rely on rustdoc JSON alone.
                    metadata_warning = Some(anyhow::Error::from(e).context("skipping package metadata due to failure to load it; package manifest checks will not discover any breakage"));
                    trustfall_rustdoc::load_rustdoc(&self.json_path, None)
                }
                result => result,
            };
            let data = match &self.origin {
                Origin::ExplicitFile => data.with_context(|| {
                    format!("failed to load rustdoc from file at `{:?}`", self.json_path)
                }),
                Origin::CacheHit(_) => data.context("failed to load cached rustdoc JSON"),
                Origin::Generated { .. } => data.map_err(anyhow::Error::from),
            };
            RustdocLoadResult {
                data,
                origin: self.origin,
                metadata_warning,
                elapsed: start.elapsed(),
            }
        }
    }

    /// Load rustdoc JSON in one call when the caller knows the file
    /// didn't come from the cache.
    ///
    /// This is always the case for explicit files and freshly generated JSON.
    /// For example, [`CrateDataRequest::prepare`] skips cache reads with
    /// [`CacheSettings::None`] or [`CacheSettings::WriteOnly`].
    ///
    /// If the file might come from the cache, the caller should use
    /// [`Self::into_load_task`] and [`RustdocLoadResult::finish`] directly.
    /// Then, when cached JSON fails to load, `finish()` returns `Ok(None)` so the caller
    /// can rebuild the crate. This method panics instead in that case.
    pub(crate) fn load_without_cache_recovery(
        self,
        callbacks: &mut dyn ProgressCallbacks,
    ) -> Result<VersionedStorage, TerminalError> {
        let load = self.into_load_task(callbacks);
        Ok(load()
            .finish(callbacks)?
            .expect("load_without_cache_recovery() requires an explicit file or a fresh build"))
    }
}

/// The outcome of loading a rustdoc JSON file and crate metadata.
///
/// The caller must move `Self` by calling [`Self::finish`] to report progress
/// and preserve for inspection generated JSON that failed to load, if any.
pub(crate) struct RustdocLoadResult<'a> {
    data: anyhow::Result<VersionedStorage>,
    /// Owns any temporary output directory until [`Self::finish`] decides whether to keep it.
    origin: Origin<'a>,
    /// [`Self::finish`] reports the metadata error even if the load task
    /// successfully retried without package metadata.
    metadata_warning: Option<anyhow::Error>,
    /// Time to load the rustdoc JSON, including any retry without package metadata.
    /// The caller may wait for both the current and baseline loads before calling
    /// [`Self::finish`]. Timing until then could overstate the faster load's duration.
    elapsed: std::time::Duration,
}

impl RustdocLoadResult<'_> {
    /// Report progress and warnings, then clean up temporary files.
    ///
    /// The caller must [`Self::finish`] every load, even if another load failed.
    /// This method preserves generated JSON that failed to load and removes
    /// the placeholder project only after both caching and loading succeeded.
    ///
    /// Errors loading explicit or freshly generated files are fatal.
    /// `Ok(None)` means cached JSON failed to load. Callers that still need the data
    /// can use [`CacheSettings::None`] to rebuild without touching a read-only cache.
    /// Before replacing the entry with [`CacheSettings::WriteOnly`], the caller
    /// must wait for other loads to finish reading it (see [`CrateDataRequest::prepare`]).
    pub(crate) fn finish(
        self,
        callbacks: &mut dyn ProgressCallbacks,
    ) -> Result<Option<VersionedStorage>, TerminalError> {
        let (krate, cached) = match &self.origin {
            Origin::ExplicitFile => return self.data.map(Some).into_terminal_result(),
            Origin::CacheHit(krate) => (krate, true),
            Origin::Generated { krate, .. } => (krate, false),
        };
        if let Some(error) = self.metadata_warning {
            callbacks.non_fatal_error(krate, error);
        }
        let data = match self.data {
            Ok(data) => data,
            Err(error) => {
                if let Origin::Generated { output_dir, .. } = self.origin {
                    // Don't delete the output directory, so the failing JSON can be analyzed.
                    let _ = output_dir.keep();
                    return Err(TerminalError::Other(error));
                }
                callbacks.non_fatal_error(krate, error);
                return Ok(None);
            }
        };
        callbacks.parse_rustdoc_success(krate, cached, self.elapsed);
        if let Origin::Generated {
            placeholder_to_remove: Some(dir),
            ..
        } = &self.origin
            && let Err(error) = fs_err::remove_dir_all(dir)
        {
            callbacks.non_fatal_error(
                krate,
                anyhow::Error::from(error)
                    .context("failed to clean up build dir after populating rustdoc cache"),
            );
        }
        Ok(Some(data))
    }
}

fn update_artifact_hash(hasher: &mut sha2::Sha256, label: &str, value: &str) {
    // Length-prefix each field so adjacent records cannot collide by concatenating ambiguously.
    for entry in [label, value] {
        let bytes = entry.as_bytes();
        hasher.update(bytes.len().to_le_bytes());
        hasher.update(bytes);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use super::*;

    fn test_manifest() -> Manifest {
        Manifest::parse(PathBuf::from(
            "test_crates/cfg_conditional_compilation/old/Cargo.toml",
        ))
        .expect("failed to load test manifest")
    }

    fn build_environment(
        target_triple: &str,
        rustdocflags: &'static str,
    ) -> RustdocBuildEnvironment {
        RustdocBuildEnvironment {
            target_triple: target_triple.to_owned(),
            cargo_rustflags: Cow::Borrowed("--cap-lints=warn -Awarnings"),
            cargo_rustdocflags: Cow::Borrowed(rustdocflags),
            toolchain_version: String::from("1.95.0"),
        }
    }

    #[test]
    fn only_a_failed_cache_read_requests_a_rebuild() -> anyhow::Result<()> {
        let fixture = Path::new("localdata/test_data/function_missing/old");
        let metadata = fs_err::read_to_string(fixture.join("metadata.json"))?;
        let cache = tempfile::tempdir()?;
        let json = cache.path().join("function_missing.json");
        fs_err::copy(fixture.join("rustdoc.json"), &json)?;

        let mut callbacks = crate::GlobalConfig::new();
        let cached = || PreparedRustdoc {
            json_path: Cow::Borrowed(&json),
            metadata: Some(serde_json::from_str(&metadata).expect("invalid fixture metadata")),
            origin: Origin::CacheHit(CrateInfo {
                name: "function_missing",
                version: Cow::Borrowed("0.1.0"),
                is_baseline: true,
            }),
        };
        let load = cached().into_load_task(&mut callbacks);
        let result = load().finish(&mut callbacks);
        assert!(result.expect("valid cache entry").is_some());

        // A cache entry can disappear between preparation and the worker opening it.
        let load = cached().into_load_task(&mut callbacks);
        fs_err::remove_file(&json)?;
        let result = load().finish(&mut callbacks);
        assert!(result.expect("cache errors are recoverable").is_none());

        let explicit = PreparedRustdoc::from_file(&json).into_load_task(&mut callbacks);
        assert!(explicit().finish(&mut callbacks).is_err());
        Ok(())
    }

    #[test]
    fn failed_load_preserves_generated_json_and_placeholder() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let output_dir = tempfile::tempdir_in(root.path())?;
        let json = output_dir.path().join("function_missing.json");
        fs_err::write(&json, r#"{"root":0,"format_version":99999}"#)?;
        let placeholder = tempfile::tempdir()?;
        let metadata =
            fs_err::read_to_string("localdata/test_data/function_missing/old/metadata.json")?;
        let doc = PreparedRustdoc {
            json_path: Cow::Borrowed(&json),
            metadata: Some(serde_json::from_str(&metadata)?),
            origin: Origin::Generated {
                krate: CrateInfo {
                    name: "function_missing",
                    version: Cow::Borrowed("0.1.0"),
                    is_baseline: true,
                },
                output_dir,
                placeholder_to_remove: Some(placeholder.path().to_owned()),
            },
        };
        doc.load_without_cache_recovery(&mut crate::GlobalConfig::new())
            .expect_err("unsupported rustdoc format");
        assert!(json.is_file());
        assert!(placeholder.path().is_dir());
        Ok(())
    }

    #[test]
    fn artifact_slug_uses_canonical_target_triple() {
        let implicit_build_environment =
            RustdocBuildEnvironment::from_env_and_config_for_target(None)
                .expect("implicit build environment failed");
        let target_triple = implicit_build_environment.target_triple.clone();
        let explicit_build_environment =
            RustdocBuildEnvironment::from_env_and_config_for_target(Some(&target_triple))
                .expect("explicit build environment failed");

        let implicit_manifest = test_manifest();
        let explicit_manifest = test_manifest();
        let implicit = CrateDataRequest::from_local_project(
            &implicit_manifest,
            true,
            BTreeSet::new(),
            None,
            false,
        );
        let explicit = CrateDataRequest::from_local_project(
            &explicit_manifest,
            true,
            BTreeSet::new(),
            Some(&target_triple),
            false,
        );

        assert_eq!(
            implicit
                .artifact_slug(&implicit_build_environment)
                .expect("implicit artifact slug failed"),
            explicit
                .artifact_slug(&explicit_build_environment)
                .expect("explicit artifact slug failed"),
        );
    }

    #[test]
    fn artifact_slug_includes_effective_rustdocflags() {
        let manifest = test_manifest();
        let request =
            CrateDataRequest::from_local_project(&manifest, true, BTreeSet::new(), None, false);
        let host_environment = RustdocBuildEnvironment::from_env_and_config_for_target(None)
            .expect("build environment failed");
        let without_cfg = build_environment(
            &host_environment.target_triple,
            "-Z unstable-options --document-private-items --document-hidden-items --output-format=json --cap-lints=allow",
        );
        let with_cfg = build_environment(
            &host_environment.target_triple,
            "--cfg custom -Z unstable-options --document-private-items --document-hidden-items --output-format=json --cap-lints=allow",
        );

        assert_ne!(
            request
                .artifact_slug(&without_cfg)
                .expect("artifact slug without cfg failed"),
            request
                .artifact_slug(&with_cfg)
                .expect("artifact slug with cfg failed"),
        );
    }
}
