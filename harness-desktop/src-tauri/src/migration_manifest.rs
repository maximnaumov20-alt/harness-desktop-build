//! Versioned, integrity-checked description of the files participating in a DB migration.
//!
//! This module deliberately does not perform filesystem operations. It defines the
//! manifest format and validates its invariants before a separately reviewed durable
//! storage layer is added. A valid digest detects accidental corruption; it is not
//! authentication and does not protect against a malicious rewrite.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

const MANIFEST_VERSION: u32 = 1;
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const SHA256_HEX_LENGTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactRole {
    PlaintextSource,
    PlaintextBackup,
    EncryptedStaging,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationArtifact {
    pub role: ArtifactRole,
    /// Absolute, canonical path captured after the artifact has been created.
    pub canonical_path: String,
    pub byte_len: u64,
    /// SHA-256 of the closed, checkpointed database file.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationManifest {
    pub version: u32,
    /// Lowercase 32-character hexadecimal migration identifier.
    pub migration_id: String,
    pub source: MigrationArtifact,
    pub backup: MigrationArtifact,
    pub staging: MigrationArtifact,
    /// SHA-256 over the canonical JSON encoding of all fields above except digest.
    pub digest: String,
}

#[derive(Debug, Serialize)]
struct ManifestPayload<'a> {
    version: u32,
    migration_id: &'a str,
    source: &'a MigrationArtifact,
    backup: &'a MigrationArtifact,
    staging: &'a MigrationArtifact,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    InvalidVersion(u32),
    InvalidMigrationId,
    InvalidArtifactRole,
    InvalidPath(String),
    DuplicatePath,
    InvalidLength,
    InvalidHash,
    DigestMismatch,
    TooLarge,
    Encoding(String),
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidVersion(version) => {
                write!(formatter, "неподдерживаемая версия manifest: {version}")
            }
            Self::InvalidMigrationId => formatter.write_str("некорректный идентификатор миграции"),
            Self::InvalidArtifactRole => formatter.write_str("неверная роль артефакта миграции"),
            Self::InvalidPath(path) => write!(formatter, "некорректный путь артефакта: {path}"),
            Self::DuplicatePath => {
                formatter.write_str("пути артефактов миграции должны различаться")
            }
            Self::InvalidLength => formatter.write_str("пустой или недопустимый размер артефакта"),
            Self::InvalidHash => formatter
                .write_str("контрольная сумма должна содержать 64 hex-символа в нижнем регистре"),
            Self::DigestMismatch => formatter.write_str("контрольная сумма manifest не совпадает"),
            Self::TooLarge => formatter.write_str("размер manifest превышает допустимый предел"),
            Self::Encoding(error) => write!(formatter, "ошибка кодирования manifest: {error}"),
        }
    }
}

impl std::error::Error for ManifestError {}

impl MigrationManifest {
    pub fn new(
        migration_id: String,
        source: MigrationArtifact,
        backup: MigrationArtifact,
        staging: MigrationArtifact,
    ) -> Result<Self, ManifestError> {
        let mut manifest = Self {
            version: MANIFEST_VERSION,
            migration_id,
            source,
            backup,
            staging,
            digest: String::new(),
        };
        manifest.validate_fields()?;
        manifest.digest = manifest.calculate_digest()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        self.validate_fields()?;
        if self.digest != self.calculate_digest()? {
            return Err(ManifestError::DigestMismatch);
        }
        Ok(())
    }

    /// Encode a validated manifest. The result is bounded for safe startup parsing.
    pub fn to_bytes(&self) -> Result<Vec<u8>, ManifestError> {
        self.validate()?;
        let bytes =
            serde_json::to_vec(self).map_err(|error| ManifestError::Encoding(error.to_string()))?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge);
        }
        Ok(bytes)
    }

    /// Decode and validate an untrusted manifest without touching referenced paths.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge);
        }
        let manifest: Self = serde_json::from_slice(bytes)
            .map_err(|error| ManifestError::Encoding(error.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate_fields(&self) -> Result<(), ManifestError> {
        if self.version != MANIFEST_VERSION {
            return Err(ManifestError::InvalidVersion(self.version));
        }
        if self.migration_id.len() != 32
            || !self
                .migration_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(ManifestError::InvalidMigrationId);
        }

        for (artifact, expected_role) in [
            (&self.source, ArtifactRole::PlaintextSource),
            (&self.backup, ArtifactRole::PlaintextBackup),
            (&self.staging, ArtifactRole::EncryptedStaging),
        ] {
            if artifact.role != expected_role {
                return Err(ManifestError::InvalidArtifactRole);
            }
            let path = Path::new(&artifact.canonical_path);
            if !path.is_absolute()
                || path.to_str().is_none()
                || artifact.canonical_path.is_empty()
                || artifact.canonical_path.contains('\0')
            {
                return Err(ManifestError::InvalidPath(artifact.canonical_path.clone()));
            }
            if artifact.byte_len == 0 {
                return Err(ManifestError::InvalidLength);
            }
            validate_hash(&artifact.sha256)?;
        }

        if self.source.canonical_path == self.backup.canonical_path
            || self.source.canonical_path == self.staging.canonical_path
            || self.backup.canonical_path == self.staging.canonical_path
        {
            return Err(ManifestError::DuplicatePath);
        }
        let source_parent = Path::new(&self.source.canonical_path).parent();
        if source_parent != Path::new(&self.backup.canonical_path).parent()
            || source_parent != Path::new(&self.staging.canonical_path).parent()
        {
            return Err(ManifestError::InvalidPath(
                "артефакты должны находиться в одном каталоге".to_string(),
            ));
        }
        Ok(())
    }

    fn calculate_digest(&self) -> Result<String, ManifestError> {
        let payload = ManifestPayload {
            version: self.version,
            migration_id: &self.migration_id,
            source: &self.source,
            backup: &self.backup,
            staging: &self.staging,
        };
        let encoded = serde_json::to_vec(&payload)
            .map_err(|error| ManifestError::Encoding(error.to_string()))?;
        Ok(hex_digest(&encoded))
    }
}

