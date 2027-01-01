use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static PART_SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn unique_part_path(path: &Path) -> PathBuf {
    let seq = PART_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".{}.{seq}.part", std::process::id()));
    PathBuf::from(os)
}

#[cfg(windows)]
fn is_transient_replace_error(error: &windows::core::Error) -> bool {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
    let code = error.code();
    code == ERROR_SHARING_VIOLATION.to_hresult() || code == ERROR_ACCESS_DENIED.to_hresult()
}

#[cfg(windows)]
fn windows_error_to_io(error: windows::core::Error) -> io::Error {
    let raw = error.code().0 as u32;
    if (raw & 0xFFFF_0000) == 0x8007_0000 {
        io::Error::from_raw_os_error((raw & 0xFFFF) as i32)
    } else {
        io::Error::from(error)
    }
}

#[cfg(windows)]
fn replace_file(part: &Path, target: &Path) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::HSTRING;

    let src = HSTRING::from(part.as_os_str());
    let dst = HSTRING::from(target.as_os_str());
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    for attempt in 0..16_u64 {
        // SAFETY: `src` and `dst` are valid NUL-terminated UTF-16 HSTRINGs
        // that outlive this synchronous Win32 call.
        match unsafe { MoveFileExW(&src, &dst, flags) } {
            Ok(()) => return Ok(()),
            Err(error) => {
                if is_transient_replace_error(&error) && attempt < 15 {
                    std::thread::sleep(std::time::Duration::from_millis(2 + attempt));
                    continue;
                }
                return Err(windows_error_to_io(error));
            }
        }
    }
    unreachable!()
}

#[cfg(not(windows))]
fn replace_file(part: &Path, target: &Path) -> io::Result<()> {
    fs::rename(part, target)
}

/// Publishes a complete replacement in the target directory using a per-write
/// unique `.part` file and a single-step atomic replace so concurrent writes
/// never collide and stale `.backup` files cannot block future saves.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let part = unique_part_path(path);
    let write_result = (|| -> io::Result<()> {
        let mut part_file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)?;
        part_file.write_all(bytes)?;
        part_file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&part);
        return Err(error);
    }
    replace_file(&part, path).map_err(|error| {
        let _ = fs::remove_file(&part);
        io::Error::new(
            error.kind(),
            format!("could not publish replacement {}: {error}", path.display()),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::write_atomic;
    use std::path::Path;

    fn has_temp_leftovers(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .expect("read test dir")
            .filter_map(Result::ok)
            .any(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.ends_with(".part")
            })
    }

    #[test]
    fn replaces_existing_json_without_leaving_a_backup() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("resubwinny-storage-{stamp}"));
        std::fs::create_dir_all(&dir).expect("test dir");
        let path = dir.join("state.json");
        std::fs::write(&path, b"old").expect("old value");
        write_atomic(&path, b"new").expect("replacement");
        assert_eq!(std::fs::read(&path).expect("published value"), b"new");
        assert!(!has_temp_leftovers(&dir));
        assert!(!path.with_extension("json.backup").exists());
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn overwrites_existing_target_even_when_stale_backup_exists() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("resubwinny-storage-stale-{stamp}"));
        std::fs::create_dir_all(&dir).expect("test dir");
        let path = dir.join("jobs.json");
        let legacy_backup = path.with_extension("json.backup");
        let suffixed_backup = dir.join("jobs.json.backup");
        std::fs::write(&path, b"old").expect("old target");
        std::fs::write(&legacy_backup, b"stale-backup-1").expect("legacy backup");
        std::fs::write(&suffixed_backup, b"stale-backup-2").expect("suffixed backup");

        write_atomic(&path, b"fresh-payload").expect("overwrite with stale backup present");

        assert_eq!(std::fs::read(&path).expect("read target"), b"fresh-payload");
        assert!(!has_temp_leftovers(&dir));
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn concurrent_writes_from_multiple_threads_do_not_collide() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("resubwinny-storage-concurrent-{stamp}"));
        std::fs::create_dir_all(&dir).expect("test dir");
        let shared_target = dir.join("shared.json");

        std::thread::scope(|scope| {
            for thread_id in 0..8_usize {
                let dir_ref = &dir;
                let shared_ref = &shared_target;
                scope.spawn(move || {
                    let per_thread_target = dir_ref.join(format!("worker-{thread_id}.json"));
                    for iter in 0..25_usize {
                        let shared_payload = format!("{{\"thread\":{thread_id},\"iter\":{iter}}}");
                        write_atomic(shared_ref, shared_payload.as_bytes())
                            .expect("concurrent write to shared target");
                        let thread_payload = format!("{{\"only\":{thread_id},\"iter\":{iter}}}");
                        write_atomic(&per_thread_target, thread_payload.as_bytes())
                            .expect("concurrent write to sibling target");
                    }
                });
            }
        });

        let final_shared = std::fs::read(&shared_target).expect("read final shared");
        let parsed: serde_json::Value =
            serde_json::from_slice(&final_shared).expect("final shared must be valid JSON");
        assert!(parsed.get("thread").is_some() && parsed.get("iter").is_some());
        for thread_id in 0..8_usize {
            let sibling =
                std::fs::read(dir.join(format!("worker-{thread_id}.json"))).expect("read sibling");
            assert_eq!(
                sibling,
                format!("{{\"only\":{thread_id},\"iter\":24}}").as_bytes()
            );
        }
        assert!(!has_temp_leftovers(&dir));
        std::fs::remove_dir_all(dir).expect("cleanup");
    }
}
