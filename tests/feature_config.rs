use assert_cmd::{Command, assert::Assert};

struct CargoSemverChecks {
    args: Vec<String>,
}

impl CargoSemverChecks {
    const SUBCOMMAND_ARGS_INDEX: usize = 1;

    fn new(current_path: &str, baseline_path: &str) -> Self {
        Self {
            args: vec![
                String::from("semver-checks"),
                String::from("check-release"),
                format!("--manifest-path={current_path}"),
                format!("--baseline-root={baseline_path}"),
                String::from("--verbose"),
            ],
        }
    }

    fn command(&self) -> Command {
        assert_cmd::cargo::cargo_bin_cmd!("cargo-semver-checks")
    }

    fn add_arg(&mut self, arg: &str) -> &mut Self {
        self.args.push(String::from(arg));
        self
    }

    fn run_all(&self) -> Vec<Assert> {
        vec![self.run_without_subcommand(), self.run_with_subcommand()]
    }

    fn run_without_subcommand(&self) -> Assert {
        let mut args = self.args.clone();
        args.remove(Self::SUBCOMMAND_ARGS_INDEX);
        self.command().args(&args).assert()
    }

    fn run_with_subcommand(&self) -> Assert {
        self.command().args(&self.args).assert()
    }
}

#[test]
fn simple_only_explicit_feature() {
    CargoSemverChecks::new(
        "test_crates/features_simple/new/",
        "test_crates/features_simple/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });
}

#[test]
fn simple_default_features() {
    CargoSemverChecks::new(
        "test_crates/features_simple/new/",
        "test_crates/features_simple/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure();
    });
}

#[test]
fn simple_validation_feature_flags() {
    CargoSemverChecks::new(
        "test_crates/feature_flags_validation/new/",
        "test_crates/feature_flags_validation/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--baseline-features")
    .add_arg("std,alloc")
    .add_arg("--current-features")
    .add_arg("foo,bar")
    // without --features flag still works, but this is about flag validation
    .add_arg("--features")
    .add_arg("unstable,nightly")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });
    // We repeat the same test, but specify each flag separately,
    // to ensure that both ways can be parsed
    CargoSemverChecks::new(
        "test_crates/feature_flags_validation/new/",
        "test_crates/feature_flags_validation/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--baseline-features")
    .add_arg("std")
    .add_arg("--baseline-features")
    .add_arg("alloc")
    .add_arg("--current-features")
    .add_arg("foo")
    .add_arg("--current-features")
    .add_arg("bar")
    // without --features flag still works, but this is about flag validation
    .add_arg("--features")
    .add_arg("unstable")
    .add_arg("--features")
    .add_arg("nightly")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });
}

#[test]
fn simple_heuristic_features() {
    CargoSemverChecks::new(
        "test_crates/features_simple/new/",
        "test_crates/features_simple/old/Cargo.toml",
    )
    // make sure 'foo' is added to current
    .add_arg("--baseline-features")
    .add_arg("foo")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });
}

#[test]
fn simple_all_features() {
    CargoSemverChecks::new(
        "test_crates/features_simple/new/",
        "test_crates/features_simple/old/Cargo.toml",
    )
    .add_arg("--all-features")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure();
    });
}

#[test]
fn function_moved_only_explicit_features() {
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--baseline-features")
    .add_arg("C")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--baseline-features")
    .add_arg("A")
    .add_arg("--current-features")
    .add_arg("B")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--features")
    .add_arg("B")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure();
    });

    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--features")
    .add_arg("A")
    .add_arg("--features")
    .add_arg("B")
    .add_arg("--features")
    .add_arg("C")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });
}

#[test]
fn function_moved_default_features() {
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure();
    });

    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .add_arg("--current-features")
    .add_arg("B")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .add_arg("--features")
    .add_arg("B")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure();
    });

    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .add_arg("--features")
    .add_arg("B")
    .add_arg("--current-features")
    .add_arg("C")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });
}

/// The `default` feature is just a feature named `default`, so it can be selected explicitly
/// with `--features`, `--baseline-features`, and `--current-features`.
///
/// In `function_feature_changed/old`, `default = ["A"]` and feature `A` gates
/// `moving_from_feature_A_to_feature_B()`. Every case below is paired with the same invocation
/// without `default`, which produces the opposite outcome. This proves the result depends on
/// `default` actually being enabled.
#[test]
fn function_moved_explicit_default_feature() {
    let function_missing =
        predicates::str::contains("--- failure function_missing: pub fn removed or renamed ---");
    let moved_function = predicates::str::contains(
        "function function_feature_changed::moving_from_feature_A_to_feature_B,",
    );

    // `--features default` enables `A` in both versions, so the function moving from
    // feature `A` to feature `B` is reported, just like with `--default-features`.
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--features")
    .add_arg("default")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure()
            .stdout(function_missing.clone())
            .stdout(moved_function.clone());
    });
    // Without `default`, the function isn't present in either version.
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    // The remaining cases compare the `old` crate against itself,
    // so the only difference between the versions is their feature selection.

    // `--baseline-features default` enables `A` only in the baseline,
    // so the function appears to be missing in the current version.
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/old/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--baseline-features")
    .add_arg("default")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure()
            .stdout(function_missing.clone())
            .stdout(moved_function.clone());
    });
    // Without `default`, the function isn't present in either version.
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/old/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    // `--current-features default` enables `A` in the current version,
    // matching the baseline's explicitly-enabled `A`.
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/old/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--baseline-features")
    .add_arg("A")
    .add_arg("--current-features")
    .add_arg("default")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });
    // Without `default`, the function is missing in the current version.
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/old/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--only-explicit-features")
    .add_arg("--baseline-features")
    .add_arg("A")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure()
            .stdout(function_missing.clone())
            .stdout(moved_function.clone());
    });
}

#[test]
fn function_moved_heuristic_features() {
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });
}

#[test]
fn function_moved_all_features() {
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--all-features")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });
}

#[test]
fn default_features_when_default_undefined() {
    CargoSemverChecks::new(
        "test_crates/features_no_default/new/",
        "test_crates/features_no_default/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    CargoSemverChecks::new(
        "test_crates/features_no_default/new/",
        "test_crates/features_no_default/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .add_arg("--features")
    .add_arg("A")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    CargoSemverChecks::new(
        "test_crates/features_no_default/new/",
        "test_crates/features_no_default/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .add_arg("--baseline-features")
    .add_arg("A")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    CargoSemverChecks::new(
        "test_crates/features_no_default/new/",
        "test_crates/features_no_default/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .add_arg("--current-features")
    .add_arg("B")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    CargoSemverChecks::new(
        "test_crates/features_no_default/new/",
        "test_crates/features_no_default/old/Cargo.toml",
    )
    .add_arg("--default-features")
    .add_arg("--features")
    .add_arg("B")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure();
    });
}

#[test]
fn feature_does_not_exist() {
    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--features")
    .add_arg("new_feature")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.success();
    });

    CargoSemverChecks::new(
        "test_crates/function_feature_changed/new/",
        "test_crates/function_feature_changed/old/Cargo.toml",
    )
    .add_arg("--features")
    .add_arg("feature_to_be_removed")
    .run_all()
    .into_iter()
    .for_each(|a| {
        a.failure();
    });
}
