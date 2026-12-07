use assert_cmd::Command;
use predicates::prelude::PredicateBooleanExt as _;

fn cargo_semver_checks() -> Command {
    assert_cmd::cargo::cargo_bin_cmd!("cargo-semver-checks")
}

/// This test checks whether the tool correctly detects
/// implicit features defined by target-specific dependencies.
/// https://github.com/obi1kenobi/cargo-semver-checks/issues/369
#[test]
fn detects_target_dependencies() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/target_specific_dependencies")
        .args(["semver-checks", "check-release", "--baseline-root=."])
        .assert()
        .success();
}

/// Ensure that crate and lib target names with dashes work properly.
/// Rustdoc uses the lib target name with dashes replaced with underscores as the JSON file name.
/// https://github.com/obi1kenobi/cargo-semver-checks/issues/432
#[test]
fn lib_target_with_dashes() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/lib-target-with-dashes")
        .args(["semver-checks", "check-release", "--baseline-root=."])
        .assert()
        .success();
}

/// Both versions have the same library name, so rustdoc would normally
/// write both to `doc/<lib>.json` in the shared target directory.
/// We build the baseline last, before reading either file. If it overwrote
/// the current JSON, we'd compare the baseline with itself and miss the removal.
#[test]
fn detects_removed_function_with_shared_target_dir() {
    let target_dir = tempfile::tempdir().expect("failed to create shared target directory");

    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/function_missing/new")
        .env("CARGO_TARGET_DIR", target_dir.path())
        .args(["semver-checks", "check-release", "--baseline-root=../old"])
        .assert()
        .code(100)
        .stdout(predicates::str::contains("failure function_missing:"))
        .stdout(predicates::str::contains(
            "function function_missing::will_be_removed_fn",
        ));
}

#[test]
fn reports_only_the_current_path_when_both_rustdoc_files_are_missing() {
    let dir = tempfile::tempdir().expect("failed to create empty input directory");
    cargo_semver_checks()
        .current_dir(dir.path())
        .args([
            "semver-checks",
            "check-release",
            "--current-rustdoc",
            "current.json",
            "--baseline-rustdoc",
            "baseline.json",
        ])
        .assert()
        .code(101)
        .stderr(predicates::str::contains("current.json"))
        .stderr(predicates::str::contains("baseline.json").not());
}

/// Ensure that proc macro targets can be semver-checked.
#[test]
fn proc_macro_target() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/proc_macro_crate")
        .args(["semver-checks", "check-release", "--baseline-root=."])
        .assert()
        .success();
}

/// Ensure that explicitly selected proc macro crates are checked for API breakage.
/// https://github.com/obi1kenobi/cargo-semver-checks/discussions/1752
#[test]
fn proc_macro_breaking_change() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/function_like_proc_macro_missing/new")
        .args([
            "semver-checks",
            "check-release",
            "--baseline-root=../old",
            "--package=function_like_proc_macro_missing",
        ])
        .assert()
        .code(100)
        .stdout(predicates::str::contains(
            "failure function_like_proc_macro_missing:",
        ))
        .stdout(predicates::str::contains("macro make_answer in file"));
}

/// Ensure that proc macro crates can be semver-checked when `--target` or `CARGO_BUILD_TARGET`
/// is specified, since Cargo always builds and documents proc macros for the host.
/// https://github.com/obi1kenobi/cargo-semver-checks/issues/1866
#[test]
fn proc_macro_with_explicit_build_target() {
    let host_output = std::process::Command::new("rustc")
        .args(["--print", "host-tuple"])
        .output()
        .expect("failed to run rustc --print host-tuple");
    assert!(host_output.status.success());
    let host_triple = String::from_utf8(host_output.stdout)
        .expect("invalid utf-8 from rustc")
        .trim()
        .to_owned();

    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/proc_macro_crate")
        .args([
            "semver-checks",
            "check-release",
            "--baseline-root=.",
            "--target",
            &host_triple,
        ])
        .assert()
        .success();

    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/function_like_proc_macro_missing/new")
        .env("CARGO_BUILD_TARGET", "wasm32-unknown-unknown")
        .args([
            "semver-checks",
            "check-release",
            "--baseline-root=../old",
            "--package=function_like_proc_macro_missing",
            "--target=wasm32-unknown-unknown",
        ])
        .assert()
        .code(100)
        .stdout(predicates::str::contains(
            "failure function_like_proc_macro_missing:",
        ))
        .stdout(predicates::str::contains("macro make_answer in file"));
}

