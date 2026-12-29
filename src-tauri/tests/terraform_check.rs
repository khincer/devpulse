#[path = "../src/terraform_check.rs"]
mod terraform_check;

use devpulse_adapters::{TerraformInspection, TerraformRootStatus};
use devpulse_core::{CoreError, Project, TerraformCheckStatus};
use terraform_check::TerraformChecks;
use uuid::Uuid;

fn found(root: TerraformRootStatus) -> TerraformInspection {
    TerraformInspection {
        root,
        nested: 0,
        incomplete: false,
    }
}

fn trusted_project() -> Project {
    Project {
        id: Uuid::from_u128(81),
        root_path: "root".into(),
        name: "Test project".into(),
        trusted: true,
    }
}

#[test]
fn regranting_trust_never_revives_a_queued_check_or_old_result() {
    let mut checks = TerraformChecks::default();
    let trusted = trusted_project();
    let previous = *checks.sync([&trusted]).keys().next().unwrap();
    assert!(checks.can_scan(&trusted, previous));
    assert_eq!(
        checks.complete(
            &trusted,
            previous,
            Ok(found(TerraformRootStatus::ConfigurationRead))
        ),
        Some(Ok(()))
    );
    assert!(checks.summary(&trusted).is_some());

    let untrusted = Project {
        trusted: false,
        ..trusted.clone()
    };
    assert!(checks.summary(&untrusted).is_none());
    assert!(!checks.can_scan(&untrusted, previous));
    checks.invalidate(trusted.id);
    assert!(checks.summary(&trusted).is_none());

    let current = *checks.sync([&trusted]).keys().next().unwrap();
    assert_ne!(current, previous);
    assert!(!checks.can_scan(&trusted, previous));
    assert!(checks.can_scan(&trusted, current));
    assert_eq!(
        checks.complete(
            &trusted,
            previous,
            Ok(found(TerraformRootStatus::ConfigurationRead))
        ),
        None
    );
}

#[test]
fn a_new_folder_cannot_read_the_previous_folders_result() {
    let mut checks = TerraformChecks::default();
    let project = trusted_project();
    let previous = *checks.sync([&project]).keys().next().unwrap();
    checks.complete(
        &project,
        previous,
        Ok(found(TerraformRootStatus::ConfigurationRead)),
    );
    let relocated = Project {
        root_path: "new_root".into(),
        ..project
    };
    assert!(!checks.can_scan(&relocated, previous));
    assert!(checks.summary(&relocated).is_none());
    let current = *checks.sync([&relocated]).keys().next().unwrap();
    assert_ne!(current, previous);
    assert!(checks.can_scan(&relocated, current));
}

#[test]
fn failed_reads_publish_an_unavailable_result_and_only_failures_back_off() {
    let mut checks = TerraformChecks::default();
    let project = trusted_project();
    let key = *checks.sync([&project]).keys().next().unwrap();
    assert_eq!(
        checks.complete(&project, key, Err(CoreError::InvalidProjectFolder)),
        Some(Err(CoreError::InvalidProjectFolder))
    );
    let failed = checks.summary(&project).unwrap();
    assert_eq!(failed.status, TerraformCheckStatus::Unavailable);
    assert!(failed.checked_at.timestamp() > 0);

    for (result, status) in [
        (
            TerraformRootStatus::Warnings,
            TerraformCheckStatus::Warnings,
        ),
        (
            TerraformRootStatus::NoRootConfiguration,
            TerraformCheckStatus::NoRootConfiguration,
        ),
    ] {
        assert_eq!(
            checks.complete(&project, key, Ok(found(result))),
            Some(Ok(()))
        );
        assert_eq!(checks.summary(&project).unwrap().status, status);
    }
}

#[test]
fn a_check_keeps_the_nested_count_and_the_unfinished_scan() {
    let mut checks = TerraformChecks::default();
    let project = trusted_project();
    let key = *checks.sync([&project]).keys().next().unwrap();
    let result = TerraformInspection {
        root: TerraformRootStatus::NoRootConfiguration,
        nested: 4,
        incomplete: true,
    };
    checks.complete(&project, key, Ok(result));
    let summary = checks.summary(&project).unwrap();
    assert_eq!(summary.status, TerraformCheckStatus::NoRootConfiguration);
    assert_eq!(summary.nested_configurations, 4);
    assert!(summary.scan_incomplete);
}
