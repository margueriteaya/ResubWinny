use crate::{
    jobs::{
        JobState, mark_artifacts, mark_job_state, record_completed_artifact, record_diagnostic,
        record_diagnostic_with_parameters, source_checkpoint_identity, write_artifacts,
        write_checkpoint,
    },
    models::{
        ArtifactRecord, CheckpointRecord, DrcsMappingInput, ExportPreservation, ExportSelection,
    },
    state::AppState,
    worker::{TaskEventEmitter, worker_command},
};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager, State};

static DRCS_MAP_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static PREVIEW_INDEX_SEQUENCE: AtomicU64 = AtomicU64::new(1);

struct TempDirCleanup(Option<PathBuf>);

impl Drop for TempDirCleanup {
    fn drop(&mut self) {
        if let Some(directory) = self.0.take() {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

pub(crate) fn shutdown_worker(state: &AppState) {
    if let Ok(mut paused) = state.queue_paused.lock() {
        *paused = true;
    }
    let child = state.child.lock().ok().and_then(|mut slot| slot.take());
    if let Some(mut child) = child {
        state.forced_cancel.store(true, Ordering::Release);
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub(crate) fn derive_sidecar_path(output: &Path, suffix: &str) -> PathBuf {
    caption_semantics::sidecar_path::derive_sidecar_path(output, suffix)
}

fn append_part_suffix(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn looks_like_tlv_bytes(bytes: &[u8]) -> bool {
    const MIN_SYNC_HITS: usize = 3;
    let is_ts = [188_usize, 192].into_iter().any(|stride| {
        let sync_offset = if stride == 192 { 4 } else { 0 };
        bytes.windows(stride * MIN_SYNC_HITS).any(|window| {
            (0..MIN_SYNC_HITS).all(|index| window[index * stride + sync_offset] == 0x47)
        })
    });
    if is_ts {
        return false;
    }
    bytes
        .iter()
        .enumerate()
        .filter_map(|(offset, value)| (*value == 0x7f).then_some(offset))
        .any(|offset| {
            let mut position = offset;
            let mut packets = 0_usize;
            while let Some(header) = bytes.get(position..position.saturating_add(4)) {
                if header[0] != 0x7f {
                    break;
                }
                let length = usize::from(u16::from_be_bytes([header[2], header[3]]));
                let Some(next) = position.checked_add(4 + length) else {
                    break;
                };
                if next > bytes.len() {
                    break;
                }
                packets += 1;
                if packets >= MIN_SYNC_HITS {
                    return true;
                }
                position = next;
            }
            false
        })
}

fn is_tlv_source(source: &Path, logical_track: Option<&str>) -> bool {
    if let Some(track) = logical_track {
        if track.starts_with("tlv-mmtp:") {
            return true;
        }
        if track.starts_with("b24:")
            || track.starts_with("mpeg-ts-ttml:")
            || track.starts_with("m2ts-ttml:")
        {
            return false;
        }
    }
    if let Some(ext) = source.extension().and_then(|value| value.to_str()) {
        if ext.eq_ignore_ascii_case("tlv")
            || ext.eq_ignore_ascii_case("mmt")
            || ext.eq_ignore_ascii_case("mmtp")
        {
            return true;
        }
        if ext.eq_ignore_ascii_case("ts")
            || ext.eq_ignore_ascii_case("m2ts")
            || ext.eq_ignore_ascii_case("mts")
        {
            return false;
        }
    }
    let Ok(mut file) = fs::File::open(source) else {
        return false;
    };
    let mut buffer = vec![0_u8; 64 * 1024];
    let Ok(read) = file.read(&mut buffer) else {
        return false;
    };
    looks_like_tlv_bytes(&buffer[..read])
}

fn build_initial_artifacts(
    output: &Path,
    source: &Path,
    logical_track: Option<&str>,
    selection: &ExportSelection,
    raw: bool,
    drcs_report: bool,
) -> Vec<ArtifactRecord> {
    let has_format = |name: &str| selection.formats.iter().any(|format| format == name);
    let mut artifacts = Vec::new();
    for (format, kind, path) in [
        ("ASS", "ass", output.to_path_buf()),
        ("TTML", "ttml", derive_sidecar_path(output, "ttml")),
        ("SRT", "srt", derive_sidecar_path(output, "srt")),
        ("WebVTT", "webvtt", derive_sidecar_path(output, "vtt")),
        (
            "JSON",
            "archive",
            derive_sidecar_path(output, "caption.jsonl"),
        ),
    ] {
        if has_format(format) {
            artifacts.push(ArtifactRecord {
                kind: kind.into(),
                temporary_path: append_part_suffix(&path).to_string_lossy().into_owned(),
                existed_before_start: path.exists(),
                path: path.to_string_lossy().into_owned(),
                status: "pending".into(),
            });
        }
    }
    if has_format("Raw Data") || raw {
        let raw_suffix = if is_tlv_source(source, logical_track) {
            "caption.mmtp.jsonl"
        } else {
            "caption.pes.jsonl"
        };
        let raw_path = derive_sidecar_path(output, raw_suffix);
        artifacts.push(ArtifactRecord {
            kind: "raw-evidence".into(),
            temporary_path: append_part_suffix(&raw_path).to_string_lossy().into_owned(),
            existed_before_start: raw_path.exists(),
            path: raw_path.to_string_lossy().into_owned(),
            status: "pending".into(),
        });
    }
    if drcs_report {
        let drcs = derive_sidecar_path(output, "drcs.json");
        artifacts.push(ArtifactRecord {
            kind: "drcs-report".into(),
            path: drcs.to_string_lossy().into_owned(),
            temporary_path: append_part_suffix(&drcs).to_string_lossy().into_owned(),
            status: "pending".into(),
            existed_before_start: drcs.exists(),
        });
    }
    artifacts
}

fn prepare_task_drcs_map(
    app_data_dir: &Path,
    job_id: Option<&str>,
    mappings: &[DrcsMappingInput],
) -> Result<Option<(PathBuf, TempDirCleanup)>, String> {
    let replacements: serde_json::Map<String, serde_json::Value> = mappings
        .iter()
        .filter(|m| m.action == "character" && !m.text.trim().is_empty())
        .filter_map(|m| character_mapping_key(&m.id).map(|key| (key, m.text.clone())))
        .map(|(key, text)| (key, serde_json::Value::String(text)))
        .collect();
    if replacements.is_empty() {
        return Ok(None);
    }
    let scope = job_id
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect::<String>()
        })
        .unwrap_or_else(|| "adhoc".into());
    let seq = DRCS_MAP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let task_dir = app_data_dir
        .join("drcs-maps")
        .join(format!("task-{scope}-{}-{seq}", std::process::id()));
    fs::create_dir_all(&task_dir)
        .map_err(|e| format!("Could not create DRCS mapping directory: {e}"))?;
    let cleanup = TempDirCleanup(Some(task_dir.clone()));
    let map_path = task_dir.join("drcs-map.json");
    let encoded = serde_json::to_vec_pretty(&replacements)
        .map_err(|e| format!("Could not encode DRCS mappings: {e}"))?;
    fs::write(&map_path, encoded).map_err(|e| format!("Could not save DRCS mapping file: {e}"))?;
    Ok(Some((map_path, cleanup)))
}

fn prepare_preview_index_dir(root: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(root)
        .map_err(|error| format!("Could not create preview data directory: {error}"))?;
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let _ = fs::remove_dir_all(&path);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis())
        .unwrap_or_default();
    let seq = PREVIEW_INDEX_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let directory = root.join(format!("{stamp}-{}-{seq}", std::process::id()));
    fs::create_dir(&directory)
        .map_err(|error| format!("Could not create preview data directory: {error}"))?;
    Ok(directory)
}

fn worker_failure_details(
    event: &serde_json::Value,
) -> (String, String, BTreeMap<String, serde_json::Value>) {
    let message = event
        .get("message")
        .and_then(|value| value.as_str())
        .unwrap_or("Worker operation failed.")
        .to_owned();
    let code = event
        .get("code")
        .and_then(|value| value.as_str())
        .unwrap_or("worker.operation_failed")
        .to_owned();
    let parameters = event
        .get("parameters")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    (message, code, parameters)
}

#[allow(
    clippy::too_many_arguments,
    reason = "compatibility entry point mirrors the versioned export IPC contract"
)]
pub fn start_export_impl(
    app: AppHandle,
    state: &Arc<AppState>,
    source: String,
    output: String,
    archive: bool,
    raw: bool,
    drcs_report: bool,
    drcs_mappings: Option<Vec<DrcsMappingInput>>,
    track_id: Option<u16>,
    logical_track: Option<String>,
    job_id: Option<String>,
    export_selection: Option<ExportSelection>,
) -> Result<(), String> {
    if crate::jobs::paths_refer_to_same_location(
        std::path::Path::new(&source),
        std::path::Path::new(&output),
    )? {
        return Err(
            "The output path resolves to the source recording. Choose a different output location."
                .into(),
        );
    }
    let events = TaskEventEmitter::new(app.clone(), job_id.clone());
    let mut slot = state
        .child
        .lock()
        .map_err(|_| "Task state is unavailable")?;
    if slot.is_some() {
        return Err("An export task is already running.".into());
    }
    state.forced_cancel.store(false, Ordering::Release);
    let mut command = worker_command(Some(&app))?;
    command
        .arg("convert")
        .arg(&source)
        .arg(&output)
        .arg("--overwrite")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(track_id) = track_id {
        command.arg("--track-id").arg(format!("0x{track_id:04X}"));
    }
    if let Some(logical_track) = logical_track.as_deref() {
        command.env("RESUBWINNY_LOGICAL_TRACK", logical_track);
    }
    if let Some(job_id) = job_id.as_deref().filter(|value| !value.is_empty()) {
        command.env("RESUBWINNY_JOB_ID", job_id);
    }
    let selection = export_selection.unwrap_or_else(|| ExportSelection {
        formats: if archive {
            vec!["JSON".into()]
        } else if raw {
            vec!["Raw Data".into()]
        } else if output.to_ascii_lowercase().ends_with(".ttml") {
            vec!["TTML".into()]
        } else {
            vec!["ASS".into()]
        },
        preservation: ExportPreservation::default(),
    });
    let checkpoint_identity = source_checkpoint_identity(std::path::Path::new(&source))?;
    let checkpoint_track_id = track_id;
    let has_format = |name: &str| selection.formats.iter().any(|format| format == name);
    if has_format("JSON") {
        command.arg("--archive");
    } else if archive {
        command.arg("--archive-only");
    }
    if has_format("TTML") {
        command.arg("--ttml");
    }
    if has_format("SRT") {
        command.arg("--srt");
    }
    if has_format("WebVTT") {
        command.arg("--webvtt");
    }
    if has_format("Raw Data") || raw {
        command.arg("--raw");
    }
    if !has_format("ASS") {
        command.arg("--no-ass");
    }
    for (preserve, flag) in [
        (selection.preservation.position, "--drop-position"),
        (selection.preservation.color, "--drop-color"),
        (selection.preservation.ruby, "--drop-ruby"),
        (selection.preservation.drcs, "--drop-drcs"),
        (selection.preservation.gaiji, "--drop-gaiji"),
        (selection.preservation.accessibility, "--drop-accessibility"),
    ] {
        if !preserve {
            command.arg(flag);
        }
    }
    if drcs_report {
        command.arg("--drcs-report");
    }
    let mut drcs_map_cleanup: Option<TempDirCleanup> = None;
    if let Some(mappings) = drcs_mappings.filter(|items| {
        items
            .iter()
            .any(|m| m.action == "character" && !m.text.trim().is_empty())
    }) {
        let app_data_dir = app
            .path()
            .app_data_dir()
            .map_err(|error| format!("Could not resolve application data directory: {error}"))?;
        if let Some((map_path, cleanup)) =
            prepare_task_drcs_map(&app_data_dir, job_id.as_deref(), &mappings)?
        {
            drcs_map_cleanup = Some(cleanup);
            command.arg("--drcs-map").arg(map_path);
        }
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start export: {error}"))?;
    if let Some(job_id) = job_id.as_deref().filter(|value| !value.is_empty()) {
        let artifacts = build_initial_artifacts(
            Path::new(&output),
            Path::new(&source),
            logical_track.as_deref(),
            &selection,
            raw,
            drcs_report,
        );
        write_artifacts(&app, job_id, &artifacts);
    }
    let stdout = child.stdout.take().ok_or("Worker stdout is unavailable")?;
    let stderr = child.stderr.take().ok_or("Worker stderr is unavailable")?;
    let shared_state = Arc::clone(state);
    *slot = Some(child);
    drop(slot);
    events.emit(
        "started",
        "Caption extraction started.",
        Some(0),
        Some(0),
        Some(0),
        None,
    );
    let worker_cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_flag = Arc::clone(&worker_cancelled);
    let worker_failed = Arc::new(AtomicBool::new(false));
    let failed_flag = Arc::clone(&worker_failed);
    let stderr_events = events.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            stderr_events.emit("log", format!("worker: {line}"), None, None, None, None);
        }
    });
    let checkpoint_source = source.clone();
    let checkpoint_output = output.clone();
    let (checkpoint_source_size, checkpoint_source_modified, checkpoint_source_fingerprint) =
        checkpoint_identity;
    std::thread::spawn(move || {
        let _drcs_map_cleanup = drcs_map_cleanup;
        let mut last_sequence = None;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            match serde_json::from_str::<serde_json::Value>(&line) {
                Ok(event) => {
                    if event
                        .get("protocolVersion")
                        .and_then(|v| v.as_u64())
                        .is_some_and(|v| v != 1)
                    {
                        let mut parameters = BTreeMap::new();
                        parameters.insert(
                            "actual".into(),
                            event.get("protocolVersion").cloned().unwrap_or_default(),
                        );
                        parameters.insert("expected".into(), serde_json::Value::from(1));
                        record_diagnostic_with_parameters(
                            &app,
                            &shared_state,
                            job_id.as_deref(),
                            "error",
                            "worker.protocol_version",
                            parameters.clone(),
                            "Unsupported worker protocol version.",
                        );
                        events.emit_with_details(
                            "diagnostic",
                            "worker.protocol_version",
                            parameters,
                            "Unsupported worker protocol version.",
                            None,
                            None,
                            None,
                            None,
                        );
                        continue;
                    }
                    if let Some(sequence) = event.get("sequence").and_then(|v| v.as_u64()) {
                        if let Some(previous) =
                            last_sequence.filter(|previous| sequence <= *previous)
                        {
                            let mut parameters = BTreeMap::new();
                            parameters.insert("previous".into(), serde_json::Value::from(previous));
                            parameters.insert("current".into(), serde_json::Value::from(sequence));
                            record_diagnostic_with_parameters(
                                &app,
                                &shared_state,
                                job_id.as_deref(),
                                "error",
                                "worker.sequence",
                                parameters.clone(),
                                "Worker event sequence is out of order.",
                            );
                            events.emit_with_details(
                                "diagnostic",
                                "worker.sequence",
                                parameters,
                                "Worker event sequence is out of order.",
                                None,
                                None,
                                None,
                                None,
                            );
                        }
                        last_sequence = Some(sequence);
                    }
                    let kind = event.get("type").and_then(|v| v.as_str());
                    match kind {
                        Some("progress") => {
                            let bytes_read = event
                                .get("bytes_read")
                                .and_then(|v| v.as_u64())
                                .unwrap_or_default();
                            let captions = event
                                .get("captions")
                                .and_then(|v| v.as_u64())
                                .unwrap_or_default();
                            let warnings = event
                                .get("warnings")
                                .and_then(|v| v.as_u64())
                                .unwrap_or_default();
                            if let Some(job_id) = job_id.as_deref()
                                && write_checkpoint(
                                    &app,
                                    &CheckpointRecord {
                                        job_id: job_id.to_owned(),
                                        source: checkpoint_source.clone(),
                                        output: checkpoint_output.clone(),
                                        bytes_read,
                                        captions,
                                        warnings,
                                        strategy: "full-replay-from-trusted-origin".into(),
                                        updated_at: std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .map(|value| value.as_secs())
                                            .unwrap_or_default(),
                                        source_size: Some(checkpoint_source_size),
                                        source_modified: Some(checkpoint_source_modified),
                                        source_fingerprint: Some(
                                            checkpoint_source_fingerprint.clone(),
                                        ),
                                        track_id: checkpoint_track_id,
                                    },
                                )
                                .is_ok()
                            {
                                events.emit(
                                    "checkpoint-written",
                                    "Task checkpoint updated.",
                                    Some(bytes_read),
                                    Some(captions),
                                    Some(warnings),
                                    None,
                                );
                            }
                            events.emit(
                                "progress",
                                "Processing caption stream…",
                                Some(bytes_read),
                                Some(captions),
                                Some(warnings),
                                None,
                            )
                        }
                        Some("diagnostic") => {
                            let message = event
                                .get("message")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Worker diagnostic.");
                            let code = event
                                .get("code")
                                .and_then(|v| v.as_str())
                                .unwrap_or("worker.diagnostic");
                            let parameters: BTreeMap<String, serde_json::Value> = event
                                .get("parameters")
                                .and_then(|value| serde_json::from_value(value.clone()).ok())
                                .unwrap_or_default();
                            let level = event
                                .get("level")
                                .and_then(|value| value.as_str())
                                .filter(|level| matches!(*level, "info" | "warning"))
                                .unwrap_or("warning");
                            record_diagnostic_with_parameters(
                                &app,
                                &shared_state,
                                job_id.as_deref(),
                                level,
                                code,
                                parameters.clone(),
                                message,
                            );
                            events.emit_with_details(
                                "diagnostic",
                                code,
                                parameters,
                                message,
                                None,
                                None,
                                None,
                                None,
                            );
                        }
                        Some("hello") => events.emit(
                            "hello",
                            "Worker protocol connected.",
                            None,
                            None,
                            None,
                            None,
                        ),
                        Some("stage-changed") => {
                            let stage = event
                                .get("stage")
                                .and_then(|value| value.as_str())
                                .unwrap_or("unknown");
                            events.emit("stage-changed", stage, None, None, None, None)
                        }
                        Some("track-discovered") => events.emit(
                            "track-discovered",
                            "Caption track discovered.",
                            None,
                            None,
                            None,
                            None,
                        ),
                        Some("drcs-discovered") => events.emit(
                            "drcs-discovered",
                            "DRCS glyphs discovered.",
                            None,
                            None,
                            event.get("count").and_then(|value| value.as_u64()),
                            None,
                        ),
                        Some("feature_observed") | Some("feature_summary") => {
                            let kind = event
                                .get("type")
                                .and_then(|value| value.as_str())
                                .unwrap_or("feature_summary");
                            let parameters = [
                                "logicalTrack",
                                "feature",
                                "state",
                                "observedCount",
                                "complete",
                                "details",
                            ]
                            .into_iter()
                            .filter_map(|key| {
                                event.get(key).cloned().map(|value| (key.to_owned(), value))
                            })
                            .collect();
                            events.emit_with_details(
                                kind,
                                format!("task.{kind}"),
                                parameters,
                                "Caption source feature updated.",
                                None,
                                None,
                                None,
                                None,
                            )
                        }
                        Some("checkpoint-written") => events.emit(
                            "checkpoint-written",
                            "Worker checkpoint updated.",
                            None,
                            None,
                            None,
                            None,
                        ),
                        Some("paused") => {
                            mark_job_state(
                                &app,
                                &shared_state,
                                job_id.as_deref(),
                                JobState::Paused,
                            );
                            events.emit("paused", "Export paused.", None, None, None, None)
                        }
                        Some("resumed") => {
                            mark_job_state(
                                &app,
                                &shared_state,
                                job_id.as_deref(),
                                JobState::Running,
                            );
                            events.emit("resumed", "Export resumed.", None, None, None, None)
                        }
                        Some("cancelled") => {
                            cancelled_flag.store(true, Ordering::Relaxed);
                            events.emit("cancelled", "Export cancelled.", None, None, None, None)
                        }
                        Some("artifact-created") => {
                            let kind = event.get("kind").and_then(|value| value.as_str());
                            let path = event.get("path").and_then(|value| value.as_str());
                            if let (Some(kind), Some(path)) = (kind, path) {
                                record_completed_artifact(&app, job_id.as_deref(), kind, path);
                                events.emit(
                                    "artifact-created",
                                    format!("Created {kind} artifact."),
                                    None,
                                    None,
                                    None,
                                    Some(path.to_owned()),
                                );
                            } else {
                                record_diagnostic(
                                    &app,
                                    &shared_state,
                                    job_id.as_deref(),
                                    "warning",
                                    "worker.artifact_invalid",
                                    "Worker reported an artifact without a usable kind or path.",
                                );
                            }
                        }
                        Some("failed") => {
                            failed_flag.store(true, Ordering::Relaxed);
                            let (message, code, parameters) = worker_failure_details(&event);
                            mark_job_state(
                                &app,
                                &shared_state,
                                job_id.as_deref(),
                                JobState::Failed,
                            );
                            record_diagnostic_with_parameters(
                                &app,
                                &shared_state,
                                job_id.as_deref(),
                                "error",
                                &code,
                                parameters.clone(),
                                &message,
                            );
                            events.emit_with_details(
                                "failed", &code, parameters, &message, None, None, None, None,
                            );
                        }
                        _ => events.emit("log", event.to_string(), None, None, None, None),
                    }
                }
                Err(_) => {
                    record_diagnostic(
                        &app,
                        &shared_state,
                        job_id.as_deref(),
                        "warning",
                        "worker.invalid_json",
                        "Worker emitted a non-JSON line.",
                    );
                    events.emit("log", line, None, None, None, None)
                }
            }
        }
        let status = shared_state
            .child
            .lock()
            .ok()
            .and_then(|mut child| child.take())
            .and_then(|mut child| child.wait().ok());
        if let Ok(mut active) = shared_state.active_queue_job.lock()
            && active.as_deref() == job_id.as_deref()
        {
            *active = None;
        }
        if cancelled_flag.load(Ordering::Relaxed)
            || shared_state.forced_cancel.swap(false, Ordering::AcqRel)
        {
            mark_job_state(&app, &shared_state, job_id.as_deref(), JobState::Cancelled);
            mark_artifacts(&app, job_id.as_deref(), "cancelled");
            events.emit("cancelled", "Export cancelled.", None, None, None, None);
        } else if worker_failed.load(Ordering::Relaxed) {
            mark_job_state(&app, &shared_state, job_id.as_deref(), JobState::Failed);
            mark_artifacts(&app, job_id.as_deref(), "failed");
        } else if status.is_some_and(|result| result.success()) {
            mark_job_state(&app, &shared_state, job_id.as_deref(), JobState::Completed);
            mark_artifacts(&app, job_id.as_deref(), "completed");
            events.emit(
                "completed",
                "Caption extraction completed.",
                None,
                None,
                None,
                Some(output),
            );
        } else {
            mark_job_state(&app, &shared_state, job_id.as_deref(), JobState::Failed);
            mark_artifacts(&app, job_id.as_deref(), "failed");
            events.emit(
                "failed",
                "Caption extraction stopped or failed. See the task log for details.",
                None,
                None,
                None,
                None,
            );
        }
    });
    Ok(())
}