/// Ensure that crates with only a bin target (so, no lib target) produce the correct error message
/// since they have no library API and therefore nothing we can semver-check.
#[test]
fn bin_target_only() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/bin_target_only")
        .args(["semver-checks", "check-release", "--baseline-root=."])
        .env_remove("RUST_BACKTRACE")
        .assert()
        .stderr(
            "\
error: no crates with library targets selected, nothing to semver-check
note: only library targets contain an API surface that can be checked for semver
note: skipped the following crates since they have no library target: bin_target_only\n",
        )
        .failure();
}

/// Ensure that crates whose library target is `doc = false` can still be semver-checked.
#[test]
fn doc_false_lib_target() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/doc_false_lib_target")
        .args(["semver-checks", "check-release", "--baseline-root=."])
        .env_remove("RUST_BACKTRACE")
        .assert()
        .success();
}

/// Ensure that crates whose lib target has `crate-type = ["rlib"]`
/// can be semver-checked correctly.
#[test]
fn rlib_target() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/rlib_target")
        .args(["semver-checks", "check-release", "--baseline-root=."])
        .assert()
        .success();
}

/// Ensure that crates whose lib target has `crate-type = ["staticlib"]`
/// can be semver-checked correctly.
#[test]
fn staticlib_target() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/staticlib_target")
        .args(["semver-checks", "check-release", "--baseline-root=."])
        .assert()
        .success();
}

/// Ensure that crates whose lib target has `crate-type = ["dylib"]`
/// can be semver-checked correctly.
#[test]
fn dylib_target() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/dylib_target")
        .args(["semver-checks", "check-release", "--baseline-root=."])
        .assert()
        .success();
}

/// Ensure that crates whose lib targets have a different name can be semver-checked correctly.
/// Rustdoc uses the lib target name with dashes replaced with underscores as the JSON file name.
/// https://github.com/obi1kenobi/cargo-semver-checks/issues/432
#[test]
fn renamed_lib_target() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/renamed_lib_target")
        .args(["semver-checks", "check-release", "--baseline-root=."])
        .assert()
        .success();
}