fn validate_hash(value: &str) -> Result<(), ManifestError> {
    if value.len() != SHA256_HEX_LENGTH
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ManifestError::InvalidHash);
    }
    Ok(())
}

fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut encoded = String::with_capacity(SHA256_HEX_LENGTH);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact(role: ArtifactRole, path: &str, content: &[u8]) -> MigrationArtifact {
        MigrationArtifact {
            role,
            canonical_path: path.to_string(),
            byte_len: content.len() as u64,
            sha256: hex_digest(content),
        }
    }

    fn manifest() -> MigrationManifest {
        MigrationManifest::new(
            "0123456789abcdef0123456789abcdef".to_string(),
            artifact(
                ArtifactRole::PlaintextSource,
                "C:/Harness/db.sqlite",
                b"source",
            ),
            artifact(
                ArtifactRole::PlaintextBackup,
                "C:/Harness/db.backup",
                b"backup",
            ),
            artifact(
                ArtifactRole::EncryptedStaging,
                "C:/Harness/db.staging",
                b"ciphertext",
            ),
        )
        .expect("valid manifest")
    }

    #[test]
    fn manifest_round_trips_and_validates_digest() {
        let expected = manifest();
        let encoded = expected.to_bytes().expect("encode");
        let decoded = MigrationManifest::from_bytes(&encoded).expect("decode");
        assert_eq!(decoded, expected);
    }

    #[test]
    fn altered_payload_is_rejected() {
        let mut value = manifest();
        value.backup.byte_len += 1;
        assert_eq!(value.validate(), Err(ManifestError::DigestMismatch));
    }

    #[test]
    fn wrong_version_is_rejected() {
        let mut value = manifest();
        value.version += 1;
        assert_eq!(value.validate(), Err(ManifestError::InvalidVersion(2)));
    }

    #[test]
    fn migration_id_must_be_lowercase_hex() {
        let mut value = manifest();
        value.migration_id = "G123456789abcdef0123456789abcdef".to_string();
        assert_eq!(value.validate(), Err(ManifestError::InvalidMigrationId));
    }

    #[test]
    fn artifact_roles_cannot_be_swapped() {
        let mut value = manifest();
        value.staging.role = ArtifactRole::PlaintextBackup;
        assert_eq!(value.validate(), Err(ManifestError::InvalidArtifactRole));
    }

    #[test]
    fn artifact_paths_must_be_absolute_and_unique() {
        let mut value = manifest();
        value.source.canonical_path = "relative/db.sqlite".to_string();
        assert!(matches!(
            value.validate(),
            Err(ManifestError::InvalidPath(_))
        ));

        let mut value = manifest();
        value.backup.canonical_path = value.source.canonical_path.clone();
        assert_eq!(value.validate(), Err(ManifestError::DuplicatePath));
    }

    #[test]
    fn artifacts_must_share_a_parent_directory() {
        let mut value = manifest();
        value.staging.canonical_path = "C:/Other/db.staging".to_string();
        assert!(matches!(
            value.validate(),
            Err(ManifestError::InvalidPath(_))
        ));
    }

    #[test]
    fn empty_artifacts_and_malformed_hashes_are_rejected() {
        let mut value = manifest();
        value.source.byte_len = 0;
        assert_eq!(value.validate(), Err(ManifestError::InvalidLength));

        let mut value = manifest();
        value.backup.sha256 = "not-a-hash".to_string();
        assert_eq!(value.validate(), Err(ManifestError::InvalidHash));
    }

    #[test]
    fn oversized_input_is_rejected_before_json_parsing() {
        let bytes = vec![b' '; MAX_MANIFEST_BYTES + 1];
        assert_eq!(
            MigrationManifest::from_bytes(&bytes),
            Err(ManifestError::TooLarge)
        );
    }

    #[test]
    fn digest_is_stable_for_identical_payloads() {
        assert_eq!(manifest().digest, manifest().digest);
    }
}
