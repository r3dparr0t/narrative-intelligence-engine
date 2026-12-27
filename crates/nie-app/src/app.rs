use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use nie_domain::{DecodedSource, ParsedDocument, RevisionStatus, SourceRootId};
use nie_ingest::{
    match_identity, parse, scan_with, Control, FileContent, Flow, IdentityConfig, IdentityError,
    KnownDocument, KnownRevision, NoControl, ParseError, ParserConfig, Phase, PreviousState,
    ScanConfig, ScanError, ScanIssue, ScanOutcome,
};
use nie_storage::{
    NewDocumentRecord, ObservationRecord, ParseRecord, Reactivation, RenameRecord, RevisionPayload,
    RevisionRecord, ScanCommit, Store, StoreError, StoredRoot, TombstoneRecord,
};

use crate::clock::{Clock, SystemClock};
use crate::ids::{AppIds, RandomIds};

/// What the scanner is allowed to read. Mirrors the scanner's configuration without a root.
#[derive(Debug, Clone)]
pub struct ScanSettings {
    /// File extensions to scan (case-insensitive, without the dot). Milestone 0: `md`.
    pub include_extensions: Vec<String>,
    /// Size cap in bytes (DEC-005). Milestone 0: 16 MiB.
    pub max_file_size: u64,
    /// Directory names to skip at any depth.
    pub ignore: Vec<String>,
}

impl Default for ScanSettings {
    fn default() -> Self {
        Self {
            include_extensions: vec!["md".to_string()],
            max_file_size: 16 * 1024 * 1024,
            ignore: vec![".git".into(), ".obsidian".into(), ".trash".into()],
        }
    }
}

/// How the application is set up.
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// NIE's own data directory. Must be outside every vault (SOURCE_CONTRACT R2).
    pub data_dir: PathBuf,
    /// Parser configuration.
    pub parser: ParserConfig,
    /// Scanner settings.
    pub scan: ScanSettings,
}

impl AppConfig {
    /// Defaults for Milestone 0, with the given data directory.
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            parser: ParserConfig::default(),
            scan: ScanSettings::default(),
        }
    }
}

/// What one ingest did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IngestReport {
    /// Id of the stored scan run.
    pub scan_id: i64,
    /// Files seen and logged as observations.
    pub files_seen: usize,
    /// Documents seen for the first time.
    pub created: usize,
    /// Known documents with new bytes.
    pub new_revisions: usize,
    /// Known documents whose bytes returned to an earlier revision.
    pub reactivated_revisions: usize,
    /// Unique-hash renames.
    pub renames: usize,
    /// Documents observed absent.
    pub tombstones: usize,
    /// Continuity hypotheses proposed.
    pub hypotheses: usize,
    /// Story-membership candidates newly proposed after this ingest (DEC-022).
    pub membership_candidates: usize,
    /// New revisions stored without a parse because they are not valid UTF-8 or are binary.
    pub unparsed_revisions: usize,
    /// New revisions that are above the size cap (hash only).
    pub oversized_revisions: usize,
    /// Paths the scan could not observe (nothing there was tombstoned).
    pub unobserved_scopes: usize,
    /// Scan issues, as text.
    pub issues: Vec<String>,
}

