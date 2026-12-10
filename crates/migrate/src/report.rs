//! The migration report: what was found, copied, checked and extracted, with every warning. It holds names, counts,
//! sizes and hashes, never a secret or a stored value. Saved as `migration/report.json` and `migration/report.txt`
//! (one report per run, the last one wins; each run's report also stays in the journal).
use std::collections::BTreeMap;

use crate::browser_profiles::PartitionSummary;
use crate::fsutil::RelPath;
use crate::inventory::Category;
use crate::renderer::{BackdropsResult, LocalStorageResult};
use crate::secrets::SecretsCheck;
use crate::sqlite_check::DbCheck;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Totals {
    pub files: u64,
    pub bytes: u64,
}

impl Totals {
    pub fn add(&mut self, bytes: u64) {
        self.files += 1;
        self.bytes += bytes;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Inventory {
    pub categories: BTreeMap<Category, Totals>,
    /// Each entry at the top of the data folder: its category and totals.
    pub entries: BTreeMap<String, (Category, Totals)>,
    /// Entries that could not be read or are not regular files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CopySummary {
    /// "snapshot" (in-place mode, rollback copy) or "copy" (copy mode, the new data folder).
    pub kind: String,
    pub target: String,
    pub planned: Totals,
    pub verified: Totals,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failed: BTreeMap<RelPath, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    /// Why the copy was not made (free space), when it was not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_made: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DatabaseEntry {
    pub file: RelPath,
    pub source: DbCheck,
    /// Copy mode: the check of the copy (its row counts must equal the source's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<DbCheck>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub id: String,
    pub mode: String,
    pub source: String,
    pub target: String,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
    /// A later run, made because the Electron app was used again after the run with this id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inventory: Option<Inventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<CopySummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub databases: Vec<DatabaseEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<SecretsCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_storage: Option<LocalStorageResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrops: Option<BackdropsResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub browser_partitions: Vec<PartitionSummary>,
    /// Things the user or support should know; the migration still finished.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Data that did not carry over (copy mode: files that are not in the new folder).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

impl Report {
    /// True when nothing was lost (warnings are allowed).
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// A short text for the log and `report.txt`.
    pub fn text(&self) -> String {
        let mut out = Vec::new();
        out.push(format!("Migration {} ({}): {}", self.id, self.mode, if self.ok() { "complete" } else { "complete with errors" }));
        out.push(format!("From: {}", self.source));
        out.push(format!("Data folder: {}", self.target));
        if let Some(id) = &self.follow_up_of {
            out.push(format!("Follow-up of {id}: the Electron app was used again after that run."));
        }
        if let Some(inventory) = &self.inventory {
            for (category, totals) in &inventory.categories {
                let name = serde_json::to_value(category).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
                out.push(format!("  {name}: {} files, {}", totals.files, mib(totals.bytes)));
            }
        }
        if let Some(copy) = &self.copy {
            match &copy.not_made {
                Some(reason) => out.push(format!("No {}: {reason}", copy.kind)),
                None => out.push(format!(
                    "{}: {} of {} files verified ({} of {}), {} failed",
                    copy.kind,
                    copy.verified.files,
                    copy.planned.files,
                    mib(copy.verified.bytes),
                    mib(copy.planned.bytes),
                    copy.failed.len()
                )),
            }
        }
        for db in &self.databases {
            out.push(format!(
                "Database {}: {} (user_version {}, {} tables, {} rows)",
                db.file.as_str(),
                db.source.quick_check,
                db.source.user_version,
                db.source.tables.len(),
                db.source.rows()
            ));
        }
        if let Some(secrets) = &self.secrets {
            out.push(format!("Sealed values: {} found, {} open with the reused keys", secrets.sealed(), secrets.opened()));
        }
        if let Some(local) = &self.local_storage {
            out.push(format!(
                "localStorage of {}: {} keys ({} user content keys) extracted",
                local.origin,
                local.keys,
                local.user_content_keys.len()
            ));
        }
        if let Some(backdrops) = &self.backdrops {
            out.push(format!("Backdrops: {} of {} extracted ({})", backdrops.extracted, backdrops.found, mib(backdrops.bytes)));
        }
        if !self.browser_partitions.is_empty() {
            let cookies: u32 = self.browser_partitions.iter().map(|p| p.cookie_rows).sum();
            out.push(format!("Browser partitions: {} ({} cookies), kept in place", self.browser_partitions.len(), cookies));
        }
        for warning in &self.warnings {
            out.push(format!("Warning: {warning}"));
        }
        for error in &self.errors {
            out.push(format!("Error: {error}"));
        }
        out.join("\n") + "\n"
    }
}
