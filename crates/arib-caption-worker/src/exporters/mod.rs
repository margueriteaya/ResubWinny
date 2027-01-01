use crate::*;

mod ass;
mod ass_rich;
mod b24;
mod evidence;
mod ruby_layout;
mod text;
mod ttml;

pub(crate) use ass::*;
#[cfg(test)]
pub(crate) use ass_rich::bundled_ass_font;
pub(crate) use b24::*;
pub(crate) use evidence::*;
pub(crate) use text::*;
pub(crate) use ttml::*;

pub(crate) fn export_text(value: &str, options: &ConversionOptions) -> String {
    crate::caption_features::filtered_text(
        value,
        options.preserve_gaiji,
        options.preserve_accessibility,
    )
}

pub(crate) fn export_ttml_text(
    value: &str,
    style: &TtmlCaptionStyle,
    source: Option<&TtmlCaptionSource>,
    additional_accessibility_ranges: &[std::ops::Range<usize>],
    accessibility_resolved: bool,
    options: &ConversionOptions,
) -> String {
    let resource_backed = style
        .font_resource
        .as_deref()
        .and_then(subt_resource_index)
        .is_some();
    let retained = if accessibility_resolved {
        let mut retained = vec![true; value.chars().count()];
        if !options.preserve_accessibility {
            let length = retained.len();
            for range in additional_accessibility_ranges {
                retained[range.start.min(length)..range.end.min(length)].fill(false);
            }
        }
        retained
    } else {
        crate::caption_features::retained_characters_with_accessibility_ranges(
            value,
            true,
            options.preserve_accessibility,
            additional_accessibility_ranges,
        )
    };
    let text = value
        .chars()
        .enumerate()
        .filter_map(|(index, character)| {
            if !retained.get(index).copied().unwrap_or(false) {
                return None;
            }
            if !resource_backed || ttml_drcs_kind(character).is_none() {
                return Some(character.to_string());
            }
            if !options.preserve_drcs {
                return None;
            }
            let key = ttml_drcs_mapping_key(
                source,
                subt_resource_index(style.font_resource.as_deref()?)?,
                character as u32,
            );
            if options.drcs_mode == DrcsMode::UseUserMapping
                && let Some(replacement) = key
                    .as_ref()
                    .and_then(|key| options.ttml_drcs_replacements.get(key))
                    .filter(|replacement| !replacement.is_empty())
            {
                return Some(replacement.clone());
            }
            Some(character.to_string())
        })
        .collect::<String>();
    export_text(&text, options)
}

use std::sync::atomic::{AtomicU64, Ordering};

static PART_SEQUENCE: AtomicU64 = AtomicU64::new(1);

pub(crate) fn unique_part_path(target: &Path) -> PathBuf {
    let seq = PART_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mut os = target.as_os_str().to_os_string();
    os.push(format!(".{}.{seq}.part", std::process::id()));
    PathBuf::from(os)
}

pub(crate) fn create_unique_part_file(target: &Path) -> io::Result<(PathBuf, File)> {
    for _ in 0..16 {
        let part = unique_part_path(target);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
        {
            Ok(file) => return Ok((part, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temp file for {}",
            target.display()
        ),
    ))
}

pub(crate) fn write_unique_part_file(target: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let (part, mut file) = create_unique_part_file(target)?;
    let write_result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&part);
        return Err(error);
    }
    Ok(part)
}

pub(crate) fn finish_buf_writer(writer: BufWriter<File>) -> io::Result<()> {
    let file = writer.into_inner().map_err(|error| error.into_error())?;
    file.sync_all()?;
    drop(file);
    Ok(())
}

pub(crate) struct TempPartGuard {
    path: Option<PathBuf>,
}

impl TempPartGuard {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub(crate) fn disarm(&mut self) -> Option<PathBuf> {
        self.path.take()
    }
}

impl Drop for TempPartGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) struct PartWriter {
    writer: Option<BufWriter<File>>,
    path: PathBuf,
    guard: TempPartGuard,
}

impl PartWriter {
    pub(crate) fn create(target: &Path) -> io::Result<Self> {
        let (path, file) = create_unique_part_file(target)?;
        Ok(Self {
            writer: Some(BufWriter::new(file)),
            guard: TempPartGuard::new(path.clone()),
            path,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn writer_mut(&mut self) -> &mut BufWriter<File> {
        self.writer
            .as_mut()
            .expect("PartWriter accessed after writer was finished")
    }

    pub(crate) fn finish_writer(&mut self) -> io::Result<()> {
        if let Some(writer) = self.writer.take() {
            finish_buf_writer(writer)?;
        }
        Ok(())
    }

    pub(crate) fn publish(mut self, output: &Path, overwrite: bool) -> io::Result<()> {
        if let Some(writer) = self.writer.take() {
            finish_buf_writer(writer)?;
        }
        let result = publish_file(&self.path, output, overwrite);
        self.guard.disarm();
        result
    }
}

#[cfg(windows)]
unsafe extern "system" {
    fn MoveFileExW(lpExistingFileName: *const u16, lpNewFileName: *const u16, dwFlags: u32) -> i32;
}

#[cfg(windows)]
fn to_wide_null(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("path contains interior NUL byte: {}", path.display()),
        ));
    }
    wide.push(0);
    Ok(wide)
}

#[cfg(windows)]
fn replace_file_platform(temporary: &Path, output: &Path, overwrite: bool) -> io::Result<()> {
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_FILE_EXISTS: i32 = 80;
    const ERROR_ALREADY_EXISTS: i32 = 183;

    let src = to_wide_null(temporary)?;
    let dst = to_wide_null(output)?;
    let flags = MOVEFILE_WRITE_THROUGH
        | if overwrite {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    for attempt in 0..16_u64 {
        // SAFETY: `src` and `dst` are valid NUL-terminated UTF-16 buffers
        // with no interior NULs that outlive this synchronous Win32 call.
        let ok = unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), flags) };
        if ok != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        let raw = error.raw_os_error();
        if !overwrite && matches!(raw, Some(ERROR_FILE_EXISTS) | Some(ERROR_ALREADY_EXISTS)) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, error));
        }
        if matches!(
            raw,
            Some(ERROR_SHARING_VIOLATION) | Some(ERROR_ACCESS_DENIED)
        ) && attempt < 15
        {
            std::thread::sleep(std::time::Duration::from_millis(2 + attempt));
            continue;
        }
        return Err(error);
    }
    unreachable!()
}

#[cfg(not(windows))]
fn replace_file_platform(temporary: &Path, output: &Path, overwrite: bool) -> io::Result<()> {
    if overwrite {
        fs::rename(temporary, output)
    } else {
        match fs::hard_link(temporary, output) {
            Ok(()) => fs::remove_file(temporary),
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                if output.exists() {
                    Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("output file {} already exists", output.display()),
                    ))
                } else {
                    fs::rename(temporary, output)
                }
            }
            Err(error) => Err(error),
        }
    }
}

pub(crate) fn publish_file(temporary: &Path, output: &Path, overwrite: bool) -> io::Result<()> {
    if !overwrite && output.exists() {
        let _ = fs::remove_file(temporary);
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("output file {} already exists", output.display()),
        ));
    }
    if let Err(error) = replace_file_platform(temporary, output, overwrite) {
        let _ = fs::remove_file(temporary);
        return Err(error);
    }
    Ok(())
}