/// Ensure dependency warnings do not fail rustdoc generation when the user has
/// `RUSTFLAGS=-Dwarnings` or `CARGO_BUILD_WARNINGS=deny` set.
/// https://github.com/obi1kenobi/cargo-semver-checks/issues/589
#[test]
fn dependency_warnings_do_not_fail_rustdoc_generation() {
    for rustflags in ["", "-Dwarnings"] {
        let mut cmd = cargo_semver_checks();
        cmd.current_dir("test_crates/dependency_warnings_with_deny/new")
            .args([
                "semver-checks",
                "check-release",
                "--baseline-root=../old",
                "--verbose",
            ])
            .env("RUSTFLAGS", rustflags)
            .env_remove("CARGO_BUILD_RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env("CARGO_BUILD_WARNINGS", "deny")
            .assert()
            .success()
            .stderr(predicates::str::contains("warning:").not());
    }
}

/// Ensure that semver-checking a crate that uses workspace-provided values works fine.
#[test]
fn crate_in_workspace() {
    // Run at workspace level.
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/crate_in_workspace")
        .args([
            "semver-checks",
            "check-release",
            "--manifest-path=./Cargo.toml",
            "--baseline-root=.",
        ])
        .assert()
        .success();

    // Run at workspace level but point out the crate explicitly.
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/crate_in_workspace")
        .args([
            "semver-checks",
            "check-release",
            "--manifest-path=./Cargo.toml",
            "-p",
            "lib_crate",
            "--baseline-root=.",
        ])
        .assert()
        .success();

    // Run at workspace level then point out a crate without a lib target.
    // This should produce an error and a non-zero exit code.
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/crate_in_workspace")
        .args([
            "semver-checks",
            "check-release",
            "--manifest-path=./Cargo.toml",
            "-p",
            "non_lib_crate",
            "--baseline-root=.",
        ])
        .env_remove("RUST_BACKTRACE")
        .assert()
        .stderr(
            "\
error: no crates with library targets selected, nothing to semver-check
note: only library targets contain an API surface that can be checked for semver
note: skipped the following crates since they have no library target: non_lib_crate\n",
        )
        .failure();
}

/// This test ensures that the `--release-type` flag works correctly,
/// overriding autodetected version changes between the rustdoc JSON files.
/// https://github.com/obi1kenobi/cargo-semver-checks/issues/438
#[test]
fn release_type_flag_major() {
    // This run checks a crate with a major breaking change that doesn't bump the version.
    // It should pass without errors because of `--release-type=major`.
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/enum_missing/new")
        .args([
            "semver-checks",
            "check-release",
            "--baseline-root=../old",
            "--release-type=major",
        ])
        .assert()
        .success();

    // Running the same command with `--release-type=minor` or without that flag fails both times.
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/enum_missing/new")
        .args([
            "semver-checks",
            "check-release",
            "--baseline-root=../old",
            "--release-type=minor",
        ])
        .assert()
        .failure();
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/enum_missing/new")
        .args(["semver-checks", "check-release", "--baseline-root=../old"])
        .assert()
        .failure();
}

/// This test ensures that the `--release-type` flag works correctly,
/// overriding autodetected version changes between the rustdoc JSON files.
/// https://github.com/obi1kenobi/cargo-semver-checks/issues/438
#[test]
fn release_type_flag_minor() {
    // This run checks a crate with deprecations (semver-minor) that doesn't bump the version.
    // It should pass without errors because of `--release-type=minor`.
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/type_marked_deprecated/new")
        .args([
            "semver-checks",
            "check-release",
            "--baseline-root=../old",
            "--release-type=minor",
        ])
        .assert()
        .success();

    // Running the same command with `--release-type=patch` or without that flag fails both times.
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/type_marked_deprecated/new")
        .args([
            "semver-checks",
            "check-release",
            "--baseline-root=../old",
            "--release-type=patch",
        ])
        .assert()
        .failure();
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/type_marked_deprecated/new")
        .args(["semver-checks", "check-release", "--baseline-root=../old"])
        .assert()
        .failure();
}

/// This test ensures that minimum semver version changes for 0.y.z versions
/// are detected correctly without the need for the `--release-type` flag.
/// In this test, the crate has SemVer-minor lints, and the minimum possible
/// SemVer bump is minor (due to the 0.y.z version), so no lints are raised.
#[test]
fn zerover_minor_flag_not_needed() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/function_marked_deprecated/new")
        .args(["semver-checks", "check-release", "--baseline-root=../old"])
        .assert()
        .success();
}

/// This test ensures that passing `--manifest-path Cargo.toml` doesn't cause a bug.
/// This used to be an issue since computing the parent path of `Cargo.toml` produced
/// an *empty string* instead of the current working directory.
#[test]
fn unprefixed_cargo_toml_manifest_path_refers_to_current_working_directory() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/crate_in_workspace/")
        .args([
            "semver-checks",
            "check-release",
            "--manifest-path",
            "Cargo.toml",
            "--baseline-root=.",
        ])
        .assert()
        .success();
}

/// This test ensures that passing `--baseline-root ./path/Cargo.toml` doesn't cause a bug.
/// Since `--manifest-path` takes a path, users may assume `--baseline-root` does as well.
/// We strip `Cargo.toml` from the tail of the path if present.
#[test]
fn baseline_root_cargo_toml_path() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/")
        .args([
            "semver-checks",
            "check-release",
            "--manifest-path",
            "crate_in_workspace/Cargo.toml",
            "--baseline-root=crate_in_workspace/Cargo.toml",
        ])
        .assert()
        .success();
}

/// This test ensures that passing `--baseline-root Cargo.toml` doesn't cause a bug.
/// Since `--manifest-path` takes a path, users may assume `--baseline-root` does as well.
/// We strip `Cargo.toml` from the tail of the path if present.
/// When `Cargo.toml` is the only path component, we implicitly assume `.` is left after stripping.
#[test]
fn baseline_root_bare_cargo_toml_path() {
    let mut cmd = cargo_semver_checks();
    cmd.current_dir("test_crates/crate_in_workspace/")
        .args([
            "semver-checks",
            "check-release",
            "--manifest-path",
            "Cargo.toml",
            "--baseline-root=Cargo.toml",
        ])
        .assert()
        .success();
}
