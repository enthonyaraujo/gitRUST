//! Workspace-level integration tests verifying cross-crate contracts and CLI behavior.

use std::process::Command;

use gitrust_core::{APP_LICENSE, APP_NAME, AppMetadata, CrateStageStatus, PACKAGE_NAME};
use gitrust_git::{OperationSafetyClass, Request};
use gitrust_providers::TlsVerificationPolicy;
use gitrust_storage::StorageSecurityBaseline;

#[test]
fn workspace_crates_report_readiness_and_preserve_security_baselines() {
    let meta = AppMetadata::new(env!("CARGO_PKG_VERSION"));
    assert_eq!(meta.name, APP_NAME);
    assert_eq!(meta.package_name, PACKAGE_NAME);
    assert_eq!(meta.license, APP_LICENSE);

    assert_eq!(
        gitrust_git::STAGE_STATUS,
        CrateStageStatus::Active { stage: 2 }
    );
    assert_eq!(
        gitrust_storage::STAGE_STATUS,
        CrateStageStatus::Active { stage: 3 }
    );
    assert_eq!(
        gitrust_providers::STAGE_STATUS,
        CrateStageStatus::Active { stage: 7 }
    );

    let storage_policy = StorageSecurityBaseline::strict();
    assert!(!storage_policy.allow_plaintext_credentials);
    assert!(!storage_policy.telemetry_enabled_by_default);

    assert_eq!(
        gitrust_providers::required_tls_policy(),
        TlsVerificationPolicy::StrictCertificateVerification
    );

    let request = Request::Identify(std::env::temp_dir());
    assert_eq!(request.safety_class(), OperationSafetyClass::ReadOnly);
}

#[test]
fn binary_reports_cargo_version_and_help_without_error() {
    let bin = env!("CARGO_BIN_EXE_gitrust");

    let version_out = Command::new(bin).arg("--version").output();
    assert!(version_out.is_ok());
    if let Ok(output) = version_out {
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stdout.trim(),
            format!("gitRUST {}", env!("CARGO_PKG_VERSION"))
        );
    }

    let help_out = Command::new(bin).arg("--help").output();
    assert!(help_out.is_ok());
    if let Ok(output) = help_out {
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("USAGE:"));
        assert!(stdout.contains("--smoke-test"));
    }
}

#[test]
fn ssh_bridge_requires_an_explicit_flag_and_a_valid_endpoint() {
    let bin = env!("CARGO_BIN_EXE_gitrust");
    let normal = Command::new(bin)
        .env("GITRUST_SSH_ENDPOINT", "fixture-invalid-endpoint")
        .arg("--version")
        .output();
    assert!(normal.is_ok_and(|output| output.status.success()));
    let rejected = Command::new(bin)
        .env_remove("GITRUST_SSH_ENDPOINT")
        .arg("--internal-ssh-bridge")
        .output();
    assert!(rejected.is_ok_and(|output| !output.status.success()));
}

#[test]
#[allow(clippy::expect_used)]
fn linux_packaging_metadata_matches_embedded_branding() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(std::path::Path::parent)
        .expect("workspace root");
    let embedded =
        std::fs::read(manifest_dir.join("assets/gitrust-256.png")).expect("embedded 256x256 icon");
    let packaged = std::fs::read(
        workspace_root.join("packaging/linux/icons/hicolor/256x256/apps/gitrust.png"),
    )
    .expect("packaged 256x256 icon");
    assert_eq!(embedded, packaged);

    let desktop = std::fs::read_to_string(workspace_root.join("packaging/linux/gitrust.desktop"))
        .expect("desktop entry");
    assert!(desktop.contains(&format!("Exec={PACKAGE_NAME}")));
    assert!(desktop.contains(&format!("Icon={PACKAGE_NAME}")));
    assert!(desktop.contains(&format!("StartupWMClass={PACKAGE_NAME}")));

    let metainfo = std::fs::read_to_string(
        workspace_root.join("packaging/linux/io.github.enthonyaraujo.gitrust.metainfo.xml"),
    )
    .expect("AppStream metainfo");
    assert!(metainfo.contains("<id>io.github.enthonyaraujo.gitrust</id>"));
    assert!(metainfo.contains("<launchable type=\"desktop-id\">gitrust.desktop</launchable>"));
    assert!(metainfo.contains(&format!("<binary>{PACKAGE_NAME}</binary>")));
}
