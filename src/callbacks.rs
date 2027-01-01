use std::time::Duration;

use crate::GlobalConfig;
use crate::data_generation::{CrateInfo, ProgressCallbacks};

impl CrateInfo<'_> {
    fn side(&self) -> &'static str {
        if self.is_baseline {
            "baseline"
        } else {
            "current"
        }
    }
}

impl ProgressCallbacks for GlobalConfig {
    fn generate_rustdoc_start(&mut self, krate: &CrateInfo<'_>) {
        // Ignore terminal printing failures.
        let _ = self.shell_status(
            "Building",
            format_args!("{} v{} ({})", krate.name, krate.version, krate.side()),
        );
    }

    fn generate_rustdoc_success(&mut self, krate: &CrateInfo<'_>, elapsed: Duration) {
        // Ignore terminal printing failures.
        let _ = self.shell_status(
            "Built",
            format_args!("[{:>8.3}s] ({})", elapsed.as_secs_f32(), krate.side()),
        );
    }

    fn parse_rustdoc_start(&mut self, krate: &CrateInfo<'_>, cached: bool) {
        let cached = if cached { ", cached" } else { "" };

        // Ignore terminal printing failures.
        let _ = self.shell_status(
            "Parsing",
            format_args!(
                "{} v{} ({}{cached})",
                krate.name,
                krate.version,
                krate.side()
            ),
        );
    }

    fn parse_rustdoc_success(&mut self, krate: &CrateInfo<'_>, _cached: bool, elapsed: Duration) {
        // Ignore terminal printing failures.
        let _ = self.shell_status(
            "Parsed",
            format_args!("[{:>8.3}s] ({})", elapsed.as_secs_f32(), krate.side()),
        );
    }

    fn non_fatal_error(&mut self, krate: &CrateInfo<'_>, error: anyhow::Error) {
        // Ignore terminal printing failures.
        let _ = self.log_info(|config| {
            config.shell_warn(format!(
                "encountered non-fatal error while working on crate \
                {} v{} ({}): {error} (root cause: {})",
                krate.name,
                krate.version,
                krate.side(),
                error.root_cause()
            ))?;
            Ok(())
        });
    }
}