fn character_mapping_key(id: &str) -> Option<String> {
    if id.starts_with("b62:sha256:") {
        return Some(id.to_owned());
    }
    id.split_once('-').map(|(code, _)| code.to_owned())
}

#[cfg(test)]
mod contract_tests {
    use super::{
        build_initial_artifacts, character_mapping_key, derive_sidecar_path,
        prepare_preview_index_dir, prepare_task_drcs_map, shutdown_worker, worker_failure_details,
    };
    use crate::{
        models::{DrcsMappingInput, ExportPreservation, ExportSelection},
        state::AppState,
    };
    use std::{
        io::Read,
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::atomic::Ordering,
    };

    struct TestTempDir(PathBuf);

    impl TestTempDir {
        fn new(label: &str) -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "resubwinny-export-test-{label}-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create test temp dir");
            Self(dir)
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn character_mapping_keys_preserve_scoped_b62_ids_and_legacy_b24_codes() {
        let b62 = format!("b62:sha256:{}:u+E000", "a".repeat(64));
        assert_eq!(character_mapping_key(&b62), Some(b62));
        assert_eq!(character_mapping_key("0x2A7F-3"), Some("0x2A7F".to_owned()));
        assert_eq!(
            character_mapping_key("not-a-report-id"),
            Some("not".to_owned())
        );
    }