/// Why an application operation failed.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// The scan failed as a whole.
    #[error("scan failed: {0}")]
    Scan(#[from] ScanError),
    /// Identity matching refused its input.
    #[error("identity matching failed: {0}")]
    Identity(#[from] IdentityError),
    /// The parser failed (a bug; reported, never a panic).
    #[error("parsing failed: {0}")]
    Parse(#[from] ParseError),
    /// The store refused something.
    #[error("storage failed: {0}")]
    Store(#[from] StoreError),
    /// Building the search index failed.
    #[error("search failed: {0}")]
    Search(#[from] nie_search::SearchError),
    /// A story record could not be built (empty label, anonymous judgement, ...).
    #[error("story refused: {0}")]
    Story(#[from] nie_domain::StoryError),
    /// An entity or relation record could not be built (empty name or predicate, ...).
    #[error("entity refused: {0}")]
    Entity(#[from] nie_domain::EntityError),
    /// No vault is registered with this id.
    #[error("no vault is registered with id {0}")]
    UnknownVault(SourceRootId),
    /// The job was stopped on request. Nothing was saved: the store is exactly as it was.
    #[error("the job was stopped; nothing was changed")]
    Stopped,
    /// This folder is already registered.
    #[error("this folder is already registered as vault {0}")]
    VaultAlreadyRegistered(SourceRootId),
    /// The path is not an existing directory.
    #[error("not a directory: {0}")]
    NotADirectory(PathBuf),
    /// The path cannot be stored as text.
    #[error("the path is not valid UTF-8: {0}")]
    NonUtf8Path(PathBuf),
    /// A filesystem error.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Where it happened.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
}

impl AppError {
    /// The refusal was because the folder overlaps NIE's own data directory (contract R2).
    pub fn is_vault_overlap(&self) -> bool {
        matches!(self, AppError::Store(StoreError::VaultOverlap { .. }))
    }
}

/// The application: a store plus the operations that connect scanning, identity, parsing
/// and storage.
pub struct App {
    store: Store,
    clock: Box<dyn Clock>,
    ids: Box<dyn AppIds>,
    config: AppConfig,
}

fn to_millis(time: Option<SystemTime>) -> Option<i64> {
    time.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
}

fn describe(issue: &ScanIssue) -> String {
    match issue {
        ScanIssue::TooLarge { path, size, limit } => {
            format!("too large: {path} ({size} bytes, limit {limit}); only its hash is kept")
        }
        ScanIssue::Unreadable { path, message } => format!("unreadable: {path}: {message}"),
        ScanIssue::SymlinkSkipped { path, target } => {
            format!("symlink skipped: {path} -> {}", target.display())
        }
        ScanIssue::NonUtf8Name { lossy } => format!("name is not valid UTF-8: {lossy}"),
        ScanIssue::InvalidName { lossy, reason } => format!("invalid name: {lossy}: {reason}"),
    }
}

/// How a revision's content is stored, with its parse when it has one.
enum Prepared {
    Parsed(RevisionPayload, Box<ParsedDocument>),
    Unparsed(RevisionPayload),
    Oversized(RevisionPayload),
}

/// Decide what to store for a file's content: decode and parse it, keep undecodable bytes
/// without a parse, or keep only the hash of an oversized file.
fn prepare(content: FileContent, parser: &ParserConfig) -> Result<Prepared, AppError> {
    match content {
        FileContent::Oversized {
            content_hash,
            raw_len,
        } => Ok(Prepared::Oversized(RevisionPayload::TooLarge {
            content_hash,
            byte_length: raw_len,
        })),
        FileContent::Read(raw) => match DecodedSource::decode(raw) {
            Ok(decoded) => {
                let parsed = parse(&decoded, parser)?;
                let bom_len = decoded.bom_len();
                Ok(Prepared::Parsed(
                    RevisionPayload::Decoded {
                        raw: decoded.raw().clone(),
                        bom_len,
                    },
                    Box::new(parsed),
                ))
            }
            Err(failure) => Ok(Prepared::Unparsed(match RevisionStatus::from_decode_error(
                &failure.error,
            ) {
                RevisionStatus::BinarySuspect => {
                    RevisionPayload::BinarySuspect { raw: failure.raw }
                }
                _ => RevisionPayload::Undecodable { raw: failure.raw },
            })),
        },
    }
}

impl Prepared {
    /// Count this revision in the report when it is stored without a parse.
    fn tally(&self, report: &mut IngestReport) {
        match self {
            Prepared::Unparsed(_) => report.unparsed_revisions += 1,
            Prepared::Oversized(_) => report.oversized_revisions += 1,
            Prepared::Parsed(..) => {}
        }
    }

    /// The payload to store and, for decoded content, its parse.
    fn split(self) -> (RevisionPayload, Option<ParsedDocument>) {
        match self {
            Prepared::Parsed(payload, parsed) => (payload, Some(*parsed)),
            Prepared::Unparsed(payload) | Prepared::Oversized(payload) => (payload, None),
        }
    }
}

impl App {
    /// Open the application with the wall clock and random ids.
    pub fn open(config: AppConfig) -> Result<Self, AppError> {
        Self::with_parts(config, Box::new(SystemClock), Box::new(RandomIds))
    }

    /// Open the application with an injected clock and id source (for tests). Roots already
    /// registered are re-checked against the data directory when the store opens (R2).
    pub fn with_parts(
        config: AppConfig,
        clock: Box<dyn Clock>,
        ids: Box<dyn AppIds>,
    ) -> Result<Self, AppError> {
        let store = Store::open(&config.data_dir, &[])?;
        Ok(Self {
            store,
            clock,
            ids,
            config,
        })
    }

    /// A folder as text, canonical, and known to be a directory.
    pub(crate) fn vault_folder(path: &Path) -> Result<String, AppError> {
        let canonical = fs::canonicalize(path).map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                AppError::NotADirectory(path.to_path_buf())
            } else {
                AppError::Io {
                    path: path.to_path_buf(),
                    source,
                }
            }
        })?;
        if !canonical.is_dir() {
            return Err(AppError::NotADirectory(canonical));
        }
        canonical
            .to_str()
            .map(str::to_string)
            .ok_or(AppError::NonUtf8Path(canonical))
    }

    /// Register a vault folder. Refused when it overlaps the data directory (R2), is not a
    /// directory, or is already registered.
    pub fn add_vault(&mut self, path: &Path) -> Result<SourceRootId, AppError> {
        let folder = Self::vault_folder(path)?;
        if let Some(existing) = self
            .store
            .roots()?
            .into_iter()
            .find(|r| r.display_path == folder)
        {
            return Err(AppError::VaultAlreadyRegistered(existing.source_root_id));
        }
        let id = self.ids.source_root_id();
        self.store.register_root(id, &folder, self.clock.now_ms())?;
        Ok(id)
    }

    /// The vault at this path, registering it if it is new. The canonical path identifies a
    /// vault, so any spelling of a known folder (a `..` detour, a symlink) finds the same one
    /// and its history. The flag says whether a new vault was created.
    pub fn open_vault(&mut self, path: &Path) -> Result<(SourceRootId, bool), AppError> {
        let folder = Self::vault_folder(path)?;
        if let Some(existing) = self
            .store
            .roots()?
            .into_iter()
            .find(|r| r.display_path == folder)
        {
            return Ok((existing.source_root_id, false));
        }
        let id = self.ids.source_root_id();
        self.store.register_root(id, &folder, self.clock.now_ms())?;
        Ok((id, true))
    }

    /// The folder of a registered vault moved on disk. Identities are root-relative, so
    /// nothing else changes.
    pub fn relocate_vault(&mut self, id: SourceRootId, new_path: &Path) -> Result<(), AppError> {
        let folder = Self::vault_folder(new_path)?;
        self.store.set_root_path(id, &folder)?;
        Ok(())
    }

    /// Every registered vault.
    pub fn vaults(&self) -> Result<Vec<StoredRoot>, AppError> {
        Ok(self.store.roots()?)
    }

    fn previous_state(&self, id: SourceRootId) -> Result<PreviousState, AppError> {
        let documents = self
            .store
            .documents(id)?
            .into_iter()
            .map(|d| KnownDocument {
                document_id: d.document_id,
                path: d.path,
                state: d.lifecycle,
                active_revision: d.active_revision,
                revisions: d
                    .revisions
                    .into_iter()
                    .map(|r| KnownRevision {
                        revision_id: r.revision_id,
                        content_hash: r.content_hash,
                    })
                    .collect(),
            })
            .collect();
        Ok(PreviousState {
            source_root_id: id,
            documents,
        })
    }

    /// Scan a vault, match identities, parse what is new, and commit everything in one
    /// transaction (SOURCE_CONTRACT P3).
    pub fn ingest(&mut self, id: SourceRootId) -> Result<IngestReport, AppError> {
        self.ingest_with(id, &NoControl)
    }

    /// [`App::ingest`] that cooperates with a [`Control`] (DEC-013): it checks in between files
    /// while scanning and while parsing, may be paused there, and reports progress per phase.
    ///
    /// A stop at any of those points ends the work with [`AppError::Stopped`] and the store is
    /// exactly as it was (contract P4), because everything is written in one transaction at the
    /// very end. There is no checkpoint once saving has begun, so a stop that arrives then is too
    /// late and the save completes.
    pub fn ingest_with(
        &mut self,
        id: SourceRootId,
        control: &dyn Control,
    ) -> Result<IngestReport, AppError> {
        let root = self
            .store
            .roots()?
            .into_iter()
            .find(|r| r.source_root_id == id)
            .ok_or(AppError::UnknownVault(id))?;
        let started_at = self.clock.now_ms();

        let mut scan_config = ScanConfig::new(PathBuf::from(&root.display_path), id);
        scan_config.include_extensions = self.config.scan.include_extensions.clone();
        scan_config.max_file_size = self.config.scan.max_file_size;
        scan_config.ignore = self.config.scan.ignore.clone();
        let scanned = match scan_with(&scan_config, control) {
            Ok(scanned) => scanned,
            Err(ScanError::Stopped) => return Err(AppError::Stopped),
            Err(other) => return Err(other.into()),
        };
        let unobserved_scopes = scanned.coverage.unobserved().len();

        control.progress(Phase::Matching, 0, None);
        let previous = self.previous_state(id)?;
        let outcome = match_identity(
            &previous,
            scanned,
            &IdentityConfig::default(),
            self.ids.as_generator(),
        )?;

        let ScanOutcome {
            created,
            new_revisions,
            reactivated_revisions,
            renames,
            tombstones,
            observations,
            mut continuity_hypotheses,
            issues,
        } = outcome;

        // Candidate generation (DEC-020): a new document that identity
        // could not continue may still be a moved-and-edited earlier one.
        // Proposals join the same pending queue; nothing is accepted here.
        let candidates = crate::candidates::move_and_edit_hypotheses(
            self,
            id,
            &created,
            &tombstones,
            &continuity_hypotheses,
        )?;
        continuity_hypotheses.extend(candidates);

        let mut report = IngestReport {
            files_seen: observations.len(),
            created: created.len(),
            new_revisions: new_revisions.len(),
            reactivated_revisions: reactivated_revisions.len(),
            renames: renames.len(),
            tombstones: tombstones.len(),
            hypotheses: continuity_hypotheses.len(),
            unobserved_scopes,
            issues: issues.iter().map(describe).collect(),
            ..IngestReport::default()
        };

        let total_to_parse = (created.len() + new_revisions.len()) as u64;
        let mut parsed_so_far = 0u64;
        let mut commit = ScanCommit::empty(id, started_at, started_at);

        for new in created {
            if control.checkpoint() == Flow::Stop {
                return Err(AppError::Stopped);
            }
            let prepared = prepare(new.content, &self.config.parser)?;
            parsed_so_far += 1;
            control.progress(Phase::Parsing, parsed_so_far, Some(total_to_parse));
            prepared.tally(&mut report);
            let (payload, parsed) = prepared.split();
            if let Some(parsed) = parsed {
                commit.parses.push(ParseRecord {
                    revision_id: new.revision_id,
                    parsed,
                });
            }
            commit.created.push(NewDocumentRecord {
                document_id: new.document_id,
                path: new.path,
                revision: RevisionRecord {
                    revision_id: new.revision_id,
                    document_id: new.document_id,
                    payload,
                },
            });
        }
        for new in new_revisions {
            if control.checkpoint() == Flow::Stop {
                return Err(AppError::Stopped);
            }
            let prepared = prepare(new.content, &self.config.parser)?;
            parsed_so_far += 1;
            control.progress(Phase::Parsing, parsed_so_far, Some(total_to_parse));
            prepared.tally(&mut report);
            let (payload, parsed) = prepared.split();
            if let Some(parsed) = parsed {
                commit.parses.push(ParseRecord {
                    revision_id: new.revision_id,
                    parsed,
                });
            }
            commit.new_revisions.push(RevisionRecord {
                revision_id: new.revision_id,
                document_id: new.document_id,
                payload,
            });
        }
        commit.reactivated = reactivated_revisions
            .into_iter()
            .map(|r| Reactivation {
                document_id: r.document_id,
                revision_id: r.revision_id,
            })
            .collect();
        commit.renames = renames
            .into_iter()
            .map(|r| RenameRecord {
                document_id: r.document_id,
                new_path: r.new_path,
            })
            .collect();
        commit.tombstones = tombstones
            .into_iter()
            .map(|t| TombstoneRecord {
                document_id: t.document_id,
            })
            .collect();
        commit.observations = observations
            .into_iter()
            .map(|o| ObservationRecord {
                document_id: o.document_id,
                revision_id: o.revision_id,
                observed_path: o.observed_path,
                source_modified_at_ms: to_millis(o.source_modified_at),
            })
            .collect();
        commit.hypotheses = continuity_hypotheses;
        commit.issues = report.issues.clone();
        commit.finished_at_ms = self.clock.now_ms();

        // The last checkpoint. After this the save begins and cannot be interrupted.
        if control.checkpoint() == Flow::Stop {
            return Err(AppError::Stopped);
        }
        control.progress(Phase::Saving, 0, None);
        report.scan_id = self.store.commit_scan(commit)?.scan_id;
        // Membership candidates are derived work after the commit
        // (DEC-022): a generation failure is reported, never un-commits
        // the ingest.
        match self.generate_membership_candidates() {
            Ok(proposed) => report.membership_candidates = proposed,
            Err(error) => report
                .issues
                .push(format!("membership candidate generation failed: {error}")),
        }
        Ok(report)
    }

    /// Read access to the store.
    pub fn store(&self) -> &Store {
        &self.store
    }

    pub(crate) fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    pub(crate) fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    pub(crate) fn ids(&mut self) -> &mut dyn AppIds {
        &mut *self.ids
    }

    /// The parser version parses are stored under.
    pub(crate) fn parser_version(&self) -> &'static str {
        self.config.parser.parser_version
    }
}
