use std::path::Path;

use proptest::prelude::*;
use wsldesktop_core::{
    migration::{
        MigrationBackup, MigrationEngine, MigrationRecoveryPlan, MigrationSpacePlan,
        MigrationStage, MigrationTransaction, WslVersion, validate_staging_location,
    },
    ports::WslDistro,
    wsl_install::GIB,
};

use super::common::{caps, distro, migration_tx};

fn tx() -> MigrationTransaction {
    migration_tx("migration-test", r"C:\WSL\Ubuntu", r"D:\WSL\Ubuntu")
        .with_engine(MigrationEngine::ExportImport)
}

fn ubuntu(id: Option<&str>, path: Option<&str>) -> WslDistro {
    distro("Ubuntu", WslVersion::Wsl2, id, path)
}

fn confirm_export(
    tx: &mut MigrationTransaction,
    path: &str,
    hash: u8,
    size: u64,
) -> MigrationBackup {
    tx.staging_archive = Some(path.into());
    tx.advance(MigrationStage::Exporting).unwrap();
    let backup = MigrationBackup::new(path.into(), [hash; 32], size).unwrap();
    tx.confirm_backup(backup.clone()).unwrap();
    backup
}

fn tx_at_importing(source_id: Option<&str>) -> (MigrationTransaction, MigrationBackup) {
    let mut tx = tx();
    tx.source_registry_id = source_id.map(Into::into);
    let backup = confirm_export(&mut tx, r"D:\staging\backup.tar", 1, 4096);
    tx.advance(MigrationStage::Unregistering).unwrap();
    tx.advance(MigrationStage::Importing).unwrap();
    (tx, backup)
}

fn verify_and_complete(tx: &mut MigrationTransaction) {
    tx.advance(MigrationStage::RestoringMetadata).unwrap();
    tx.advance(MigrationStage::Verifying).unwrap();
    tx.confirm_verification(0, true).unwrap();
    tx.advance(MigrationStage::Completed).unwrap();
}

fn roundtrip_json(tx: &MigrationTransaction) -> MigrationTransaction {
    serde_json::from_slice(&serde_json::to_vec(tx).unwrap()).unwrap()
}

#[test]
fn migration_requires_a_confirmed_backup_before_unregister_and_verified_stopped_target_before_cleanup()
 {
    let mut tx = tx();
    tx.staging_archive = Some(r"D:\.wsldesktop-staging\backup.tar".into());
    tx.advance(MigrationStage::Exporting).unwrap();
    assert!(tx.advance(MigrationStage::Unregistering).is_err());
    assert_eq!(tx.stage, MigrationStage::Exporting);
    assert!(!tx.is_backup_removable());
    let backup = MigrationBackup::new(tx.staging_archive.clone().unwrap(), [1; 32], 4096).unwrap();
    tx.confirm_backup(backup).unwrap();
    for stage in [
        MigrationStage::Unregistering,
        MigrationStage::Importing,
        MigrationStage::RestoringMetadata,
        MigrationStage::Verifying,
    ] {
        tx.advance(stage).unwrap();
        assert!(!tx.is_backup_removable());
    }
    assert!(tx.confirm_verification(1000, true).is_err());
    assert!(tx.confirm_verification(0, false).is_err());
    assert!(tx.advance(MigrationStage::Completed).is_err());
    tx.confirm_verification(0, true).unwrap();
    tx.advance(MigrationStage::Completed).unwrap();
    assert!(tx.is_backup_removable());
}

#[test]
fn engine_selection_obeys_the_native_move_owner_fix_threshold() {
    for (ver, wsl_ver, expected) in [
        (WslVersion::Wsl2, "2.7.11", MigrationEngine::ExportImport),
        (WslVersion::Wsl2, "2.7.12", MigrationEngine::Native),
        (WslVersion::Wsl1, "3.0.5", MigrationEngine::ExportImport),
    ] {
        assert_eq!(MigrationEngine::select(ver, caps(wsl_ver)), expected);
    }
}

