use cargo_semver_checks::{ActualSemverUpdate, Check, GlobalConfig, ReleaseType, Rustdoc};

/// Assert that `check_release()` reports the missing current file.
/// Return the progress log so each test can check what happened to the baseline.
fn assert_missing_current_file_error(baseline_package: &str) -> anyhow::Result<String> {
    let dir = tempfile::tempdir()?;
    let progress = dir.path().join("progress.txt");
    let mut config = GlobalConfig::new();
    config.set_log_level(Some(log::Level::Info));
    config.set_stderr(Box::new(fs_err::File::create(&progress)?));
    config.set_err_color_choice(false);
    let current = Rustdoc::from_path(dir.path().join("missing-current.json"));
    let baseline =
        Rustdoc::from_root("test_crates/manifest_tests/workspace_baseline_compile_error/old");
    let error = Check::new(current)
        .set_packages(vec![baseline_package.to_owned()])
        .set_baseline(baseline)
        .check_release(&mut config)
        .expect_err("the current rustdoc file is missing");
    assert!(
        error.to_string().contains("missing-current.json"),
        "{error:#}"
    );
    drop(config);
    Ok(fs_err::read_to_string(progress)?)
}

#[test]
fn missing_current_file_takes_precedence_over_baseline_build_failure() -> anyhow::Result<()> {
    // The baseline package `error` contains `compile_error!`. We build the baseline
    // before opening the current file, so the build fails first.
    let progress = assert_missing_current_file_error("error")?;

    // Skipping the baseline build would also yield the missing-file error.
    // Check that we attempted the build and never reported success.
    assert!(
        progress.contains("Building error ") && !progress.contains("Built"),
        "{progress}"
    );
    Ok(())
}

#[test]
fn reports_successful_baseline_load_even_when_the_current_file_is_missing() -> anyhow::Result<()> {
    // The baseline package `no-error` builds successfully, so both loads run.
    let progress = assert_missing_current_file_error("no-error")?;

    // We report `Parsing` before reading either file. To report `Parsed`
    // for the successful baseline load, we must call `RustdocLoadResult::finish()`
    // before returning the current error.
    assert!(progress.contains("Parsing no-error "), "{progress}");
    assert!(
        progress.lines().any(|line| {
            line.trim_start().starts_with("Parsed ") && line.ends_with("(baseline)")
        }),
        "{progress}"
    );
    Ok(())
}

#[test]
fn major_required_bump_if_breaking_change() {
    let current = Rustdoc::from_root("test_crates/trait_missing/old/");
    let baseline = Rustdoc::from_root("test_crates/trait_missing/new/");
    let mut config = GlobalConfig::new();
    let mut check = Check::new(current);
    let check = check.set_baseline(baseline);
    let report = check.check_release(&mut config).unwrap();
    assert!(!report.success());
    let (_crate_name, crate_report) = report.crate_reports().iter().next().unwrap();
    let required_bump = crate_report.required_bump().unwrap();
    assert_eq!(required_bump, ReleaseType::Major);
    // The "old" and "new" crates have the same version.
    // The detected bump is the minimum-possible SemVer bump in a new release.
    // Since the crates are v0.1.0, the minimum possible bump is minor.
    assert_eq!(crate_report.detected_bump(), ActualSemverUpdate::Minor);
}

#[test]
fn major_required_bump_if_breaking_change_and_major_bump_detected() {
    let current = Rustdoc::from_root("test_crates/trait_missing_with_major_bump/old/");
    let baseline = Rustdoc::from_root("test_crates/trait_missing_with_major_bump/new/");
    let mut check = Check::new(current);
    let check = check.set_baseline(baseline);
    let report = check.check_release(&mut GlobalConfig::new()).unwrap();
    // semver is successful because the new crate has a major bump version
    assert!(report.success());
    let (_crate_name, crate_report) = report.crate_reports().iter().next().unwrap();
    let required_bump = crate_report.required_bump();
    assert_eq!(required_bump, None);
    assert_eq!(crate_report.detected_bump(), ActualSemverUpdate::Major);
}