    #[test]
    fn export_conflict_keeps_its_structured_parameters() {
        let event = serde_json::json!({
            "type": "failed",
            "code": "export_conflict",
            "message": "fallback text",
            "parameters": {
                "formats": ["ASS", "SRT"],
                "feature": "ruby",
                "logicalTrack": "service=1:component=48:lang=jpn",
                "availableActions": ["disable_preservation:ruby", "remove_format"]
            }
        });

        let (message, code, parameters) = worker_failure_details(&event);

        assert_eq!(message, "fallback text");
        assert_eq!(code, "export_conflict");
        assert_eq!(parameters["formats"], serde_json::json!(["ASS", "SRT"]));
        assert_eq!(parameters["feature"], "ruby");
        assert_eq!(
            parameters["logicalTrack"],
            "service=1:component=48:lang=jpn"
        );
        assert_eq!(parameters["availableActions"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn shutdown_worker_terminates_active_child_and_pauses_queue() {
        #[cfg(windows)]
        let mut command = {
            use std::os::windows::process::CommandExt;
            let mut cmd = Command::new("findstr");
            cmd.arg("^");
            cmd.creation_flags(0x0800_0000);
            cmd
        };
        #[cfg(not(windows))]
        let mut command = Command::new("cat");

        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn blocking helper child");
        let _keep_stdin_open = child.stdin.take().expect("piped stdin");
        let mut stdout = child.stdout.take().expect("piped stdout");

        let state = AppState::default();
        *state.child.lock().unwrap() = Some(child);

        shutdown_worker(&state);

        assert!(state.child.lock().unwrap().is_none());
        assert!(state.forced_cancel.load(Ordering::Acquire));
        assert!(*state.queue_paused.lock().unwrap());
        let mut output = Vec::new();
        assert_eq!(
            stdout
                .read_to_end(&mut output)
                .expect("stdout EOF after kill"),
            0
        );
    }

    #[test]
    fn derive_sidecar_path_preserves_multi_dot_extensionless_names_and_replaces_known_suffixes() {
        let dotted_dir = Path::new("recordings.2026.11").join("2026.11.25_NHK");
        assert_eq!(
            derive_sidecar_path(&dotted_dir, "ttml"),
            Path::new("recordings.2026.11").join("2026.11.25_NHK.ttml")
        );
        assert_eq!(
            derive_sidecar_path(&dotted_dir, "caption.pes.jsonl"),
            Path::new("recordings.2026.11").join("2026.11.25_NHK.caption.pes.jsonl")
        );
        assert_eq!(
            derive_sidecar_path(&dotted_dir, "drcs.json"),
            Path::new("recordings.2026.11").join("2026.11.25_NHK.drcs.json")
        );

        let ass_output = Path::new("recordings.2026.11").join("2026.11.25_NHK.ass");
        assert_eq!(
            derive_sidecar_path(&ass_output, "srt"),
            Path::new("recordings.2026.11").join("2026.11.25_NHK.srt")
        );
        assert_eq!(
            derive_sidecar_path(
                &Path::new("dir").join("2026.11.25_NHK.caption.mmtp.jsonl"),
                "drcs.json"
            ),
            Path::new("dir").join("2026.11.25_NHK.drcs.json")
        );
    }

    #[test]
    fn prepare_task_drcs_map_writes_under_app_data_dir_and_cleans_up_on_drop() {
        let temp = TestTempDir::new("drcs-map");
        let app_data_dir = temp.0.join("app-data");
        let output_dir = temp.0.join("user-output");
        std::fs::create_dir_all(&output_dir).expect("output dir");

        let mappings = vec![DrcsMappingInput {
            id: "0x2A7F-1".into(),
            action: "character".into(),
            text: "外".into(),
        }];
        let (map_path, cleanup) =
            prepare_task_drcs_map(&app_data_dir, Some("job/1:test"), &mappings)
                .expect("prepare map")
                .expect("map created");

        assert!(map_path.starts_with(app_data_dir.join("drcs-maps")));
        assert!(!map_path.starts_with(&output_dir));
        assert!(map_path.is_file());
        let parsed: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&map_path).expect("read map")).expect("json");
        assert_eq!(parsed["0x2A7F"], "外");
        assert_eq!(
            std::fs::read_dir(&output_dir).expect("output dir").count(),
            0
        );

        let task_dir = map_path.parent().expect("task dir").to_path_buf();
        drop(cleanup);
        assert!(!task_dir.exists());
    }

    #[test]
    fn build_initial_artifacts_emits_single_raw_evidence_for_pes_and_mmtp() {
        let selection = ExportSelection {
            formats: vec!["ASS".into(), "Raw Data".into()],
            preservation: ExportPreservation::default(),
        };
        let output = Path::new("out/2026.11.25_NHK");

        let pes_artifacts = build_initial_artifacts(
            output,
            Path::new("input.ts"),
            Some("b24:service=1:component=30:language=jpn"),
            &selection,
            true,
            false,
        );
        let pes_raw: Vec<_> = pes_artifacts
            .iter()
            .filter(|item| item.kind == "raw-evidence")
            .collect();
        assert_eq!(pes_raw.len(), 1);
        assert_eq!(
            Path::new(&pes_raw[0].path),
            Path::new("out").join("2026.11.25_NHK.caption.pes.jsonl")
        );
        assert_eq!(
            Path::new(&pes_raw[0].temporary_path),
            Path::new("out").join("2026.11.25_NHK.caption.pes.jsonl.part")
        );

        let mmtp_artifacts = build_initial_artifacts(
            output,
            Path::new("input.tlv"),
            Some("tlv-mmtp:asset=stpp:packet=f130"),
            &selection,
            true,
            true,
        );
        let mmtp_raw: Vec<_> = mmtp_artifacts
            .iter()
            .filter(|item| item.kind == "raw-evidence")
            .collect();
        assert_eq!(mmtp_raw.len(), 1);
        assert_eq!(
            Path::new(&mmtp_raw[0].path),
            Path::new("out").join("2026.11.25_NHK.caption.mmtp.jsonl")
        );
        let drcs_report: Vec<_> = mmtp_artifacts
            .iter()
            .filter(|item| item.kind == "drcs-report")
            .collect();
        assert_eq!(drcs_report.len(), 1);
        assert_eq!(
            Path::new(&drcs_report[0].path),
            Path::new("out").join("2026.11.25_NHK.drcs.json")
        );
    }

    #[test]
    fn prepare_preview_index_dir_ignores_locked_historical_subdirs_and_avoids_collisions() {
        let temp = TestTempDir::new("preview-index");
        let root = temp.0.join("preview-index");
        let locked_dir = root.join("old-locked");
        let stale_dir = root.join("old-stale");
        std::fs::create_dir_all(&locked_dir).expect("locked dir");
        std::fs::create_dir_all(&stale_dir).expect("stale dir");
        std::fs::write(stale_dir.join("captions.caption.jsonl"), b"old").expect("stale file");

        let locked_file_path = locked_dir.join("captions.caption.jsonl");
        #[cfg(windows)]
        let locked_handle = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .share_mode(0)
                .open(&locked_file_path)
                .expect("open locked historical file")
        };
        #[cfg(not(windows))]
        let locked_handle = std::fs::File::create(&locked_file_path).expect("open historical file");

        let first = prepare_preview_index_dir(&root).expect("first preview index dir");
        assert!(first.is_dir());
        assert!(!stale_dir.exists());

        let second = prepare_preview_index_dir(&root).expect("second preview index dir");
        assert!(second.is_dir());
        assert_ne!(first, second);

        #[cfg(windows)]
        assert!(locked_dir.exists());

        drop(locked_handle);
    }
}

