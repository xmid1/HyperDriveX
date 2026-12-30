//! Explicit Phone Resources tasks for the desktop app.
//!
//! These operations treat a mounted HyperDrive phone disk as ordinary
//! filesystem storage on Windows. They can copy files, run gzip
//! compression/decompression on this PC, and maintain an app-managed cache
//! folder on the phone mount. They do not provide a transparent Windows cache
//! and do not offload CPU work to the phone.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;

pub(crate) const MAX_DIR_ENTRIES: usize = 500;
pub(crate) const MAX_CACHE_QUOTA_MIB: u64 = 1024 * 1024;
pub(crate) const DEFAULT_CACHE_SUBDIR: &str = "HyperDriveX-Cache";
const COPY_BUFFER_BYTES: usize = 64 * 1024;
const PROGRESS_STEP_BYTES: u64 = 256 * 1024;
const PART_SUFFIX: &str = ".hdx-part";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DirEntryInfo {
    pub name: String,
    pub relative: PathBuf,
    pub is_dir: bool,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DirListing {
    pub relative: PathBuf,
    pub entries: Vec<DirEntryInfo>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CacheStats {
    pub exists: bool,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskOutcome {
    pub output: PathBuf,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub evicted_files: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PhoneTaskRequest {
    CopyToPhone {
        local_file: PathBuf,
        phone_root: PathBuf,
        relative_dest: PathBuf,
    },
    CopyFromPhone {
        phone_root: PathBuf,
        relative_src: PathBuf,
        local_dir: PathBuf,
    },
    CompressToPhone {
        local_file: PathBuf,
        phone_root: PathBuf,
        relative_dest: PathBuf,
    },
    DecompressFromPhone {
        phone_root: PathBuf,
        relative_src: PathBuf,
        local_dir: PathBuf,
    },
    CachePut {
        local_file: PathBuf,
        phone_root: PathBuf,
        cache_subdir: PathBuf,
        quota_bytes: u64,
    },
    CreateFolder {
        phone_root: PathBuf,
        relative_dir: PathBuf,
    },
    DeleteFile {
        phone_root: PathBuf,
        relative_file: PathBuf,
    },
}

impl PhoneTaskRequest {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::CopyToPhone {
                local_file,
                relative_dest,
                ..
            } => format!(
                "Copy to phone: {} -> {}",
                file_label(local_file),
                relative_dest.display()
            ),
            Self::CopyFromPhone {
                relative_src,
                local_dir,
                ..
            } => format!(
                "Copy from phone: {} -> {}",
                relative_src.display(),
                local_dir.display()
            ),
            Self::CompressToPhone {
                local_file,
                relative_dest,
                ..
            } => format!(
                "Compress to phone (.gz): {} -> {}",
                file_label(local_file),
                relative_dest.display()
            ),
            Self::DecompressFromPhone {
                relative_src,
                local_dir,
                ..
            } => format!(
                "Decompress from phone (.gz): {} -> {}",
                relative_src.display(),
                local_dir.display()
            ),
            Self::CachePut {
                local_file,
                cache_subdir,
                ..
            } => format!(
                "Cache file on phone: {} -> {}",
                file_label(local_file),
                cache_subdir.display()
            ),
            Self::CreateFolder { relative_dir, .. } => {
                format!("Create folder on phone: {}", relative_dir.display())
            }
            Self::DeleteFile { relative_file, .. } => {
                format!("Delete file from phone: {}", relative_file.display())
            }
        }
    }

    pub(crate) fn execute(
        &self,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<TaskOutcome, String> {
        match self {
            Self::CopyToPhone {
                local_file,
                phone_root,
                relative_dest,
            } => copy_to_phone(local_file, phone_root, relative_dest, progress),
            Self::CopyFromPhone {
                phone_root,
                relative_src,
                local_dir,
            } => copy_from_phone(phone_root, relative_src, local_dir, progress),
            Self::CompressToPhone {
                local_file,
                phone_root,
                relative_dest,
            } => compress_to_phone(local_file, phone_root, relative_dest, progress),
            Self::DecompressFromPhone {
                phone_root,
                relative_src,
                local_dir,
            } => decompress_from_phone(phone_root, relative_src, local_dir, progress),
            Self::CachePut {
                local_file,
                phone_root,
                cache_subdir,
                quota_bytes,
            } => cache_put(local_file, phone_root, cache_subdir, *quota_bytes, progress),
            Self::CreateFolder {
                phone_root,
                relative_dir,
            } => {
                let normalized = validate_relative(relative_dir)?;
                create_folder(phone_root, &normalized)?;
                Ok(TaskOutcome {
                    output: normalized,
                    input_bytes: 0,
                    output_bytes: 0,
                    evicted_files: 0,
                })
            }
            Self::DeleteFile {
                phone_root,
                relative_file,
            } => {
                let normalized = validate_relative(relative_file)?;
                delete_phone_file(phone_root, &normalized)?;
                Ok(TaskOutcome {
                    output: normalized,
                    input_bytes: 0,
                    output_bytes: 0,
                    evicted_files: 0,
                })
            }
        }
    }

    fn outcome_summary(&self, outcome: &TaskOutcome) -> String {
        match self {
            Self::CopyToPhone { .. } => format!(
                "Copied {} to {}",
                format_bytes(outcome.output_bytes),
                outcome.output.display()
            ),
            Self::CopyFromPhone { .. } => format!(
                "Copied {} from phone to {}",
                format_bytes(outcome.output_bytes),
                outcome.output.display()
            ),
            Self::CompressToPhone { .. } => format!(
                "Compressed {} -> {} at {}",
                format_bytes(outcome.input_bytes),
                format_bytes(outcome.output_bytes),
                outcome.output.display()
            ),
            Self::DecompressFromPhone { .. } => format!(
                "Decompressed {} -> {} at {}",
                format_bytes(outcome.input_bytes),
                format_bytes(outcome.output_bytes),
                outcome.output.display()
            ),
            Self::CachePut { .. } => {
                let evicted = if outcome.evicted_files == 0 {
                    "no evictions".to_owned()
                } else {
                    format!("evicted {} oldest cache file(s)", outcome.evicted_files)
                };
                format!(
                    "Cached {} at {} ({evicted})",
                    format_bytes(outcome.output_bytes),
                    outcome.output.display()
                )
            }
            Self::CreateFolder { .. } => {
                format!("Created folder {} on the phone", outcome.output.display())
            }
            Self::DeleteFile { .. } => {
                format!("Deleted {} from the phone", outcome.output.display())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PhoneTaskEvent {
    Started {
        id: u64,
        label: String,
    },
    Progress {
        id: u64,
        done: u64,
        total: Option<u64>,
    },
    Finished {
        id: u64,
        summary: String,
    },
    Failed {
        id: u64,
        message: String,
    },
    Listing {
        request_id: u64,
        result: Result<DirListing, String>,
    },
    CacheStats {
        request_id: u64,
        result: Result<CacheStats, String>,
    },
}

enum PhoneWorkerRequest {
    Task {
        id: u64,
        request: PhoneTaskRequest,
    },
    Browse {
        request_id: u64,
        phone_root: PathBuf,
        relative_dir: PathBuf,
    },
    CacheStats {
        request_id: u64,
        phone_root: PathBuf,
        cache_subdir: PathBuf,
    },
}

pub(crate) struct PhoneTaskRunner {
    request_tx: Sender<PhoneWorkerRequest>,
    event_rx: Receiver<PhoneTaskEvent>,
}

impl PhoneTaskRunner {
    pub(crate) fn spawn(repaint_ctx: egui::Context) -> Result<Self, String> {
        let (request_tx, request_rx) = mpsc::channel::<PhoneWorkerRequest>();
        let (event_tx, event_rx) = mpsc::channel::<PhoneTaskEvent>();
        thread::Builder::new()
            .name("hyperdrive-phone-resources".to_owned())
            .spawn(move || {
                while let Ok(worker_request) = request_rx.recv() {
                    match worker_request {
                        PhoneWorkerRequest::Browse {
                            request_id,
                            phone_root,
                            relative_dir,
                        } => {
                            let result = list_directory(&phone_root, &relative_dir);
                            let _ = event_tx.send(PhoneTaskEvent::Listing { request_id, result });
                            repaint_ctx.request_repaint();
                        }
                        PhoneWorkerRequest::CacheStats {
                            request_id,
                            phone_root,
                            cache_subdir,
                        } => {
                            let result = cache_stats(&phone_root, &cache_subdir);
                            let _ =
                                event_tx.send(PhoneTaskEvent::CacheStats { request_id, result });
                            repaint_ctx.request_repaint();
                        }
                        PhoneWorkerRequest::Task { id, request } => {
                            let label = request.label();
                            let _ = event_tx.send(PhoneTaskEvent::Started { id, label });
                            repaint_ctx.request_repaint();
                            let mut last_sent = 0_u64;
                            let mut progress = |done: u64, total: Option<u64>| {
                                let reached_total = total.is_some_and(|value| done >= value);
                                if done.saturating_sub(last_sent) >= PROGRESS_STEP_BYTES
                                    || reached_total
                                {
                                    last_sent = done;
                                    let _ =
                                        event_tx.send(PhoneTaskEvent::Progress { id, done, total });
                                    repaint_ctx.request_repaint();
                                }
                            };
                            match request.execute(&mut progress) {
                                Ok(outcome) => {
                                    let summary = request.outcome_summary(&outcome);
                                    let _ = event_tx.send(PhoneTaskEvent::Finished { id, summary });
                                }
                                Err(message) => {
                                    let _ = event_tx.send(PhoneTaskEvent::Failed { id, message });
                                }
                            }
                            repaint_ctx.request_repaint();
                        }
                    }
                }
            })
            .map_err(|error| format!("Failed to start phone resource worker: {error}"))?;
        Ok(Self {
            request_tx,
            event_rx,
        })
    }

    pub(crate) fn submit(&self, id: u64, request: PhoneTaskRequest) -> Result<(), String> {
        self.request_tx
            .send(PhoneWorkerRequest::Task { id, request })
            .map_err(|_| WORKER_STOPPED.to_owned())
    }

    pub(crate) fn submit_browse(
        &self,
        request_id: u64,
        phone_root: PathBuf,
        relative_dir: PathBuf,
    ) -> Result<(), String> {
        self.request_tx
            .send(PhoneWorkerRequest::Browse {
                request_id,
                phone_root,
                relative_dir,
            })
            .map_err(|_| WORKER_STOPPED.to_owned())
    }

    pub(crate) fn submit_cache_stats(
        &self,
        request_id: u64,
        phone_root: PathBuf,
        cache_subdir: PathBuf,
    ) -> Result<(), String> {
        self.request_tx
            .send(PhoneWorkerRequest::CacheStats {
                request_id,
                phone_root,
                cache_subdir,
            })
            .map_err(|_| WORKER_STOPPED.to_owned())
    }

    pub(crate) fn try_recv(&self) -> Option<PhoneTaskEvent> {
        self.event_rx.try_recv().ok()
    }
}

const WORKER_STOPPED: &str = "Phone resource worker stopped unexpectedly";

pub(crate) fn parse_quota_mib(text: &str) -> Result<u64, String> {
    let trimmed = text.trim();
    let mib = trimmed
        .parse::<u64>()
        .map_err(|_| "Cache quota must be a whole number of MiB".to_owned())?;
    if mib == 0 {
        return Err("Cache quota must be at least 1 MiB".to_owned());
    }
    if mib > MAX_CACHE_QUOTA_MIB {
        return Err(format!(
            "Cache quota must not exceed {MAX_CACHE_QUOTA_MIB} MiB (1 TiB)"
        ));
    }
    mib.checked_mul(1024 * 1024)
        .ok_or_else(|| "Cache quota is too large".to_owned())
}

pub(crate) fn validate_relative(relative: &Path) -> Result<PathBuf, String> {
    let mut normalized = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                if part.is_empty() {
                    return Err("Relative path contains an empty component".to_owned());
                }
                normalized.push(part);
            }
            Component::CurDir => {
                return Err("Relative path must not contain '.' components".to_owned());
            }
            Component::ParentDir => {
                return Err("Relative path must not contain '..'".to_owned());
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(
                    "Use a path relative to the phone mount, not an absolute path".to_owned(),
                );
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err("Relative phone path is empty".to_owned());
    }
    Ok(normalized)
}

pub(crate) fn list_directory(phone_root: &Path, relative_dir: &Path) -> Result<DirListing, String> {
    let root = canonical_phone_root(phone_root)?;
    let directory = if relative_dir.as_os_str().is_empty() {
        root.clone()
    } else {
        resolve_dir_under_root(&root, relative_dir, false)?.ok_or_else(|| {
            format!(
                "Phone folder {} is not accessible: it does not exist",
                relative_dir.display()
            )
        })?
    };
    let mut entries = Vec::new();
    let mut truncated = false;
    let read_dir = fs::read_dir(&directory)
        .map_err(|error| format!("Cannot list {}: {error}", directory.display()))?;
    for entry in read_dir {
        let entry = entry.map_err(|error| format!("Cannot read directory entry: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("Cannot inspect directory entry: {error}"))?;
        if !file_type.is_dir() && !file_type.is_file() {
            // Skip symlinks/reparse points and special files; operations on
            // them are rejected by the path helpers below as well.
            continue;
        }
        if entries.len() >= MAX_DIR_ENTRIES {
            truncated = true;
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = if relative_dir.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else if let Ok(normalized) = validate_relative(relative_dir) {
            normalized.join(&name)
        } else {
            PathBuf::from(&name)
        };
        let size = if file_type.is_dir() {
            0
        } else {
            entry.metadata().map(|metadata| metadata.len()).unwrap_or(0)
        };
        entries.push(DirEntryInfo {
            name,
            relative,
            is_dir: file_type.is_dir(),
            size,
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(DirListing {
        relative: relative_dir.to_path_buf(),
        entries,
        truncated,
    })
}

pub(crate) fn create_folder(phone_root: &Path, relative_dir: &Path) -> Result<(), String> {
    let root = canonical_phone_root(phone_root)?;
    let (parent_rel, name) = normalized_parent_and_name(relative_dir)?;
    let parent = if parent_rel.as_os_str().is_empty() {
        root
    } else {
        resolve_dir_under_root(&root, &parent_rel, true)?.ok_or_else(|| {
            format!(
                "Cannot create the parent folder for {}",
                relative_dir.display()
            )
        })?
    };
    let target = parent.join(&name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(format!(
            "Already exists on phone: {}",
            relative_dir.display()
        ));
    }
    fs::create_dir(&target)
        .map_err(|error| format!("Cannot create folder {}: {error}", relative_dir.display()))
}

pub(crate) fn delete_phone_file(phone_root: &Path, relative_file: &Path) -> Result<(), String> {
    let root = canonical_phone_root(phone_root)?;
    let resolved = resolve_existing_under_root(&root, relative_file)?;
    let metadata = fs::symlink_metadata(&resolved)
        .map_err(|error| format!("Cannot inspect {}: {error}", relative_file.display()))?;
    if !metadata.is_file() {
        return Err(format!(
            "{} is not a regular file; only phone files can be deleted here",
            relative_file.display()
        ));
    }
    fs::remove_file(&resolved)
        .map_err(|error| format!("Cannot delete {}: {error}", relative_file.display()))
}

pub(crate) fn cache_stats(phone_root: &Path, cache_subdir: &Path) -> Result<CacheStats, String> {
    let root = canonical_phone_root(phone_root)?;
    let Some(cache_dir) = resolve_dir_under_root(&root, cache_subdir, false)? else {
        return Ok(CacheStats::default());
    };
    let mut stats = CacheStats {
        exists: true,
        files: 0,
        bytes: 0,
    };
    let read_dir =
        fs::read_dir(&cache_dir).map_err(|error| format!("Cannot list cache folder: {error}"))?;
    for entry in read_dir {
        let entry = entry.map_err(|error| format!("Cannot read cache entry: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("Cannot inspect cache entry: {error}"))?;
        if !file_type.is_file() {
            continue;
        }
        if is_part_file(&entry.path()) {
            continue;
        }
        let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        stats.files = stats.files.saturating_add(1);
        stats.bytes = stats.bytes.saturating_add(size);
    }
    Ok(stats)
}

fn copy_to_phone(
    local_file: &Path,
    phone_root: &Path,
    relative_dest: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<TaskOutcome, String> {
    let source = require_local_file(local_file)?;
    let destination = resolve_new_under_root(phone_root, relative_dest)?;
    ensure_new_destination(&source, &destination)?;
    let total = fs::metadata(&source)
        .map_err(|error| format!("Cannot inspect {}: {error}", source.display()))?
        .len();
    copy_file_to_destination(&source, &destination, total, progress)
}

fn copy_from_phone(
    phone_root: &Path,
    relative_src: &Path,
    local_dir: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<TaskOutcome, String> {
    let root = canonical_phone_root(phone_root)?;
    let source = resolve_existing_under_root(&root, relative_src)?;
    let metadata = fs::symlink_metadata(&source)
        .map_err(|error| format!("Cannot inspect {}: {error}", relative_src.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is not a file", relative_src.display()));
    }
    let destination_dir = resolve_local_dir(local_dir)?;
    let file_name = source
        .file_name()
        .ok_or_else(|| "Phone source has no file name".to_owned())?;
    let destination = destination_dir.join(file_name);
    ensure_new_destination(&source, &destination)?;
    copy_file_to_destination(&source, &destination, metadata.len(), progress)
}

fn compress_to_phone(
    local_file: &Path,
    phone_root: &Path,
    relative_dest: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<TaskOutcome, String> {
    let source = require_local_file(local_file)?;
    let relative_dest = ensure_gz_extension(relative_dest);
    let destination = resolve_new_under_root(phone_root, &relative_dest)?;
    ensure_new_destination(&source, &destination)?;
    let total = fs::metadata(&source)
        .map_err(|error| format!("Cannot inspect {}: {error}", source.display()))?
        .len();
    let part = part_path(&destination);
    let part_file = create_part_file(&part)?;
    let result = (|| -> Result<TaskOutcome, String> {
        let mut reader = File::open(&source)
            .map_err(|error| format!("Cannot open {}: {error}", source.display()))?;
        let mut encoder = GzEncoder::new(part_file, Compression::default());
        let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
        let mut done = 0_u64;
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| format!("Cannot read {}: {error}", source.display()))?;
            if read == 0 {
                break;
            }
            encoder
                .write_all(&buffer[..read])
                .map_err(|error| format!("Cannot write {}: {error}", part.display()))?;
            done = done.saturating_add(read as u64);
            progress(done, Some(total));
        }
        let mut file = encoder
            .finish()
            .map_err(|error| format!("Cannot finish gzip stream: {error}"))?;
        file.flush()
            .map_err(|error| format!("Cannot flush {}: {error}", part.display()))?;
        file.sync_all()
            .map_err(|error| format!("Cannot sync {}: {error}", part.display()))?;
        let output_bytes = file
            .metadata()
            .map_err(|error| format!("Cannot inspect {}: {error}", part.display()))?
            .len();
        drop(file);
        finalize_part(&part, &destination, false)?;
        Ok(TaskOutcome {
            output: destination.clone(),
            input_bytes: done,
            output_bytes,
            evicted_files: 0,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

fn decompress_from_phone(
    phone_root: &Path,
    relative_src: &Path,
    local_dir: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<TaskOutcome, String> {
    let root = canonical_phone_root(phone_root)?;
    let source = resolve_existing_under_root(&root, relative_src)?;
    let metadata = fs::symlink_metadata(&source)
        .map_err(|error| format!("Cannot inspect {}: {error}", relative_src.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is not a file", relative_src.display()));
    }
    let file_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Unsupported non-UTF-8 phone file name".to_owned())?;
    let lower_name = file_name.to_ascii_lowercase();
    if !lower_name.ends_with(".gz") {
        return Err("Decompression requires a .gz file selected on the phone".to_owned());
    }
    let output_name = &file_name[..file_name.len() - 3];
    if output_name.is_empty() {
        return Err("Compressed file name has no base name".to_owned());
    }
    let destination_dir = resolve_local_dir(local_dir)?;
    let destination = destination_dir.join(output_name);
    ensure_new_destination(&source, &destination)?;
    let part = part_path(&destination);
    let part_file = create_part_file(&part)?;
    let result = (|| -> Result<TaskOutcome, String> {
        let file = File::open(&source)
            .map_err(|error| format!("Cannot open {}: {error}", source.display()))?;
        let mut decoder = GzDecoder::new(file);
        let mut output = part_file;
        let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
        let mut written = 0_u64;
        loop {
            let read = decoder
                .read(&mut buffer)
                .map_err(|error| format!("Cannot decompress {}: {error}", source.display()))?;
            if read == 0 {
                break;
            }
            output
                .write_all(&buffer[..read])
                .map_err(|error| format!("Cannot write {}: {error}", part.display()))?;
            written = written.saturating_add(read as u64);
            progress(written, None);
        }
        output
            .flush()
            .map_err(|error| format!("Cannot flush {}: {error}", part.display()))?;
        output
            .sync_all()
            .map_err(|error| format!("Cannot sync {}: {error}", part.display()))?;
        drop(output);
        finalize_part(&part, &destination, false)?;
        Ok(TaskOutcome {
            output: destination.clone(),
            input_bytes: metadata.len(),
            output_bytes: written,
            evicted_files: 0,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

fn cache_put(
    local_file: &Path,
    phone_root: &Path,
    cache_subdir: &Path,
    quota_bytes: u64,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<TaskOutcome, String> {
    if quota_bytes == 0 {
        return Err("Cache quota must be greater than zero".to_owned());
    }
    let source = require_local_file(local_file)?;
    let cache_dir = resolve_cache_dir(phone_root, cache_subdir, true)?;
    if source.starts_with(&cache_dir) {
        return Err("Local file must not be inside the phone cache folder".to_owned());
    }
    let file_name = source
        .file_name()
        .ok_or_else(|| "Local file has no file name".to_owned())?;
    let target = cache_dir.join(file_name);
    let replace = match fs::symlink_metadata(&target) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(format!(
                    "Cache target exists and is not a regular file: {}",
                    target.display()
                ));
            }
            let target_canonical = fs::canonicalize(&target)
                .map_err(|error| format!("Cannot resolve cache target: {error}"))?;
            if target_canonical == source {
                return Err("Source file is already this cache entry".to_owned());
            }
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(format!("Cannot inspect cache target: {error}")),
    };
    let total = fs::metadata(&source)
        .map_err(|error| format!("Cannot inspect {}: {error}", source.display()))?
        .len();
    if total > quota_bytes {
        return Err(format!(
            "File is {} but the cache quota is {}",
            format_bytes(total),
            format_bytes(quota_bytes)
        ));
    }

    let mut usage = 0_u64;
    let mut candidates: Vec<(SystemTime, PathBuf, u64)> = Vec::new();
    let read_dir =
        fs::read_dir(&cache_dir).map_err(|error| format!("Cannot list cache folder: {error}"))?;
    for entry in read_dir {
        let entry = entry.map_err(|error| format!("Cannot read cache entry: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("Cannot inspect cache entry: {error}"))?;
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        if is_part_file(&path) || path == target {
            continue;
        }
        let metadata = entry
            .metadata()
            .map_err(|error| format!("Cannot inspect {}: {error}", path.display()))?;
        let size = metadata.len();
        usage = usage.saturating_add(size);
        candidates.push((metadata.modified().unwrap_or(UNIX_EPOCH), path, size));
    }
    let mut evicted = 0_u64;
    if usage.saturating_add(total) > quota_bytes {
        candidates.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        for (_, path, size) in candidates {
            if usage.saturating_add(total) <= quota_bytes {
                break;
            }
            fs::remove_file(&path)
                .map_err(|error| format!("Cannot evict {}: {error}", path.display()))?;
            usage = usage.saturating_sub(size);
            evicted = evicted.saturating_add(1);
        }
    }

    let part = part_path(&target);
    let bytes = copy_file_to_part(&source, &part, total, progress)?;
    if let Err(message) = finalize_part(&part, &target, replace) {
        let _ = fs::remove_file(&part);
        return Err(message);
    }
    Ok(TaskOutcome {
        output: target,
        input_bytes: bytes,
        output_bytes: bytes,
        evicted_files: evicted,
    })
}

fn copy_file_to_destination(
    source: &Path,
    destination: &Path,
    total: u64,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<TaskOutcome, String> {
    let part = part_path(destination);
    let bytes = copy_file_to_part(source, &part, total, progress)?;
    if let Err(message) = finalize_part(&part, destination, false) {
        let _ = fs::remove_file(&part);
        return Err(message);
    }
    Ok(TaskOutcome {
        output: destination.to_path_buf(),
        input_bytes: bytes,
        output_bytes: bytes,
        evicted_files: 0,
    })
}

fn create_part_file(part: &Path) -> Result<File, String> {
    if fs::symlink_metadata(part).is_ok() {
        return Err(format!(
            "Staging file already exists (remove the stale {PART_SUFFIX} file): {}",
            part.display()
        ));
    }
    File::options()
        .write(true)
        .create_new(true)
        .open(part)
        .map_err(|error| format!("Cannot create {}: {error}", part.display()))
}

fn copy_file_to_part(
    source: &Path,
    part: &Path,
    total: u64,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<u64, String> {
    let mut reader =
        File::open(source).map_err(|error| format!("Cannot open {}: {error}", source.display()))?;
    let mut writer = create_part_file(part)?;
    let result = (|| -> Result<u64, String> {
        let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
        let mut done = 0_u64;
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| format!("Cannot read {}: {error}", source.display()))?;
            if read == 0 {
                break;
            }
            writer
                .write_all(&buffer[..read])
                .map_err(|error| format!("Cannot write {}: {error}", part.display()))?;
            done = done.saturating_add(read as u64);
            progress(done, Some(total));
        }
        writer
            .flush()
            .map_err(|error| format!("Cannot flush {}: {error}", part.display()))?;
        writer
            .sync_all()
            .map_err(|error| format!("Cannot sync {}: {error}", part.display()))?;
        Ok(done)
    })();
    if result.is_err() {
        drop(writer);
        let _ = fs::remove_file(part);
    }
    result
}

fn finalize_part(part: &Path, destination: &Path, replace: bool) -> Result<(), String> {
    match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if !replace {
                return Err(format!(
                    "Destination already exists: {}",
                    destination.display()
                ));
            }
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(format!(
                    "Refusing to replace a non-regular file: {}",
                    destination.display()
                ));
            }
            fs::remove_file(destination)
                .map_err(|error| format!("Cannot replace {}: {error}", destination.display()))?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "Cannot inspect destination {}: {error}",
                destination.display()
            ));
        }
    }
    fs::rename(part, destination).map_err(|error| {
        format!(
            "Cannot move completed file to {}: {error}",
            destination.display()
        )
    })
}

fn resolve_cache_dir(
    phone_root: &Path,
    cache_subdir: &Path,
    create: bool,
) -> Result<PathBuf, String> {
    let root = canonical_phone_root(phone_root)?;
    resolve_dir_under_root(&root, cache_subdir, create)?
        .ok_or_else(|| "Cache folder does not exist yet".to_owned())
}

fn canonical_phone_root(phone_root: &Path) -> Result<PathBuf, String> {
    if phone_root.as_os_str().is_empty() {
        return Err("Phone mount path is empty".to_owned());
    }
    let root = fs::canonicalize(phone_root).map_err(|error| {
        format!(
            "Phone mount path {} is not accessible: {error}",
            phone_root.display()
        )
    })?;
    let metadata =
        fs::metadata(&root).map_err(|error| format!("Cannot inspect phone mount path: {error}"))?;
    if !metadata.is_dir() {
        return Err(format!(
            "Phone mount path is not a folder: {}",
            phone_root.display()
        ));
    }
    Ok(root)
}

/// Resolves a relative directory path one component at a time from the
/// canonical phone root. Existing components must be real directories (not
/// symlinks) that stay inside `root`; missing components are created only when
/// `create` is true. Returns `None` when `create` is false and a component does
/// not exist.
fn resolve_dir_under_root(
    root: &Path,
    relative: &Path,
    create: bool,
) -> Result<Option<PathBuf>, String> {
    let normalized = validate_relative(relative)?;
    let mut current = root.to_path_buf();
    for component in normalized.components() {
        let Component::Normal(part) = component else {
            return Err("Use a path relative to the phone mount, not an absolute path".to_owned());
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(format!(
                        "Symbolic links are not supported in phone paths: {}",
                        relative.display()
                    ));
                }
                if !metadata.is_dir() {
                    return Err(format!("Not a folder on phone: {}", relative.display()));
                }
                let canonical = fs::canonicalize(&current).map_err(|error| {
                    format!(
                        "Cannot resolve phone folder {}: {error}",
                        relative.display()
                    )
                })?;
                if !canonical.starts_with(root) {
                    return Err("Phone path escapes the configured mount".to_owned());
                }
                current = canonical;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if !create {
                    return Ok(None);
                }
                fs::create_dir(&current).map_err(|error| {
                    format!("Cannot create phone folder {}: {error}", relative.display())
                })?;
                let canonical = fs::canonicalize(&current).map_err(|error| {
                    format!(
                        "Cannot resolve phone folder {}: {error}",
                        relative.display()
                    )
                })?;
                if !canonical.starts_with(root) {
                    return Err("Phone path escapes the configured mount".to_owned());
                }
                current = canonical;
            }
            Err(error) => {
                return Err(format!(
                    "Phone folder {} is not accessible: {error}",
                    relative.display()
                ));
            }
        }
    }
    Ok(Some(current))
}

fn normalized_parent_and_name(relative: &Path) -> Result<(PathBuf, std::ffi::OsString), String> {
    let normalized = validate_relative(relative)?;
    let name = normalized
        .file_name()
        .ok_or_else(|| "Phone path has no final name".to_owned())?
        .to_os_string();
    let parent = normalized
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    Ok((parent, name))
}

fn resolve_existing_under_root(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    let (parent_rel, name) = normalized_parent_and_name(relative)?;
    let parent = if parent_rel.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        resolve_dir_under_root(root, &parent_rel, false)?.ok_or_else(|| {
            format!(
                "Phone path {} is not accessible: folder does not exist",
                relative.display()
            )
        })?
    };
    let resolved = parent.join(&name);
    let metadata = fs::symlink_metadata(&resolved).map_err(|error| {
        format!(
            "Phone path {} is not accessible: {error}",
            relative.display()
        )
    })?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "Symbolic links are not supported in phone paths: {}",
            relative.display()
        ));
    }
    let canonical = fs::canonicalize(&resolved).map_err(|error| {
        format!(
            "Phone path {} is not accessible: {error}",
            relative.display()
        )
    })?;
    if !canonical.starts_with(root) {
        return Err("Phone path escapes the configured mount".to_owned());
    }
    Ok(canonical)
}

fn resolve_new_under_root(phone_root: &Path, relative: &Path) -> Result<PathBuf, String> {
    let root = canonical_phone_root(phone_root)?;
    let (parent_rel, name) = normalized_parent_and_name(relative)?;
    let parent = if parent_rel.as_os_str().is_empty() {
        root
    } else {
        resolve_dir_under_root(&root, &parent_rel, true)?
            .ok_or_else(|| format!("Cannot create phone folder for {}", relative.display()))?
    };
    Ok(parent.join(name))
}

fn require_local_file(local_file: &Path) -> Result<PathBuf, String> {
    if local_file.as_os_str().is_empty() {
        return Err("Local file path is empty".to_owned());
    }
    let source = fs::canonicalize(local_file).map_err(|error| {
        format!(
            "Local file {} is not accessible: {error}",
            local_file.display()
        )
    })?;
    let metadata =
        fs::metadata(&source).map_err(|error| format!("Cannot inspect local file: {error}"))?;
    if !metadata.is_file() {
        return Err(format!(
            "Local path is not a file: {}",
            local_file.display()
        ));
    }
    Ok(source)
}

fn resolve_local_dir(local_dir: &Path) -> Result<PathBuf, String> {
    if local_dir.as_os_str().is_empty() {
        return Err("Local destination folder is empty".to_owned());
    }
    fs::create_dir_all(local_dir).map_err(|error| {
        format!(
            "Cannot create local folder {}: {error}",
            local_dir.display()
        )
    })?;
    let resolved = fs::canonicalize(local_dir)
        .map_err(|error| format!("Cannot resolve local folder: {error}"))?;
    let metadata =
        fs::metadata(&resolved).map_err(|error| format!("Cannot inspect local folder: {error}"))?;
    if !metadata.is_dir() {
        return Err(format!(
            "Local destination is not a folder: {}",
            local_dir.display()
        ));
    }
    Ok(resolved)
}

fn ensure_new_destination(source: &Path, destination: &Path) -> Result<(), String> {
    if fs::symlink_metadata(destination).is_ok() {
        if let (Ok(source_canonical), Ok(destination_canonical)) =
            (fs::canonicalize(source), fs::canonicalize(destination))
        {
            if source_canonical == destination_canonical {
                return Err("Source and destination are the same file".to_owned());
            }
        }
        return Err(format!(
            "Destination already exists: {}",
            destination.display()
        ));
    }
    Ok(())
}

fn ensure_gz_extension(relative_dest: &Path) -> PathBuf {
    let has_gz = relative_dest
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"));
    if has_gz {
        return relative_dest.to_path_buf();
    }
    let mut result = relative_dest.to_path_buf();
    let Some(file_name) = result.file_name().map(|name| name.to_os_string()) else {
        return relative_dest.to_path_buf();
    };
    if file_name == ".gz" {
        return relative_dest.to_path_buf();
    }
    let mut new_name = file_name;
    new_name.push(".gz");
    result.set_file_name(new_name);
    result
}

fn part_path(destination: &Path) -> PathBuf {
    let mut file_name = destination
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    file_name.push(PART_SUFFIX);
    let mut result = destination.to_path_buf();
    result.set_file_name(file_name);
    result
}

fn is_part_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(PART_SUFFIX))
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.2} GiB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MiB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let counter = NEXT_TEMP.fetch_add(1, Ordering::SeqCst);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "hyperdrive-phone-resources-{label}-{}-{counter}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn relative_path_validation_rejects_escape_and_absolute_paths() {
        assert_eq!(
            validate_relative(Path::new("a/b.txt")).unwrap(),
            PathBuf::from("a").join("b.txt")
        );
        assert!(validate_relative(Path::new("")).is_err());
        assert!(validate_relative(Path::new(".")).is_err());
        assert!(validate_relative(Path::new("../outside")).is_err());
        assert!(validate_relative(Path::new("a/../../b")).is_err());
        let absolute = if cfg!(windows) {
            Path::new(r"C:\Windows\system.ini")
        } else {
            Path::new("/etc/passwd")
        };
        assert!(validate_relative(absolute).is_err());
        assert_eq!(
            ensure_gz_extension(Path::new("a/file.txt")),
            Path::new("a/file.txt.gz")
        );
        assert_eq!(
            ensure_gz_extension(Path::new("a/file.GZ")),
            Path::new("a/file.GZ")
        );
    }

    #[test]
    fn copy_compress_decompress_and_restore_roundtrip() {
        let temp = TempDir::new("roundtrip");
        let local = temp.path.join("local");
        let phone = temp.path.join("phone");
        let restored = temp.path.join("restored");
        fs::create_dir_all(&local).unwrap();
        fs::create_dir_all(&phone).unwrap();
        let payload: Vec<u8> = (0..300_000_u32)
            .map(|value| ((value.wrapping_mul(31) ^ (value >> 3)) & 0xff) as u8)
            .collect();
        let source = local.join("sample.bin");
        write_file(&source, &payload);

        let copied = copy_to_phone(
            &source,
            &phone,
            Path::new("Inbox/sample.bin"),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(copied.output_bytes, payload.len() as u64);
        assert_eq!(fs::read(&copied.output).unwrap(), payload);
        assert!(copy_to_phone(
            &source,
            &phone,
            Path::new("Inbox/sample.bin"),
            &mut |_, _| {}
        )
        .is_err());

        let compressed = compress_to_phone(
            &source,
            &phone,
            Path::new("Inbox/sample.bin"),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(
            compressed.output,
            phone.canonicalize().unwrap().join("Inbox/sample.bin.gz")
        );
        let compressed_bytes = fs::read(&compressed.output).unwrap();
        assert!(compressed_bytes.len() < payload.len());
        assert_eq!(&compressed_bytes[..2], &[0x1f, 0x8b]);
        assert_eq!(compressed.input_bytes, payload.len() as u64);
        assert_eq!(compressed.output_bytes, compressed_bytes.len() as u64);

        let decompressed = decompress_from_phone(
            &phone,
            Path::new("Inbox/sample.bin.gz"),
            &restored,
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(
            decompressed.output,
            restored.canonicalize().unwrap().join("sample.bin")
        );
        assert_eq!(fs::read(&decompressed.output).unwrap(), payload);
        assert!(decompress_from_phone(
            &phone,
            Path::new("Inbox/sample.bin.gz"),
            &restored,
            &mut |_, _| {}
        )
        .is_err());

        let restored_dir = temp.path.join("from-phone");
        let from_phone = copy_from_phone(
            &phone,
            Path::new("Inbox/sample.bin"),
            &restored_dir,
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(fs::read(&from_phone.output).unwrap(), payload);

        assert!(copy_from_phone(
            &phone,
            Path::new("../outside"),
            &restored_dir,
            &mut |_, _| {}
        )
        .is_err());
        assert!(decompress_from_phone(
            &phone,
            Path::new("Inbox/sample.bin"),
            &restored_dir,
            &mut |_, _| {}
        )
        .is_err());
    }

    #[test]
    fn directory_listing_create_and_delete_stay_inside_phone_root() {
        let temp = TempDir::new("browse");
        let phone = temp.path.join("phone");
        fs::create_dir_all(&phone).unwrap();
        write_file(&phone.join("z.txt"), b"z");
        write_file(&phone.join("sub").join("a.bin"), b"12345");
        create_folder(&phone, Path::new("New Folder")).unwrap();
        assert!(create_folder(&phone, Path::new("New Folder")).is_err());
        assert!(create_folder(&phone, Path::new("../escape")).is_err());

        let root_listing = list_directory(&phone, Path::new("")).unwrap();
        assert_eq!(root_listing.entries.len(), 3);
        assert!(root_listing.entries[0].is_dir);
        assert!(root_listing.entries[1].is_dir);
        let sub_listing = list_directory(&phone, Path::new("sub")).unwrap();
        assert_eq!(sub_listing.entries.len(), 1);
        assert_eq!(sub_listing.entries[0].name, "a.bin");
        assert_eq!(sub_listing.entries[0].size, 5);
        assert_eq!(
            sub_listing.entries[0].relative,
            PathBuf::from("sub").join("a.bin")
        );

        delete_phone_file(&phone, Path::new("sub/a.bin")).unwrap();
        assert!(!phone.join("sub").join("a.bin").exists());
        assert!(delete_phone_file(&phone, Path::new("sub")).is_err());
        assert!(delete_phone_file(&phone, Path::new("../outside")).is_err());
    }

    #[test]
    fn cache_put_enforces_quota_and_evicts_oldest_files() {
        let temp = TempDir::new("cache");
        let phone = temp.path.join("phone");
        let local = temp.path.join("local");
        fs::create_dir_all(&phone).unwrap();
        fs::create_dir_all(&local).unwrap();
        let cache = Path::new("HyperDriveX-Cache");
        let quota = 300_u64;
        let base = SystemTime::now() - Duration::from_secs(10_000);
        let file_a = local.join("a.bin");
        let file_b = local.join("b.bin");
        let file_c = local.join("c.bin");
        write_file(&file_a, &[1_u8; 150]);
        write_file(&file_b, &[2_u8; 150]);
        write_file(&file_c, &[3_u8; 100]);
        File::options()
            .write(true)
            .open(&file_a)
            .unwrap()
            .set_modified(base)
            .unwrap();
        File::options()
            .write(true)
            .open(&file_b)
            .unwrap()
            .set_modified(base + Duration::from_secs(60))
            .unwrap();
        File::options()
            .write(true)
            .open(&file_c)
            .unwrap()
            .set_modified(base + Duration::from_secs(120))
            .unwrap();

        let first = cache_put(&file_a, &phone, cache, quota, &mut |_, _| {}).unwrap();
        assert_eq!(first.evicted_files, 0);
        let second = cache_put(&file_b, &phone, cache, quota, &mut |_, _| {}).unwrap();
        assert_eq!(second.evicted_files, 0);
        let before = cache_stats(&phone, cache).unwrap();
        assert_eq!(
            before,
            CacheStats {
                exists: true,
                files: 2,
                bytes: 300
            }
        );

        let third = cache_put(&file_c, &phone, cache, quota, &mut |_, _| {}).unwrap();
        assert_eq!(third.evicted_files, 1);
        assert!(!phone.join("HyperDriveX-Cache").join("a.bin").exists());
        assert!(phone.join("HyperDriveX-Cache").join("b.bin").exists());
        assert!(phone.join("HyperDriveX-Cache").join("c.bin").exists());
        let after = cache_stats(&phone, cache).unwrap();
        assert_eq!(
            after,
            CacheStats {
                exists: true,
                files: 2,
                bytes: 250
            }
        );

        write_file(&file_c, &[9_u8; 80]);
        let replaced = cache_put(&file_c, &phone, cache, quota, &mut |_, _| {}).unwrap();
        assert_eq!(replaced.evicted_files, 0);
        assert_eq!(
            fs::read(phone.join("HyperDriveX-Cache").join("c.bin")).unwrap(),
            vec![9_u8; 80]
        );
        let stats = cache_stats(&phone, cache).unwrap();
        assert_eq!(
            stats,
            CacheStats {
                exists: true,
                files: 2,
                bytes: 230
            }
        );

        let huge = local.join("huge.bin");
        write_file(&huge, &[0_u8; 301]);
        assert!(cache_put(&huge, &phone, cache, quota, &mut |_, _| {}).is_err());
        assert_eq!(cache_stats(&phone, cache).unwrap(), stats);

        let inside_cache = phone
            .join("HyperDriveX-Cache")
            .join("nested")
            .join("inside.bin");
        write_file(&inside_cache, &[4_u8; 10]);
        assert!(
            cache_put(&inside_cache, &phone, cache, quota, &mut |_, _| {}).is_err(),
            "cache source must not be inside the cache folder"
        );
        let stats_after = cache_stats(&phone, cache).unwrap();
        assert_eq!(stats_after.files, 2);
        assert_eq!(stats_after.bytes, 230);
    }

    #[test]
    fn staging_collisions_and_file_ancestors_are_rejected_without_clobbering() {
        let temp = TempDir::new("safety");
        let phone = temp.path.join("phone");
        let local = temp.path.join("local");
        fs::create_dir_all(&phone).unwrap();
        fs::create_dir_all(&local).unwrap();
        let source = local.join("data.bin");
        write_file(&source, b"new-data");

        let stale_part = phone.join("data.bin.hdx-part");
        write_file(&stale_part, b"stale-part");
        assert!(copy_to_phone(&source, &phone, Path::new("data.bin"), &mut |_, _| {}).is_err());
        assert_eq!(fs::read(&stale_part).unwrap(), b"stale-part");
        assert!(!phone.join("data.bin").exists());

        let stale_gz_part = phone.join("data.bin.gz.hdx-part");
        write_file(&stale_gz_part, b"stale-gz-part");
        assert!(compress_to_phone(&source, &phone, Path::new("data.bin"), &mut |_, _| {}).is_err());
        assert_eq!(fs::read(&stale_gz_part).unwrap(), b"stale-gz-part");
        assert!(!phone.join("data.bin.gz").exists());

        let direct_part = temp.path.join("direct.hdx-part");
        write_file(&direct_part, b"keep");
        assert!(create_part_file(&direct_part).is_err());
        assert_eq!(fs::read(&direct_part).unwrap(), b"keep");

        write_file(&phone.join("blocker"), b"plain-file");
        assert!(create_folder(&phone, Path::new("blocker/child")).is_err());
        assert!(copy_to_phone(
            &source,
            &phone,
            Path::new("blocker/child.bin"),
            &mut |_, _| {}
        )
        .is_err());
        assert_eq!(fs::read(phone.join("blocker")).unwrap(), b"plain-file");

        assert_eq!(
            cache_stats(&phone, Path::new("NoSuchCache")).unwrap(),
            CacheStats::default()
        );
        assert!(create_folder(&phone, Path::new("")).is_err());
    }

    #[test]
    fn quota_parsing_is_bounded() {
        assert_eq!(parse_quota_mib(" 1 ").unwrap(), 1024 * 1024);
        assert_eq!(parse_quota_mib("1024").unwrap(), 1024 * 1024 * 1024);
        assert!(parse_quota_mib("0").is_err());
        assert!(parse_quota_mib("abc").is_err());
        assert!(parse_quota_mib("1048577").is_err());
    }

    #[test]
    fn runner_reports_finished_and_failed_events() {
        let temp = TempDir::new("runner");
        let phone = temp.path.join("phone");
        fs::create_dir_all(&phone).unwrap();
        let source = temp.path.join("file.bin");
        write_file(&source, &[7_u8; 1024]);
        let runner = PhoneTaskRunner::spawn(egui::Context::default()).unwrap();
        runner
            .submit(
                1,
                PhoneTaskRequest::CopyToPhone {
                    local_file: source.clone(),
                    phone_root: phone.clone(),
                    relative_dest: PathBuf::from("copy.bin"),
                },
            )
            .unwrap();
        runner
            .submit(
                2,
                PhoneTaskRequest::CopyToPhone {
                    local_file: temp.path.join("missing.bin"),
                    phone_root: phone.clone(),
                    relative_dest: PathBuf::from("missing.bin"),
                },
            )
            .unwrap();

        let mut finished = false;
        let mut failed = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while (!finished || !failed) && Instant::now() < deadline {
            while let Some(event) = runner.try_recv() {
                match event {
                    PhoneTaskEvent::Finished { id: 1, summary } => {
                        assert!(summary.contains("copy.bin"));
                        finished = true;
                    }
                    PhoneTaskEvent::Failed { id: 2, .. } => failed = true,
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(finished, "copy task did not finish");
        assert!(failed, "missing-file task did not fail");
        assert_eq!(fs::read(phone.join("copy.bin")).unwrap(), vec![7_u8; 1024]);
    }

    #[test]
    fn runner_handles_folder_browse_and_cache_requests_in_order() {
        let temp = TempDir::new("runner-browse");
        let phone = temp.path.join("phone");
        fs::create_dir_all(&phone).unwrap();
        write_file(&phone.join("remove-me.txt"), b"x");
        let runner = PhoneTaskRunner::spawn(egui::Context::default()).unwrap();
        runner
            .submit(
                21,
                PhoneTaskRequest::CreateFolder {
                    phone_root: phone.clone(),
                    relative_dir: PathBuf::from("Made"),
                },
            )
            .unwrap();
        runner
            .submit(
                22,
                PhoneTaskRequest::DeleteFile {
                    phone_root: phone.clone(),
                    relative_file: PathBuf::from("remove-me.txt"),
                },
            )
            .unwrap();
        runner
            .submit_browse(31, phone.clone(), PathBuf::new())
            .unwrap();
        runner
            .submit_cache_stats(32, phone.clone(), PathBuf::from("HyperDriveX-Cache"))
            .unwrap();

        let mut created = false;
        let mut deleted = false;
        let mut listing = None;
        let mut cache = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while (!created || !deleted || listing.is_none() || cache.is_none())
            && Instant::now() < deadline
        {
            while let Some(event) = runner.try_recv() {
                match event {
                    PhoneTaskEvent::Finished { id: 21, summary } => {
                        assert!(summary.contains("Made"));
                        created = true;
                    }
                    PhoneTaskEvent::Finished { id: 22, summary } => {
                        assert!(summary.contains("remove-me.txt"));
                        deleted = true;
                    }
                    PhoneTaskEvent::Listing {
                        request_id: 31,
                        result,
                    } => listing = Some(result.unwrap()),
                    PhoneTaskEvent::CacheStats {
                        request_id: 32,
                        result,
                    } => cache = Some(result.unwrap()),
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(created && deleted, "folder tasks did not finish");
        let listing = listing.unwrap();
        let names: Vec<&str> = listing
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec!["Made"]);
        assert_eq!(cache.unwrap(), CacheStats::default());
    }
}