#[test]
fn recovery_reexports_an_existing_source_and_only_imports_from_a_valid_backup() {
    let mut tx = tx();
    tx.source_registry_id = Some("source-id".into());
    confirm_export(&mut tx, r"D:\.wsldesktop-staging\backup.tar", 1, 4096);
    tx.advance(MigrationStage::Unregistering).unwrap();
    let source = ubuntu(Some("source-id"), Some(r"C:\WSL\Ubuntu"));
    assert_eq!(
        tx.recovery_plan(&[source], true),
        MigrationRecoveryPlan::ExportBackup
    );
    assert_eq!(
        tx.recovery_plan(&[], true),
        MigrationRecoveryPlan::ImportTarget
    );
    assert_eq!(
        tx.recovery_plan(&[], false),
        MigrationRecoveryPlan::NeedsManualIntervention
    );
    tx.advance(MigrationStage::Importing).unwrap();
    tx.confirm_imported_target("target-id".into()).unwrap();
    let mut target = ubuntu(Some("target-id"), Some(r"D:\WSL\Ubuntu"));
    assert_eq!(
        tx.recovery_plan(&[target.clone()], true),
        MigrationRecoveryPlan::RestoreMetadata
    );
    target.registry_id = Some("unrelated-id".into());
    assert_eq!(
        tx.recovery_plan(&[target], true),
        MigrationRecoveryPlan::NeedsManualIntervention
    );
}

#[test]
fn resuming_export_retains_the_previous_snapshot_and_requires_a_new_confirmed_backup() {
    let mut tx = tx();
    let previous = confirm_export(&mut tx, r"D:\.wsldesktop-staging\old.tar", 1, 4096);
    tx.advance(MigrationStage::Unregistering).unwrap();
    tx.fail();
    tx.prepare_resume(MigrationRecoveryPlan::ExportBackup)
        .unwrap();
    tx.staging_archive = Some(r"D:\.wsldesktop-staging\new.tar".into());
    tx.advance(MigrationStage::Exporting).unwrap();
    assert!(tx.advance(MigrationStage::Unregistering).is_err());
    let next =
        MigrationBackup::new(r"D:\.wsldesktop-staging\new.tar".into(), [2; 32], 8192).unwrap();
    tx.confirm_backup(next).unwrap();
    tx.advance(MigrationStage::Unregistering).unwrap();
    assert_eq!(tx.retained_backups(), &[previous]);
    assert!(!tx.is_backup_removable());
}

#[test]
fn migration_space_plan_distinguishes_native_moves_shared_staging_and_separate_disks() {
    let same = MigrationSpacePlan::new(MigrationEngine::Native, 10 * GIB, true, false);
    assert_eq!(same.target_bytes(), 0);
    same.check(0, 0).unwrap();
    let cross = MigrationSpacePlan::new(MigrationEngine::Native, 10 * GIB, false, false);
    assert_eq!(cross.target_bytes(), 11 * GIB);
    assert!(cross.check(11 * GIB - 1, 0).is_err());
    assert_eq!(
        MigrationSpacePlan::new(MigrationEngine::ExportImport, 10 * GIB, false, false)
            .target_bytes(),
        22 * GIB
    );
    let sep = MigrationSpacePlan::new(MigrationEngine::ExportImport, 10 * GIB, false, true);
    assert_eq!(
        (sep.target_bytes(), sep.staging_bytes()),
        (11 * GIB, 11 * GIB)
    );
    assert!(sep.check(11 * GIB, 11 * GIB - 1).is_err());
    sep.check(11 * GIB, 11 * GIB).unwrap();
    assert_eq!(
        MigrationSpacePlan::new(MigrationEngine::ExportImport, u64::MAX, false, false)
            .target_bytes(),
        u64::MAX
    );
}

#[test]
fn rollback_keeps_the_confirmed_backup_and_requires_verification_at_the_original_path() {
    let (mut tx, backup) = tx_at_importing(Some("source-id"));
    tx.fail();
    assert!(tx.prepare_rollback(&[], false).is_err());
    tx.prepare_rollback(&[], true).unwrap();
    assert!(tx.is_rollback() && tx.target_path == tx.source_path);
    assert_eq!(tx.backup(), Some(&backup));
    assert!(!tx.is_backup_removable());
    verify_and_complete(&mut tx);
    assert!(tx.is_backup_removable());
}

#[test]
fn rollback_refuses_an_unrelated_registration_even_when_a_backup_is_valid() {
    let mut tx = tx();
    tx.source_registry_id = Some("source-id".into());
    let unrelated = ubuntu(Some("unrelated-id"), Some(r"C:\WSL\Ubuntu"));
    let original = tx.clone();
    assert!(tx.prepare_rollback(&[unrelated], true).is_err());
    assert_eq!(tx, original);
}