#[tauri::command]
#[allow(
    clippy::too_many_arguments,
    reason = "parameter names are part of the existing typed Tauri command contract"
)]
pub fn start_export(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    source: String,
    output: String,
    archive: bool,
    raw: bool,
    drcs_report: bool,
    drcs_mappings: Option<Vec<DrcsMappingInput>>,
    track_id: Option<u16>,
    job_id: Option<String>,
    formats: Option<Vec<String>>,
    preservation: Option<ExportPreservation>,
) -> Result<(), String> {
    start_export_impl(
        app,
        state.inner(),
        source,
        output,
        archive,
        raw,
        drcs_report,
        drcs_mappings,
        track_id,
        None,
        job_id,
        formats.map(|formats| ExportSelection {
            formats,
            preservation: preservation.unwrap_or_default(),
        }),
    )
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewIndexStart {
    pub archive_path: String,
}

#[tauri::command]
pub fn start_preview_index(
    app: AppHandle,
    source: String,
    track_id: Option<u16>,
    state: State<'_, Arc<AppState>>,
) -> Result<PreviewIndexStart, String> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Could not resolve preview data directory: {error}"))?
        .join("preview-index");
    let directory = prepare_preview_index_dir(&root)?;
    let output = directory.join("captions.ass");
    let archive = derive_sidecar_path(&output, "caption.jsonl");
    start_export_impl(
        app,
        state.inner(),
        source,
        output.to_string_lossy().into_owned(),
        false,
        false,
        false,
        None,
        track_id,
        None,
        None,
        Some(ExportSelection {
            formats: vec!["JSON".into()],
            preservation: ExportPreservation::default(),
        }),
    )?;
    Ok(PreviewIndexStart {
        archive_path: archive.to_string_lossy().into_owned(),
    })
}

