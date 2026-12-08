//! Conservative, read-only decision logic for interrupted database migrations.
//!
//! This module classifies an observed set of artifacts against the durable journal
//! phase. It never opens, renames, replaces, or deletes files and must not be treated
//! as a production cutover or recovery executor.

use crate::migration_journal::MigrationPhase;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactStatus {
    Missing,
    VerifiedPlaintext,
    VerifiedEncrypted,
    Invalid,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoverySnapshot {
    pub phase: MigrationPhase,
    pub production: ArtifactStatus,
    pub backup: ArtifactStatus,
    pub staging: ArtifactStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryDecision {
    MigrationComplete,
    RollbackComplete,
    SafeToAbortBeforeCutover,
    RecommendVerifyEncryptedProduction,
    KeepPlaintextAndMarkRolledBack,
    RequireManualIntervention,
}

/// Return a conservative recommendation for an observed migration state.
///
/// Any unknown/invalid artifact state is escalated. The returned decision is
/// advisory only: callers must not infer permission to mutate database files.
pub fn decide_recovery(snapshot: RecoverySnapshot) -> RecoveryDecision {
    use ArtifactStatus as A;
    use MigrationPhase as P;
    use RecoveryDecision as D;

    let RecoverySnapshot {
        phase,
        production,
        backup,
        staging,
    } = snapshot;

    if [production, backup, staging]
        .iter()
        .any(|status| matches!(status, A::Invalid | A::Unknown))
    {
        return D::RequireManualIntervention;
    }

    match phase {
        P::Prepared => {
            if production == A::VerifiedPlaintext
                && backup == A::VerifiedPlaintext
                && matches!(staging, A::Missing | A::VerifiedEncrypted)
            {
                D::SafeToAbortBeforeCutover
            } else {
                D::RequireManualIntervention
            }
        }
        // The journal says cutover may have started. Even apparently valid
        // artifacts are insufficient to prove which rename/flush reached disk.
        P::CutoverStarted => D::RequireManualIntervention,
        P::Switched | P::RecoveryRequired => {
            if production == A::VerifiedEncrypted
                && backup == A::VerifiedPlaintext
                && matches!(staging, A::Missing | A::VerifiedEncrypted)
            {
                D::RecommendVerifyEncryptedProduction
            } else if production == A::VerifiedPlaintext
                && backup == A::VerifiedPlaintext
                && matches!(staging, A::Missing | A::VerifiedEncrypted)
            {
                D::KeepPlaintextAndMarkRolledBack
            } else {
                D::RequireManualIntervention
            }
        }
        P::Verified => {
            if production == A::VerifiedEncrypted
                && backup == A::VerifiedPlaintext
                && matches!(staging, A::Missing | A::VerifiedEncrypted)
            {
                D::MigrationComplete
            } else {
                D::RequireManualIntervention
            }
        }
        P::RollbackStarted => {
            if production == A::VerifiedPlaintext
                && backup == A::VerifiedPlaintext
                && matches!(staging, A::Missing | A::VerifiedEncrypted)
            {
                D::KeepPlaintextAndMarkRolledBack
            } else {
                D::RequireManualIntervention
            }
        }
        P::RolledBack => {
            // A terminal journal phase is not enough by itself: all retained
            // artifacts must still match the completed rollback layout.
            if production == A::VerifiedPlaintext
                && backup == A::VerifiedPlaintext
                && matches!(staging, A::Missing | A::VerifiedEncrypted)
            {
                D::RollbackComplete
            } else {
                D::RequireManualIntervention
            }
        }
        P::Aborted => {
            // Aborted is only valid before cutover. The operation may have
            // stopped before creating a backup, so a verified plaintext
            // production database with no migration artifacts is also safe.
            // A leftover staging file or an unexpected backup format still
            // requires manual review.
            if production == A::VerifiedPlaintext
                && matches!(backup, A::Missing | A::VerifiedPlaintext)
                && staging == A::Missing
            {
                D::SafeToAbortBeforeCutover
            } else {
                D::RequireManualIntervention
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(
        phase: MigrationPhase,
        production: ArtifactStatus,
        backup: ArtifactStatus,
        staging: ArtifactStatus,
    ) -> RecoverySnapshot {
        RecoverySnapshot {
            phase,
            production,
            backup,
            staging,
        }
    }

    #[test]
    fn prepared_plaintext_database_can_be_aborted_without_file_mutation() {
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Prepared,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::SafeToAbortBeforeCutover
        );
    }

    #[test]
    fn prepared_with_verified_staging_is_still_only_advisory() {
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Prepared,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::VerifiedEncrypted,
            )),
            RecoveryDecision::SafeToAbortBeforeCutover
        );
    }

    #[test]
    fn cutover_started_always_requires_manual_review() {
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::CutoverStarted,
                ArtifactStatus::VerifiedEncrypted,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::VerifiedEncrypted,
            )),
            RecoveryDecision::RequireManualIntervention
        );
    }

    #[test]
    fn switched_encrypted_production_requires_fresh_verification() {
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Switched,
                ArtifactStatus::VerifiedEncrypted,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::RecommendVerifyEncryptedProduction
        );
    }

    #[test]
    fn recovery_required_with_plaintext_production_preserves_plaintext_candidate() {
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::RecoveryRequired,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::KeepPlaintextAndMarkRolledBack
        );
    }

    #[test]
    fn verified_phase_requires_encrypted_production_and_plaintext_backup() {
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Verified,
                ArtifactStatus::VerifiedEncrypted,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::MigrationComplete
        );
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Verified,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::RequireManualIntervention
        );
    }

    #[test]
    fn rollback_started_with_verified_plaintext_is_not_auto_executed() {
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::RollbackStarted,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::KeepPlaintextAndMarkRolledBack
        );
    }

    #[test]
    fn terminal_phases_require_expected_production_format() {
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::RolledBack,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::RollbackComplete
        );
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Aborted,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::SafeToAbortBeforeCutover
        );
    }

    #[test]
    fn unknown_or_invalid_artifacts_always_escalate_in_every_position() {
        let phases = [
            MigrationPhase::Prepared,
            MigrationPhase::CutoverStarted,
            MigrationPhase::Switched,
            MigrationPhase::Verified,
            MigrationPhase::RollbackStarted,
            MigrationPhase::RolledBack,
            MigrationPhase::Aborted,
            MigrationPhase::RecoveryRequired,
        ];
        for status in [ArtifactStatus::Unknown, ArtifactStatus::Invalid] {
            for phase in phases {
                for position in 0..3 {
                    let mut artifacts = [
                        ArtifactStatus::VerifiedPlaintext,
                        ArtifactStatus::VerifiedPlaintext,
                        ArtifactStatus::Missing,
                    ];
                    artifacts[position] = status;
                    assert_eq!(
                        decide_recovery(snapshot(phase, artifacts[0], artifacts[1], artifacts[2],)),
                        RecoveryDecision::RequireManualIntervention,
                        "phase {phase:?}, artifact position {position}, status {status:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn terminal_phases_reject_inconsistent_backup_or_staging() {
        for phase in [MigrationPhase::RolledBack] {
            for (backup, staging) in [
                (ArtifactStatus::Missing, ArtifactStatus::Missing),
                (ArtifactStatus::VerifiedEncrypted, ArtifactStatus::Missing),
                (
                    ArtifactStatus::VerifiedPlaintext,
                    ArtifactStatus::VerifiedPlaintext,
                ),
            ] {
                assert_eq!(
                    decide_recovery(snapshot(
                        phase,
                        ArtifactStatus::VerifiedPlaintext,
                        backup,
                        staging,
                    )),
                    RecoveryDecision::RequireManualIntervention,
                    "phase {phase:?}, backup {backup:?}, staging {staging:?}"
                );
            }
        }
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Aborted,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::SafeToAbortBeforeCutover
        );
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Aborted,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
                ArtifactStatus::VerifiedEncrypted,
            )),
            RecoveryDecision::RequireManualIntervention
        );
    }

    #[test]
    fn incompatible_artifact_combinations_escalate() {
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Switched,
                ArtifactStatus::Missing,
                ArtifactStatus::VerifiedPlaintext,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::RequireManualIntervention
        );
        assert_eq!(
            decide_recovery(snapshot(
                MigrationPhase::Verified,
                ArtifactStatus::VerifiedEncrypted,
                ArtifactStatus::Missing,
                ArtifactStatus::Missing,
            )),
            RecoveryDecision::RequireManualIntervention
        );
    }
}
