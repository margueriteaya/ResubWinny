//! Sidecar and default output path derivation shared by the worker and desktop service.

use std::path::{Path, PathBuf};

const KNOWN_SIDECAR_STEM_SUFFIXES: &[&str] = &[
    ".caption.pes.jsonl",
    ".caption.mmtp.jsonl",
    ".caption.jsonl",
    ".drcs.json",
    ".editable.ass",
    ".ass",
    ".ttml",
    ".srt",
    ".vtt",
    ".jsonl",
];

const KNOWN_CONTAINER_SUFFIXES: &[&str] = &[".m2ts", ".mmtp", ".mts", ".mmt", ".tlv", ".ts"];

fn replace_known_suffix(path: &Path, known_suffixes: &[&str], suffix: &str) -> PathBuf {
    let Some(file_name) = path.file_name() else {
        return path.with_extension(suffix);
    };
    let name = file_name.to_string_lossy();
    let lower = name.to_ascii_lowercase();
    let stem = known_suffixes
        .iter()
        .find_map(|known| {
            lower
                .ends_with(known)
                .then(|| &name[..name.len() - known.len()])
        })
        .unwrap_or(name.as_ref());
    let next_name = format!("{stem}.{suffix}");
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(next_name),
        _ => PathBuf::from(next_name),
    }
}

/// Derives a sibling/sidecar artifact path from `output` without truncating
/// extensionless multi-dot names such as `2026.11.25_NHK`.
pub fn derive_sidecar_path(output: &Path, suffix: &str) -> PathBuf {
    replace_known_suffix(output, KNOWN_SIDECAR_STEM_SUFFIXES, suffix)
}

/// Derives a default output path from a recording `source` path by stripping
/// only known recording container suffixes (`.m2ts`, `.mmtp`, `.mts`, `.mmt`,
/// `.tlv`, `.ts`, case-insensitively) before appending `.{suffix}`.
pub fn derive_default_output_path(source: &Path, suffix: &str) -> PathBuf {
    replace_known_suffix(source, KNOWN_CONTAINER_SUFFIXES, suffix)
}

#[cfg(test)]
mod tests {
    use super::{derive_default_output_path, derive_sidecar_path};
    use std::path::Path;

    #[test]
    fn derive_sidecar_path_preserves_extensionless_multi_dot_stems() {
        let output = Path::new("recordings.2026.11").join("2026.11.25_NHK");
        for suffix in [
            "ttml",
            "srt",
            "vtt",
            "caption.jsonl",
            "caption.pes.jsonl",
            "caption.mmtp.jsonl",
            "drcs",
            "drcs.json",
            "fonts",
            "editable.ass",
        ] {
            assert_eq!(
                derive_sidecar_path(&output, suffix),
                Path::new("recordings.2026.11").join(format!("2026.11.25_NHK.{suffix}"))
            );
        }
        assert_eq!(
            derive_sidecar_path(Path::new("2026.11.25_NHK"), "ttml"),
            Path::new("2026.11.25_NHK.ttml")
        );
    }

    #[test]
    fn derive_sidecar_path_strips_known_suffixes_case_insensitively() {
        assert_eq!(
            derive_sidecar_path(Path::new("dir/episode.01.ass"), "ttml"),
            Path::new("dir/episode.01.ttml")
        );
        assert_eq!(
            derive_sidecar_path(Path::new("dir/episode.01.ASS"), "srt"),
            Path::new("dir/episode.01.srt")
        );
        assert_eq!(
            derive_sidecar_path(Path::new("dir/2026.11.25_NHK.editable.ass"), "vtt"),
            Path::new("dir/2026.11.25_NHK.vtt")
        );
        assert_eq!(
            derive_sidecar_path(
                Path::new("dir/2026.11.25_NHK.caption.mmtp.jsonl"),
                "drcs.json"
            ),
            Path::new("dir/2026.11.25_NHK.drcs.json")
        );
        assert_eq!(
            derive_sidecar_path(
                Path::new("dir/2026.11.25_NHK.caption.pes.jsonl"),
                "caption.jsonl"
            ),
            Path::new("dir/2026.11.25_NHK.caption.jsonl")
        );
        assert_eq!(
            derive_sidecar_path(Path::new("dir/2026.11.25_NHK.DRCS.JSON"), "drcs"),
            Path::new("dir/2026.11.25_NHK.drcs")
        );
        assert_eq!(
            derive_sidecar_path(Path::new("dir/2026.11.25_NHK.TTML"), "fonts"),
            Path::new("dir/2026.11.25_NHK.fonts")
        );
        assert_eq!(
            derive_sidecar_path(Path::new("dir/movie.v2.final"), "srt"),
            Path::new("dir/movie.v2.final.srt")
        );
    }

    #[test]
    fn derive_default_output_path_strips_only_known_container_suffixes() {
        for ext in [
            "ts", "TS", "m2ts", "M2TS", "mts", "tlv", "TLV", "mmt", "mmtp", "MMTP",
        ] {
            let source = Path::new("recordings.2026.11").join(format!("2026.11.25_NHK.{ext}"));
            assert_eq!(
                derive_default_output_path(&source, "ass"),
                Path::new("recordings.2026.11").join("2026.11.25_NHK.ass")
            );
            assert_eq!(
                derive_default_output_path(&source, "caption.mmtp.jsonl"),
                Path::new("recordings.2026.11").join("2026.11.25_NHK.caption.mmtp.jsonl")
            );
        }
        assert_eq!(
            derive_default_output_path(Path::new("2026.11.25_NHK"), "ass"),
            Path::new("2026.11.25_NHK.ass")
        );
        assert_eq!(
            derive_default_output_path(Path::new("2026.11.25_NHK"), "caption.mmtp.jsonl"),
            Path::new("2026.11.25_NHK.caption.mmtp.jsonl")
        );
        assert_eq!(
            derive_default_output_path(Path::new("dir/2026.11.25_NHK.backup"), "ass"),
            Path::new("dir/2026.11.25_NHK.backup.ass")
        );
    }
}
