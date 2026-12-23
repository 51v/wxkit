#![cfg(target_os = "macos")]

use std::{fs, path::Path, process::Command};

use anyhow::{ensure, Context, Result};

fn compile(source: &Path, output: &Path, plugin: bool) -> Result<()> {
    let mut cmd = Command::new("xcrun");
    cmd.args(["--sdk", "macosx", "clang", "-Wall", "-Wextra", "-Werror"]);
    if plugin {
        cmd.args(["-dynamiclib", "-DWXKIT_FIXTURE_PLUGIN"]);
    }
    let result = cmd.arg(source).arg("-o").arg(output).output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

#[test]
fn captures_direct_dynamic_and_late_pbkdf_calls_without_changing_results() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().join("fixture.c");
    fs::write(&source, include_str!("native/pbkdf_fixture.c"))?;
    let host = tmp.path().join("fixture");
    let plugin = tmp.path().join("late.dylib");
    compile(&source, &host, false)?;
    compile(&source, &plugin, true)?;
    let manifest = tmp.path().join("manifest.tsv");
    // The fixture uses the MAC salt (database salt XOR 0x3a), two rounds,
    // and a synthetic raw key. No account, client, or real keys are needed.
    fs::write(
        &manifest,
        format!("{}\tcontact/contact.db\n", "18".repeat(16)),
    )?;
    let keys = tmp.path().join("keys.tsv");
    let log = tmp.path().join("capture.log");
    for mode in [
        "default",
        "handle",
        "late",
        "direct",
        "unrelated",
        "invalid",
    ] {
        let baseline = Command::new(&host).args([mode]).arg(&plugin).output()?;
        ensure!(baseline.status.success(), "baseline failed: {mode}");
        fs::write(&keys, "")?;
        fs::write(&log, "")?;
        let captured = Command::new(&host)
            .arg(mode)
            .arg(&plugin)
            .env("DYLD_INSERT_LIBRARIES", env!("WXKIT_KEY_DUMPER_DYLIB_PATH"))
            .env("WXKIT_SALT_MANIFEST", &manifest)
            .env("WXKIT_KEYS_OUT", &keys)
            .env("WXKIT_KEY_LOG", &log)
            .output()?;
        ensure!(captured.status.success(), "injected host failed: {mode}");
        assert_eq!(
            captured.stdout, baseline.stdout,
            "function behavior changed: {mode}"
        );
        let records = fs::read_to_string(&keys)?;
        if matches!(mode, "unrelated" | "invalid") {
            assert!(records.is_empty(), "unexpected capture: {mode}");
        } else {
            assert_eq!(
                records,
                format!("contact/contact.db\traw\t{}\n", "11".repeat(32)),
                "capture failed: {mode}"
            );
        }
        let diagnostic = fs::read_to_string(&log).context("capture log missing")?;
        assert!(!diagnostic.contains(&"11".repeat(32)));
    }
    Ok(())
}
