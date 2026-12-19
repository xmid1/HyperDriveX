#![allow(clippy::unwrap_used)]

use hyperdrive_encryption::{
    EncryptionMigrationAction, EncryptionMigrationController, EncryptionMigrationError,
    EncryptionMigrationPhase, EncryptionMode,
};

#[test]
fn enabling_encryption_runs_full_migration_sequence() {
    let mut controller = EncryptionMigrationController::new(EncryptionMode::Plaintext).unwrap();
    assert!(controller.io_allowed());
    assert_eq!(
        controller
            .start_toggle(EncryptionMode::Encrypted { epoch: 1 })
            .unwrap(),
        vec![EncryptionMigrationAction::StopNewIo]
    );
    assert!(!controller.io_allowed());
    assert_eq!(controller.phase(), EncryptionMigrationPhase::Suspending);
    assert_eq!(
        controller.target(),
        Some(EncryptionMode::Encrypted { epoch: 1 })
    );
    assert_eq!(
        controller.on_io_drained().unwrap(),
        vec![EncryptionMigrationAction::CreateEpoch { epoch: 1 }]
    );
    assert_eq!(controller.phase(), EncryptionMigrationPhase::Preparing);
    assert_eq!(
        controller.on_epoch_ready().unwrap(),
        vec![EncryptionMigrationAction::RewriteBlocks {
            target: EncryptionMode::Encrypted { epoch: 1 }
        }]
    );
    assert_eq!(controller.phase(), EncryptionMigrationPhase::Rewriting);
    assert_eq!(
        controller.on_rewrite_complete().unwrap(),
        vec![EncryptionMigrationAction::VerifyBlocks {
            target: EncryptionMode::Encrypted { epoch: 1 }
        }]
    );
    assert_eq!(controller.phase(), EncryptionMigrationPhase::Verifying);
    assert_eq!(
        controller.on_verified().unwrap(),
        vec![EncryptionMigrationAction::ActivateMode {
            mode: EncryptionMode::Encrypted { epoch: 1 }
        }]
    );
    assert_eq!(controller.phase(), EncryptionMigrationPhase::Activating);
    assert_eq!(
        controller.on_activated().unwrap(),
        vec![EncryptionMigrationAction::ResumeIo]
    );
    assert_eq!(controller.mode(), EncryptionMode::Encrypted { epoch: 1 });
    assert_eq!(controller.phase(), EncryptionMigrationPhase::Active);
    assert_eq!(controller.target(), None);
    assert!(controller.io_allowed());
}

#[test]
fn disabling_encryption_skips_epoch_creation() {
    let mut controller =
        EncryptionMigrationController::new(EncryptionMode::Encrypted { epoch: 1 }).unwrap();
    assert_eq!(
        controller.start_toggle(EncryptionMode::Plaintext).unwrap(),
        vec![EncryptionMigrationAction::StopNewIo]
    );
    assert_eq!(
        controller.on_io_drained().unwrap(),
        vec![EncryptionMigrationAction::RewriteBlocks {
            target: EncryptionMode::Plaintext
        }]
    );
    assert_eq!(controller.phase(), EncryptionMigrationPhase::Rewriting);
    assert_eq!(
        controller.on_rewrite_complete().unwrap(),
        vec![EncryptionMigrationAction::VerifyBlocks {
            target: EncryptionMode::Plaintext
        }]
    );
    assert_eq!(
        controller.on_verified().unwrap(),
        vec![EncryptionMigrationAction::ActivateMode {
            mode: EncryptionMode::Plaintext
        }]
    );
    assert_eq!(
        controller.on_activated().unwrap(),
        vec![EncryptionMigrationAction::ResumeIo]
    );
    assert_eq!(controller.mode(), EncryptionMode::Plaintext);
    assert!(controller.io_allowed());
}

#[test]
fn failed_migration_rolls_back_to_original_mode() {
    let mut controller =
        EncryptionMigrationController::new(EncryptionMode::Encrypted { epoch: 1 }).unwrap();
    controller
        .start_toggle(EncryptionMode::Encrypted { epoch: 2 })
        .unwrap();
    assert_eq!(
        controller.on_io_drained().unwrap(),
        vec![EncryptionMigrationAction::CreateEpoch { epoch: 2 }]
    );
    controller.on_epoch_ready().unwrap();
    assert_eq!(
        controller.on_failed().unwrap(),
        vec![EncryptionMigrationAction::RollbackTo {
            mode: EncryptionMode::Encrypted { epoch: 1 }
        }]
    );
    assert_eq!(controller.phase(), EncryptionMigrationPhase::RollingBack);
    assert!(!controller.io_allowed());
    assert_eq!(
        controller.on_rollback_complete().unwrap(),
        vec![EncryptionMigrationAction::ResumeIo]
    );
    assert_eq!(controller.phase(), EncryptionMigrationPhase::Active);
    assert_eq!(controller.mode(), EncryptionMode::Encrypted { epoch: 1 });
    assert_eq!(controller.target(), None);
    assert!(controller.io_allowed());
}

#[test]
fn invalid_transitions_and_targets_are_rejected() {
    assert!(matches!(
        EncryptionMigrationController::new(EncryptionMode::Encrypted { epoch: 0 }),
        Err(EncryptionMigrationError::InvalidTarget(_))
    ));

    let mut controller = EncryptionMigrationController::new(EncryptionMode::Plaintext).unwrap();
    assert!(matches!(
        controller.on_io_drained(),
        Err(EncryptionMigrationError::InvalidTransition(_))
    ));
    assert!(matches!(
        controller.start_toggle(EncryptionMode::Plaintext),
        Err(EncryptionMigrationError::InvalidTarget(_))
    ));
    controller
        .start_toggle(EncryptionMode::Encrypted { epoch: 1 })
        .unwrap();
    assert!(matches!(
        controller.start_toggle(EncryptionMode::Encrypted { epoch: 2 }),
        Err(EncryptionMigrationError::InvalidTransition(_))
    ));
    assert!(matches!(
        controller.on_epoch_ready(),
        Err(EncryptionMigrationError::InvalidTransition(_))
    ));
    assert!(matches!(controller.on_failed().map(|_| ()), Ok(())));
    assert!(matches!(
        controller.on_failed(),
        Err(EncryptionMigrationError::InvalidTransition(_))
    ));

    let mut encrypted =
        EncryptionMigrationController::new(EncryptionMode::Encrypted { epoch: 2 }).unwrap();
    assert!(matches!(
        encrypted.start_toggle(EncryptionMode::Encrypted { epoch: 2 }),
        Err(EncryptionMigrationError::InvalidTarget(_))
    ));
    assert!(matches!(
        encrypted.start_toggle(EncryptionMode::Encrypted { epoch: 1 }),
        Err(EncryptionMigrationError::InvalidTarget(_))
    ));
}
