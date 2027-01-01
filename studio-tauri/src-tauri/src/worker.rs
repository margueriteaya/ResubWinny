use crate::models::TaskEvent;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone)]
pub struct TaskEventEmitter {
    app: AppHandle,
    job_id: Option<String>,
}

impl TaskEventEmitter {
    pub fn new(app: AppHandle, job_id: Option<String>) -> Self {
        Self { app, job_id }
    }

    pub fn emit(
        &self,
        kind: &str,
        message: impl Into<String>,
        bytes_read: Option<u64>,
        captions: Option<u64>,
        warnings: Option<u64>,
        output: Option<String>,
    ) {
        self.emit_with_details(
            kind,
            format!("task.{kind}"),
            BTreeMap::new(),
            message,
            bytes_read,
            captions,
            warnings,
            output,
        );
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the fields mirror the stable worker event contract"
    )]
    pub fn emit_with_details(
        &self,
        kind: &str,
        code: impl Into<String>,
        parameters: BTreeMap<String, Value>,
        message: impl Into<String>,
        bytes_read: Option<u64>,
        captions: Option<u64>,
        warnings: Option<u64>,
        output: Option<String>,
    ) {
        let _ = self.app.emit(
            "task-event",
            TaskEvent {
                job_id: self.job_id.clone(),
                kind: kind.into(),
                code: code.into(),
                parameters,
                message: message.into(),
                bytes_read,
                captions,
                warnings,
                output,
            },
        );
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(crate) fn worker_binary_name() -> String {
    format!("arib-caption-worker{}", std::env::consts::EXE_SUFFIX)
}

fn resolve_worker_path(
    env_worker: Option<&Path>,
    resource_dir: Option<&Path>,
    dev_candidates: &[PathBuf],
) -> Result<PathBuf, String> {
    if let Some(path) = env_worker
        && path.exists()
    {
        return Ok(path.to_path_buf());
    }
    let binary_name = worker_binary_name();
    if let Some(resource_dir) = resource_dir {
        let candidate = resource_dir.join(&binary_name);
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    for candidate in dev_candidates {
        if candidate.exists() {
            return Ok(candidate.clone());
        }
    }
    Err("ARIB worker was not found. Build crates/arib-caption-worker first, or set RESUBWINNY_WORKER.".into())
}

#[cfg(debug_assertions)]
fn dev_worker_candidates() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    dev_worker_candidates_for_root(&root)
}

#[cfg(not(debug_assertions))]
fn dev_worker_candidates() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(any(debug_assertions, test))]
fn dev_worker_candidates_for_root(root: &Path) -> Vec<PathBuf> {
    let binary_name = worker_binary_name();
    vec![
        root.join("build/cargo/release").join(&binary_name),
        root.join("build/cargo/debug").join(&binary_name),
    ]
}

pub fn worker_path(app: Option<&AppHandle>) -> Result<PathBuf, String> {
    let env_worker = std::env::var_os("RESUBWINNY_WORKER").map(PathBuf::from);
    let resource_dir = app.and_then(|app| app.path().resource_dir().ok());
    let dev_candidates = dev_worker_candidates();
    resolve_worker_path(
        env_worker.as_deref(),
        resource_dir.as_deref(),
        &dev_candidates,
    )
}

pub fn worker_command(app: Option<&AppHandle>) -> Result<Command, String> {
    Ok(command_for_worker_path(&worker_path(app)?))
}

fn command_for_worker_path(path: &Path) -> Command {
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::{
        command_for_worker_path, dev_worker_candidates, dev_worker_candidates_for_root,
        resolve_worker_path, worker_binary_name,
    };
    use std::path::{Path, PathBuf};

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new(name: &str) -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "resubwinny-worker-test-{name}-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn worker_binary_name_uses_platform_exe_suffix() {
        assert_eq!(
            worker_binary_name(),
            format!("arib-caption-worker{}", std::env::consts::EXE_SUFFIX)
        );
    }

    #[test]
    fn resolve_worker_path_prefers_env_then_resource_dir_then_dev_candidates() {
        let temp = TempRoot::new("precedence");
        let binary_name = worker_binary_name();
        let env_bin = temp.0.join("custom-worker.bin");
        let resource_dir = temp.0.join("resources");
        let resource_bin = resource_dir.join(&binary_name);
        let release_dir = temp.0.join("build/cargo/release");
        let debug_dir = temp.0.join("build/cargo/debug");
        std::fs::create_dir_all(&resource_dir).expect("resource dir");
        std::fs::create_dir_all(&release_dir).expect("release dir");
        std::fs::create_dir_all(&debug_dir).expect("debug dir");
        let release_bin = release_dir.join(&binary_name);
        let debug_bin = debug_dir.join(&binary_name);
        std::fs::write(&env_bin, b"env").expect("env bin");
        std::fs::write(&resource_bin, b"res").expect("res bin");
        std::fs::write(&release_bin, b"rel").expect("rel bin");
        std::fs::write(&debug_bin, b"dbg").expect("dbg bin");

        let dev_candidates = dev_worker_candidates_for_root(&temp.0);
        assert_eq!(
            resolve_worker_path(Some(&env_bin), Some(&resource_dir), &dev_candidates).unwrap(),
            env_bin
        );
        assert_eq!(
            resolve_worker_path(None, Some(&resource_dir), &dev_candidates).unwrap(),
            resource_bin
        );
        std::fs::remove_file(&resource_bin).expect("remove resource bin");
        assert_eq!(
            resolve_worker_path(None, Some(&resource_dir), &dev_candidates).unwrap(),
            release_bin
        );
        std::fs::remove_file(&release_bin).expect("remove release bin");
        assert_eq!(
            resolve_worker_path(None, Some(&resource_dir), &dev_candidates).unwrap(),
            debug_bin
        );
    }

    #[test]
    fn resolve_worker_path_without_dev_candidates_does_not_probe_workspace_fallback() {
        let temp = TempRoot::new("no-dev-fallback");
        let binary_name = worker_binary_name();
        let release_dir = temp.0.join("build/cargo/release");
        std::fs::create_dir_all(&release_dir).expect("release dir");
        std::fs::write(release_dir.join(&binary_name), b"rel").expect("rel bin");
        let empty_resource_dir = temp.0.join("empty-resources");
        std::fs::create_dir_all(&empty_resource_dir).expect("empty resource dir");

        let error = resolve_worker_path(None, Some(&empty_resource_dir), &[])
            .expect_err("empty dev_candidates must not resolve workspace fallback");
        assert!(error.contains("ARIB worker was not found"));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_disables_dev_worker_candidates() {
        assert!(dev_worker_candidates().is_empty());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_build_exposes_dev_worker_candidates_under_build_cargo() {
        let candidates = dev_worker_candidates();
        assert_eq!(candidates.len(), 2);
        assert!(
            candidates[0].ends_with(Path::new("build/cargo/release").join(worker_binary_name()))
        );
        assert!(candidates[1].ends_with(Path::new("build/cargo/debug").join(worker_binary_name())));
    }

    #[test]
    fn command_for_worker_path_targets_resolved_binary() {
        let target = Path::new("C:/tools/arib-caption-worker.exe");
        let command = command_for_worker_path(target);
        assert_eq!(command.get_program(), target.as_os_str());
    }
}