#[tauri::command]
pub fn cancel_export(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    cancel_export_impl(state.inner())
}

#[tauri::command]
pub fn cancel_export_and_wait(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    cancel_export_impl(state.inner())?;
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut forced = false;
    loop {
        let active = state
            .child
            .lock()
            .map_err(|_| "Task state is unavailable")?
            .is_some();
        if !active {
            // The worker reader emits its terminal event immediately after it
            // releases the child slot. Let that event reach the WebView before
            // a replacement source starts another worker session.
            std::thread::sleep(Duration::from_millis(50));
            return Ok(());
        }
        if !forced && Instant::now() >= deadline {
            let mut child = state
                .child
                .lock()
                .map_err(|_| "Task state is unavailable")?;
            if let Some(process) = child.as_mut() {
                state.forced_cancel.store(true, Ordering::Release);
                process.kill().map_err(|error| {
                    format!("Could not force-stop the unresponsive caption task: {error}")
                })?;
            }
            forced = true;
        } else if forced && Instant::now() >= deadline + Duration::from_secs(2) {
            return Err("The caption task remained active after it was force-stopped.".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

pub fn cancel_export_impl(state: &Arc<AppState>) -> Result<(), String> {
    let mut child = state
        .child
        .lock()
        .map_err(|_| "Task state is unavailable")?;
    if let Some(process) = child.as_mut() {
        if let Some(stdin) = process.stdin.as_mut() {
            stdin
                .write_all(br#"{"type":"cancel"}"#)
                .and_then(|_| stdin.write_all(b"\n"))
                .map_err(|error| format!("Could not send cancel message: {error}"))?;
        } else {
            process
                .kill()
                .map_err(|error| format!("Could not stop export: {error}"))?;
        }
    }
    Ok(())
}

pub fn send_control_impl(state: &Arc<AppState>, message: &str) -> Result<(), String> {
    let mut child = state
        .child
        .lock()
        .map_err(|_| "Task state is unavailable")?;
    let process = child.as_mut().ok_or("No export task is running.")?;
    let stdin = process
        .stdin
        .as_mut()
        .ok_or("Worker control channel is unavailable.")?;
    stdin
        .write_all(message.as_bytes())
        .and_then(|_| stdin.write_all(b"\n"))
        .map_err(|error| format!("Could not send worker control message: {error}"))
}

#[tauri::command]
pub fn pause_export(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    send_control_impl(state.inner(), r#"{"type":"pause"}"#)
}

#[tauri::command]
pub fn resume_export(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    send_control_impl(state.inner(), r#"{"type":"resume"}"#)
}