#[test]
fn interrupted_import_cannot_be_verified_or_rolled_back_without_a_successful_import_identity() {
    let (mut tx, backup) = tx_at_importing(None);
    let partial = ubuntu(Some("partial-target-id"), Some(r"D:\WSL\Ubuntu"));
    assert_eq!(
        tx.recovery_plan(std::slice::from_ref(&partial), true),
        MigrationRecoveryPlan::NeedsManualIntervention
    );
    assert!(tx.prepare_rollback(&[partial], true).is_err());
    assert_eq!(tx.backup(), Some(&backup));
    assert!(!tx.is_backup_removable());
}

#[test]
fn staging_rejects_source_and_target_descendants_but_allows_a_sibling_root() {
    let registered = [ubuntu(None, Some(r"C:\WSL\Ubuntu"))];
    let target = Path::new(r"D:\WSL\Ubuntu");
    for (staging, ok) in [
        (r"D:\WSL\Ubuntu", false),
        (r"D:\WSL\Ubuntu\backup", false),
        (r"C:\WSL\Ubuntu", false),
        (r"C:\WSL\Ubuntu\backup", false),
        (r"D:\WSL", true),
        (r"C:\WSL", true),
        (r"E:\backups", true),
    ] {
        assert_eq!(
            validate_staging_location(Path::new(staging), target, &registered).is_ok(),
            ok
        );
    }
}

#[test]
fn cleanup_recovery_never_reimports_a_missing_completed_target() {
    let (mut tx, _) = tx_at_importing(None);
    tx.confirm_imported_target("completed-target".into())
        .unwrap();
    verify_and_complete(&mut tx);
    tx.prepare_finalization().unwrap();
    tx.fail();
    assert_eq!(
        tx.recovery_plan(&[], true),
        MigrationRecoveryPlan::NeedsManualIntervention
    );
    assert!(
        tx.prepare_resume(MigrationRecoveryPlan::ImportTarget)
            .is_err()
    );
    assert!(!tx.is_backup_removable() && tx.backup().is_some());
}

fn advance_migration_model(
    tx: &mut MigrationTransaction,
    registered: &mut Vec<WslDistro>,
    ordinal: usize,
) {
    match tx.stage {
        MigrationStage::Prepared if tx.engine() == MigrationEngine::Native => {
            tx.advance(MigrationStage::Importing).unwrap();
            registered[0].base_path = Some(tx.target_path.clone());
        }
        MigrationStage::Prepared => {
            tx.staging_archive = Some(format!(r"D:\staging\copy-{ordinal}.tar").into());
            tx.advance(MigrationStage::Exporting).unwrap();
        }
        MigrationStage::Exporting => {
            let b =
                MigrationBackup::new(tx.staging_archive.clone().unwrap(), [1; 32], 4096).unwrap();
            tx.confirm_backup(b).unwrap();
            tx.advance(MigrationStage::Unregistering).unwrap();
        }
        MigrationStage::Unregistering => {
            registered.clear();
            tx.advance(MigrationStage::Importing).unwrap();
        }
        MigrationStage::Importing if tx.engine() == MigrationEngine::Native => {
            tx.advance(MigrationStage::Verifying).unwrap();
        }
        MigrationStage::Importing => {
            let id = format!("target-{ordinal}");
            let mut target = WslDistro::new(tx.destination_name(), tx.destination_version());
            target.base_path = Some(tx.target_path.clone());
            target.registry_id = Some(id.clone());
            *registered = vec![target];
            tx.confirm_imported_target(id).unwrap();
            tx.advance(MigrationStage::RestoringMetadata).unwrap();
        }
        MigrationStage::RestoringMetadata => tx.advance(MigrationStage::Verifying).unwrap(),
        MigrationStage::Verifying => {
            tx.confirm_verification(0, true).unwrap();
            tx.advance(MigrationStage::Completed).unwrap();
        }
        _ => {}
    }
}

