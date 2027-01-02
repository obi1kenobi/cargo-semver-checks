use std::{borrow::Cow, time::Duration};

/// Identifies the package to build and distinguishes the two sides in progress messages.
pub(crate) struct CrateInfo<'a> {
    /// Cargo package name, which can differ from the library target name.
    pub(crate) name: &'a str,
    pub(crate) version: Cow<'a, str>,
    /// Selects the `baseline` or `current` label independently of the crate's source.
    pub(crate) is_baseline: bool,
}

/// [`Self::parse_rustdoc_start`] can run for both the current and baseline crates
/// before [`Self::parse_rustdoc_success`] runs for either.
/// Rebuilding after a failed cache read can produce two parse starts
/// for one crate but only one success. Explicit files emit no progress.
#[expect(unused_variables)] // All default implementations are no-ops.
pub(crate) trait ProgressCallbacks {
    fn generate_placeholder_project_start(&mut self, krate: &CrateInfo<'_>) {}

    fn generate_placeholder_project_success(&mut self, krate: &CrateInfo<'_>) {}

    fn rustdoc_cache_hit(&mut self, krate: &CrateInfo<'_>) {}

    fn generate_rustdoc_start(&mut self, krate: &CrateInfo<'_>) {}

    fn generate_rustdoc_success(&mut self, krate: &CrateInfo<'_>, elapsed: Duration) {}

    fn rustdoc_cache_populated(&mut self, krate: &CrateInfo<'_>) {}

    fn parse_rustdoc_start(&mut self, krate: &CrateInfo<'_>, cached: bool) {}

    /// `elapsed` covers reading and parsing the rustdoc JSON,
    /// including any retry without package metadata. It excludes reading
    /// cached Cargo metadata and any delay in reporting the result.
    fn parse_rustdoc_success(&mut self, krate: &CrateInfo<'_>, cached: bool, elapsed: Duration) {}

    fn non_fatal_error(&mut self, krate: &CrateInfo<'_>, error: anyhow::Error) {}
}