proptest! {
    #[test]
    fn interruptions_at_every_stage_preserve_backup_and_reject_unverified_cleanup(
        attempts in prop::collection::vec(0u8..10, 0..80)
    ) {
        let stages = [
            MigrationStage::Prepared, MigrationStage::Exporting, MigrationStage::Unregistering,
            MigrationStage::Importing, MigrationStage::RestoringMetadata, MigrationStage::Verifying,
            MigrationStage::Completed,
        ];
        for checkpoint in 0..stages.len() {
            let mut tx = tx();
            tx.staging_archive = Some(r"D:\.wsldesktop-staging\backup.tar".into());
            for &stage in stages.iter().skip(1).take(checkpoint) {
                if stage == MigrationStage::Unregistering {
                    let b = MigrationBackup::new(tx.staging_archive.clone().unwrap(), [1; 32], 4096).unwrap();
                    tx.confirm_backup(b).unwrap();
                }
                if stage == MigrationStage::Completed { tx.confirm_verification(0, true).unwrap(); }
                tx.advance(stage).unwrap();
                tx.advance(stage).unwrap();
                if stage != MigrationStage::Completed { prop_assert!(!tx.is_backup_removable()); }
            }
            prop_assert_eq!(tx.stage, stages[checkpoint]);
            let backup = tx.backup().cloned();
            tx.fail();
            prop_assert_eq!(tx.failed_stage(), Some(stages[checkpoint]));
            for &attempt in &attempts {
                match attempt {
                    0..=6 => { let _ = tx.advance(stages[usize::from(attempt)]); }
                    7 => { let _ = tx.confirm_verification(0, true); }
                    8 => { let _ = tx.confirm_verification(1000, false); }
                    _ => tx.fail(),
                }
                prop_assert!(!tx.is_backup_removable());
                prop_assert_eq!(tx.backup().cloned(), backup.clone());
                prop_assert_eq!(&tx, &roundtrip_json(&tx));
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn generated_crash_resume_and_rollback_paths_reenter_every_stage(
        actions in prop::collection::vec(0u8..9, 1..40),
        rollback in any::<bool>(),
    ) {
        for checkpoint in 0..7 {
            let mut tx = tx();
            tx.source_registry_id = Some("source-id".into());
            let mut registered = vec![ubuntu(Some("source-id"), Some(r"C:\WSL\Ubuntu"))];
            for ordinal in 0..checkpoint { advance_migration_model(&mut tx, &mut registered, ordinal); }
            let mut backups: Vec<_> = tx.backup().cloned().into_iter().collect();
            if tx.stage == MigrationStage::Completed {
                tx.prepare_finalization().unwrap();
            } else {
                tx.fail();
                tx = roundtrip_json(&tx);
                if rollback {
                    tx.prepare_rollback(&registered, tx.backup().is_some()).unwrap();
                } else {
                    let plan = tx.recovery_plan(&registered, tx.backup().is_some());
                    tx.prepare_resume(plan).unwrap();
                }
            }
            prop_assert!(!tx.is_backup_removable());
            for (ix, &action) in actions.iter().enumerate() {
                if tx.stage == MigrationStage::Completed { tx.prepare_finalization().unwrap(); }
                if let Some(b) = tx.backup() && !backups.contains(b) { backups.push(b.clone()); }
                match action {
                    0..=3 => advance_migration_model(&mut tx, &mut registered, 100 + ix),
                    4 => {
                        tx.fail();
                        let plan = tx.recovery_plan(&registered, tx.backup().is_some());
                        if plan == MigrationRecoveryPlan::NeedsManualIntervention {
                            prop_assert!(!tx.is_backup_removable());
                            break;
                        }
                        tx.prepare_resume(plan).unwrap();
                        prop_assert!(!tx.is_backup_removable());
                    }
                    5 => { prop_assert!(tx.confirm_verification(1000, true).is_err()); prop_assert!(!tx.is_backup_removable()); }
                    6 => { prop_assert!(tx.confirm_verification(0, false).is_err()); prop_assert!(!tx.is_backup_removable()); }
                    7 => tx.advance(tx.stage).unwrap(),
                    _ => tx = roundtrip_json(&tx),
                }
                for b in &backups {
                    prop_assert!(tx.backup() == Some(b) || tx.retained_backups().contains(b));
                }
                if tx.stage != MigrationStage::Completed { prop_assert!(!tx.is_backup_removable()); }
            }
        }
    }
}
