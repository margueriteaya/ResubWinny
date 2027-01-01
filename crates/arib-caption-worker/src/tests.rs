use super::*;
use base64::Engine;
use std::env;

#[test]
fn archive_only_publishes_the_archive_at_the_requested_target() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let output = std::env::temp_dir().join(format!("archive-only-{stamp}.jsonl"));
    let archive = std::env::temp_dir().join(format!("archive-only-{stamp}.caption.jsonl"));
    fs::write(&output, "[Script Info]\n").expect("temporary primary output");
    fs::write(&archive, "{\"type\":\"arib_caption_studio_archive\"}\n").expect("archive output");
    let mut report = ConversionReport {
        output: output.clone(),
        ass: Some(output.clone()),
        font_directory: None,
        drcs_directory: None,
        drcs_report: None,
        ttml: None,
        archive: Some(archive.clone()),
        raw: None,
        srt: None,
        webvtt: None,
        summary: B24DecodeSummary::default(),
    };

    crate::cli::publish_archive_only(&output, &mut report).expect("publish archive only");

    assert_eq!(report.output, output);
    assert_eq!(report.archive.as_deref(), Some(output.as_path()));
    assert!(!archive.exists());
    assert!(!output.with_extension("jsonl.backup").exists());
    assert!(
        fs::read_to_string(&output)
            .expect("published archive")
            .contains("arib_caption_studio_archive")
    );
    fs::remove_file(output).expect("cleanup");
}

#[test]
fn artifact_events_report_unique_completed_outputs() {
    let report = ConversionReport {
        output: PathBuf::from("captions.ass"),
        ass: Some(PathBuf::from("captions.ass")),
        font_directory: Some(PathBuf::from("captions.fonts")),
        drcs_directory: Some(PathBuf::from("captions.drcs")),
        drcs_report: Some(PathBuf::from("captions.drcs.json")),
        ttml: Some(PathBuf::from("captions.ttml")),
        archive: Some(PathBuf::from("captions.caption.jsonl")),
        raw: Some(PathBuf::from("captions.caption.pes.jsonl")),
        srt: None,
        webvtt: None,
        summary: B24DecodeSummary::default(),
    };
    let events = crate::cli::artifact_events(&report);
    assert_eq!(events.len(), 7);
    assert_eq!(events[0]["kind"], "captions");
    assert_eq!(events[1]["kind"], "font-directory");
    assert!(events.iter().all(|event| event["status"] == "completed"));
}

#[test]
fn ass_font_sidecar_contains_the_bundled_arib_font_and_license() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let output = std::env::temp_dir().join(format!("resubwinny-font-sidecar-{stamp}.ass"));
    let directory = write_ass_font_directory(&output, false).expect("write font sidecar");
    let font = directory.join("rounded-mplus-1m-arib.ttf");
    let license = directory.join("LICENSE.rounded-mplus-1m-arib.txt");
    assert_eq!(fs::read(&font).expect("font"), bundled_ass_font());
    assert!(
        fs::read_to_string(&license)
            .expect("license")
            .contains("Rounded M+ 1m for ARIB")
    );
    fs::remove_dir_all(directory).expect("cleanup");
}

#[test]
fn canonicalises_b62_writing_mode_aliases() {
    assert_eq!(canonical_writing_mode("lrtb"), "horizontal-tb");
    assert_eq!(canonical_writing_mode("rltb"), "horizontal-tb");
    assert_eq!(canonical_writing_mode("tblr"), "vertical-lr");
    assert_eq!(canonical_writing_mode("tbrl"), "vertical-rl");
    assert_eq!(canonical_writing_mode("vertical-rl"), "vertical-rl");
}

#[test]
fn preserves_b62_horizontal_legacy_direction() {
    let captions = parse_ttml_captions(
        "<tt><body><p begin='0s' end='1s' tts:writingMode='rltb'>右から</p></body></tt>",
        0,
    );
    assert_eq!(
        captions[0].style.writing_mode.as_deref(),
        Some("horizontal-tb")
    );
    assert_eq!(captions[0].style.direction.as_deref(), Some("rtl"));

    let explicit = parse_ttml_captions(
        "<tt><body><p begin='0s' end='1s' tts:writingMode='rltb' tts:direction='ltr'>明示</p></body></tt>",
        0,
    );
    assert_eq!(explicit[0].style.direction.as_deref(), Some("ltr"));
}

#[test]
fn preserves_the_element_scope_of_b62_background_colours() {
    let region = parse_ttml_captions(
        r#"<tt xmlns:tts='urn:ebu:tt:style'><head><layout><region xml:id='r1' tts:origin='170px 270px' tts:extent='620px 480px' tts:backgroundColor='#00000080'/></layout></head><body><div><p region='r1' begin='0s' end='1s'>地域</p></div></body></tt>"#,
        0,
    );
    assert_eq!(
        region[0].style.background_scope,
        Some(TtmlBackgroundScope::Region)
    );

    let inline = parse_ttml_captions(
        r#"<tt xmlns:tts='urn:ebu:tt:style'><body><div><p begin='0s' end='1s'><span tts:backgroundColor='#00000080'>行内</span></p></div></body></tt>"#,
        0,
    );
    assert_eq!(
        inline[0].style.background_scope,
        Some(TtmlBackgroundScope::Inline)
    );
}

#[test]
fn b62_layout_golden_fixture_keeps_timing_regions_and_ruby_evidence() {
    let captions = parse_ttml_captions(include_str!("../testdata/golden/b62-layout.xml"), 0);
    let actual = captions
        .iter()
        .map(|caption| {
            serde_json::json!({
                "start_ms": caption.start_ms,
                "end_ms": caption.end_ms,
                "text": caption.text,
                "x": caption.x,
                "y": caption.y,
                "width": caption.width,
                "height": caption.height,
                "writing_mode": caption.style.writing_mode,
                "font_size": caption.style.font_size,
                "color": caption.style.color,
            })
        })
        .collect::<Vec<_>>();
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/golden/b62-layout.expected.json"))
            .expect("golden JSON");
    assert_eq!(serde_json::Value::Array(actual), expected);
    assert!(
        captions[0]
            .rich_body
            .as_deref()
            .is_some_and(|body| body.contains("tts:ruby=\"text\""))
    );
}

#[test]
fn preserves_b62_resource_references_in_the_caption_model() {
    let xml = r#"<tt><body><div><p begin="0s" end="1s" smpte:backgroundImage="subt://4" arib-tt:font-face="subt://9">字幕</p></div></body></tt>"#;
    let captions = parse_ttml_captions(xml, 0);
    assert_eq!(captions.len(), 1);
    assert_eq!(
        captions[0].style.background_image.as_deref(),
        Some("subt://4")
    );
    assert_eq!(captions[0].style.font_resource.as_deref(), Some("subt://9"));
}

#[test]
fn records_only_well_formed_subt_resource_references() {
    let xml = r#"<tt><body><div><p begin="0s" end="1s" smpte:backgroundImage="subt://4" arib-tt:font-face="subt://bad">字幕</p></div></body></tt>"#;
    let caption = parse_ttml_captions(xml, 0).pop().expect("caption");
    let references = ttml_resource_references(&caption);
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].resource_index, 4);
    assert_eq!(references[0].usage, "background-image");
    assert_eq!(subt_resource_index("subt://0009"), Some(9));
    assert_eq!(subt_resource_index("subt://9/path"), None);
    assert_eq!(subt_resource_index("https://example.invalid/9"), None);
}

#[test]
fn scopes_subt_references_to_the_caption_mpu() {
    let xml = r#"<tt><body><div><p begin="0s" end="1s" smpte:backgroundImage="subt://4">字幕</p></div></body></tt>"#;
    let mut first = parse_ttml_captions(xml, 0).pop().expect("caption");
    first.source = Some(TtmlCaptionSource {
        route: "isdb_s3_tlv_mmtp_stpp",
        source_offset: 10,
        mmpt_packet_id: 0x0459,
        mpu_sequence_number: Some(7),
        mmtp_sequence_number: Some(11),
        presentation_ntp: Some(12),
        normalized_pts: None,
        reference_start_pts: None,
        reference_start_ntp: None,
        reference_start_time_leap_indicator: None,
        timeline_basis: TlvTimelineBasis::MptPresentationNtp,
        track_id: None,
        component_tag: None,
        timing_mode: None,
        operation_mode: None,
        display_mode: None,
        compression_type: None,
        random_access: false,
        discontinuity: false,
        discontinuity_reasons: 0,
        xml_encoding: "UTF-8".into(),
        resources: Vec::new(),
        resources_complete: false,
    });
    let mut second = first.clone();
    second.source.as_mut().unwrap().mpu_sequence_number = Some(8);

    let first_reference = &ttml_resource_references(&first)[0];
    let second_reference = &ttml_resource_references(&second)[0];
    assert_eq!(
        first_reference.association.scope,
        Some(TtmlResourceScope {
            packet_id: 0x0459,
            mpu_sequence_number: 7,
        })
    );
    assert_eq!(
        first_reference.association.scope_key.as_deref(),
        Some("packet:1113:mpu:7")
    );
    assert_ne!(
        first_reference.association.scope_key,
        second_reference.association.scope_key
    );
    assert_eq!(first_reference.association.status, "unresolved");
    assert!(first_reference.association.reason.contains("MPU"));
}

#[test]
fn matches_subt_reference_to_same_mpu_resource_evidence() {
    let xml = r#"<tt><body><div><p begin="0s" end="1s" smpte:backgroundImage="subt://4">字幕</p></div></body></tt>"#;
    let mut caption = parse_ttml_captions(xml, 0).pop().expect("caption");
    caption.source = Some(TtmlCaptionSource {
        route: "isdb_s3_tlv_mmtp_stpp",
        source_offset: 10,
        mmpt_packet_id: 0x0459,
        mpu_sequence_number: Some(7),
        mmtp_sequence_number: Some(11),
        presentation_ntp: Some(12),
        normalized_pts: None,
        reference_start_pts: None,
        reference_start_ntp: None,
        reference_start_time_leap_indicator: None,
        timeline_basis: TlvTimelineBasis::MptPresentationNtp,
        track_id: None,
        component_tag: None,
        timing_mode: None,
        operation_mode: None,
        display_mode: None,
        compression_type: None,
        random_access: false,
        discontinuity: false,
        discontinuity_reasons: 0,
        xml_encoding: "UTF-8".into(),
        resources: vec![TtmlResourceMetadata {
            index: 4,
            data_type: 1,
            byte_length: 12,
            content_sha256: resource_sha256(b"resource-four"),
            format_hint: Some("png"),
            format_validation: "header-validated",
            width: Some(1920),
            height: Some(1080),
            preview_available: true,
        }],
        resources_complete: true,
    });

    let reference = &ttml_resource_references(&caption)[0];
    assert_eq!(reference.association.status, "same-mpu-evidence");
    assert_eq!(reference.association.resource_data_type, Some(1));
    assert_eq!(reference.association.resource_format_hint, Some("png"));
    assert_eq!(
        reference.association.resource_format_validation,
        Some("header-validated")
    );
    assert_eq!(reference.association.resource_width, Some(1920));
    assert_eq!(reference.association.resource_height, Some(1080));
    assert_eq!(reference.association.resource_preview_available, Some(true));
    assert_eq!(
        reference.association.resource_record_key.as_deref(),
        Some("stpp-resource:packet:1113:mpu:7:subsample:4")
    );
}

#[test]
fn parses_b62_resource_subsamples_without_treating_them_as_ttml() {
    let mut unit = vec![0, 0, 2, 2, 0x10];
    unit.extend((8_u16).to_be_bytes());
    unit.extend(b"resource");
    let parsed = parse_subtitle_mfu_payload(&unit).expect("resource MFU");
    assert_eq!(parsed.subsample_number, 2);
    assert_eq!(parsed.last_subsample_number, 2);
    assert_eq!(parsed.data_type, 1);
    assert_eq!(parsed.payload, b"resource");

    let mut state = TlvSubtitleResourceState::default();
    state.add(TlvSubtitleResource {
        index: parsed.subsample_number,
        data_type: parsed.data_type,
        bytes: parsed.payload.to_vec(),
    });
    assert!(!state.is_complete(parsed.last_subsample_number));
    assert_eq!(state.resources.get(&2).unwrap().bytes, b"resource");
}

#[test]
fn resource_scope_key_matches_raw_asset_scope_key() {
    let scope = TtmlResourceScope {
        packet_id: 0x045a,
        mpu_sequence_number: 9,
    };
    assert_eq!(scope.key(), "packet:1114:mpu:9");
}

#[test]
fn reports_only_bounded_binary_format_signatures_for_raw_assets() {
    assert_eq!(
        bounded_payload_format_hint(b"\x89PNG\r\n\x1a\nrest"),
        Some("png")
    );
    assert_eq!(
        bounded_payload_format_hint(b"\xff\xd8\xffrest"),
        Some("jpeg")
    );
    assert_eq!(
        bounded_payload_format_hint(b"RIFF\x10\0\0\0WEBPrest"),
        Some("webp")
    );
    assert_eq!(bounded_payload_format_hint(b"wOF2rest"), Some("woff2"));
    assert_eq!(bounded_payload_format_hint(b"<svg>"), None);
    assert_eq!(bounded_payload_format_hint(b"unknown"), None);
}

#[test]
fn validates_bounded_png_and_font_headers_without_decoding_payloads() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(1920_u32.to_be_bytes());
    png.extend(1080_u32.to_be_bytes());
    let png_info = bounded_resource_format(&png);
    assert_eq!(png_info.format_hint, Some("png"));
    assert_eq!(png_info.format_validation, "header-validated");
    assert_eq!((png_info.width, png_info.height), (Some(1920), Some(1080)));

    let mut woff = b"wOFF\0\x01\0\0".to_vec();
    woff.extend(44_u32.to_be_bytes());
    woff.extend(2_u16.to_be_bytes());
    woff.resize(44, 0);
    let woff_info = bounded_resource_format(&woff);
    assert_eq!(woff_info.format_hint, Some("woff"));
    assert_eq!(woff_info.format_validation, "header-validated");

    let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
            .expect("fixture PNG");
    let preview = bounded_png_preview_data_uri(&png).expect("bounded PNG preview");
    assert!(preview.starts_with("data:image/png;base64,"));
    assert!(!png_has_bounded_image_chunks(b"\x89PNG\r\n\x1a\n"));
}

#[test]
fn reads_hexadecimal_and_decimal_drcs_mapping_codes() {
    let path =
        std::env::temp_dir().join(format!("arib-caption-drcs-map-{}.json", std::process::id()));
    fs::write(&path, r#"{"0x2A7F":"秘","10880":"替"}"#).unwrap();
    let mapping = load_drcs_mapping(&path).unwrap();
    let _ = fs::remove_file(path);
    assert_eq!(mapping.b24.get(&0x2A7F), Some(&"秘".to_string()));
    assert_eq!(mapping.b24.get(&10880), Some(&"替".to_string()));
}

#[test]
fn reads_resource_scoped_b62_drcs_mapping_keys_without_changing_b24() {
    let digest = resource_sha256(b"font-resource");
    let key = b62_drcs_mapping_key(&digest, 0xe000);
    let path = std::env::temp_dir().join(format!(
        "arib-caption-b62-drcs-map-{}.json",
        std::process::id()
    ));
    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "0x2A7F": "秘",
            key.clone(): "映"
        }))
        .unwrap(),
    )
    .unwrap();
    let mapping = load_drcs_mapping(&path).unwrap();
    let _ = fs::remove_file(path);

    assert_eq!(mapping.b24.get(&0x2A7F), Some(&"秘".to_string()));
    assert_eq!(mapping.b62.get(&key), Some(&"映".to_string()));
}

#[test]
fn json_line_writer_reports_a_broken_pipe_without_panicking() {
    struct BrokenPipe;
    impl Write for BrokenPipe {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "reader closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut writer = BrokenPipe;
    assert!(write_json_line(&mut writer, &serde_json::json!({"type": "progress"})).is_err());
}

#[test]
fn versioned_events_preserve_legacy_fields_and_add_envelope_metadata() {
    let event = versioned_event(&serde_json::json!({"type": "progress", "bytes_read": 42}))
        .expect("event should serialize");
    assert_eq!(
        event.get("type").and_then(|value| value.as_str()),
        Some("progress")
    );
    assert_eq!(
        event
            .get("protocolVersion")
            .and_then(|value| value.as_u64()),
        Some(1)
    );
    assert_eq!(
        event
            .get("payload")
            .and_then(|value| value.get("bytes_read"))
            .and_then(|value| value.as_u64()),
        Some(42)
    );
    assert!(event.get("jobId").is_some());
    assert!(event.get("sequence").is_some());
}

#[test]
fn detects_mpeg_ts() {
    let mut bytes = vec![0; 188 * 5];
    for index in (0..bytes.len()).step_by(188) {
        bytes[index] = 0x47;
        bytes[index + 3] = 0x10;
    }
    assert_eq!(probe_bytes(&bytes).kind, InputKind::MpegTs);
}

#[test]
fn detects_m2ts() {
    let mut bytes = vec![0; 192 * 5];
    for index in (4..bytes.len()).step_by(192) {
        bytes[index] = 0x47;
        bytes[index + 3] = 0x10;
    }
    assert_eq!(probe_bytes(&bytes).kind, InputKind::M2ts);
}

#[test]
fn inspection_keeps_m2ts_private_pes_as_a_ttml_candidate() {
    let path = std::env::temp_dir().join(format!(
        "arib-caption-m2ts-candidate-{}.m2ts",
        std::process::id()
    ));
    fs::write(&path, m2ts_from_ts_packets(&private_pes_ttml_ts_fixture())).expect("fixture");

    let inspection = inspect_input(&path).expect("inspection");
    assert_eq!(inspection.route_code, "mpeg_ts_ttml_candidate");
    assert!(inspection.route.contains("strict XML extraction"));
    fs::remove_file(path).expect("cleanup");
}

#[test]
fn inspection_does_not_verify_m2ts_without_a_private_pes_candidate() {
    let path = std::env::temp_dir().join(format!(
        "arib-caption-m2ts-without-caption-{}.m2ts",
        std::process::id()
    ));
    let mut bytes = vec![0; 192 * 5];
    for index in (0..bytes.len()).step_by(192) {
        bytes[index + 4] = 0x47;
        bytes[index + 7] = 0x10;
    }
    fs::write(&path, bytes).expect("fixture");

    let inspection = inspect_input(&path).expect("inspection");
    assert_eq!(inspection.route_code, "unknown_unsupported");
    assert!(inspection.tracks.is_empty());
    fs::remove_file(path).expect("cleanup");
}

#[path = "tests/tlv.rs"]
mod tlv;
#[test]
fn inspection_reports_unknown_input_without_scanning_the_whole_file() {
    let path =
        std::env::temp_dir().join(format!("arib-caption-unknown-{}.bin", std::process::id()));
    fs::write(&path, b"not a transport stream").expect("fixture");
    let inspection = inspect_input(&path).expect("inspection");
    assert_eq!(inspection.container, "Unknown container");
    assert_eq!(inspection.bytes, 22);
    assert!(inspection.tracks.is_empty());
    fs::remove_file(path).expect("cleanup");
}

#[test]
fn rejects_unrecognised_input() {
    assert_eq!(probe_bytes(&[0; 4096]).kind, InputKind::Unknown);
}

#[path = "tests/b24_timeline.rs"]
mod b24_timeline;
#[path = "tests/ttml.rs"]
mod ttml;
fn has_part_leftovers(dir: &Path) -> bool {
    fs::read_dir(dir)
        .expect("read test dir")
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().ends_with(".part"))
}

#[test]
fn overwrite_publishes_complete_replacement_without_leaving_backup() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-ass-overwrite-{stamp}"));
    fs::create_dir_all(&dir).expect("test dir");
    let output = dir.join("captions.ass");
    fs::write(&output, "old").expect("old output");
    let temporary = write_unique_part_file(&output, b"new").expect("temp part");
    publish_file(&temporary, &output, true).expect("replace output");
    assert_eq!(
        fs::read_to_string(&output).expect("published output"),
        "new"
    );
    assert!(!output.with_extension("ass.backup").exists());
    assert!(!has_part_leftovers(&dir));
    fs::remove_dir_all(dir).expect("cleanup dir");
}

#[test]
fn publish_file_overwrites_even_when_stale_backup_files_exist() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-ass-stale-backup-{stamp}"));
    fs::create_dir_all(&dir).expect("test dir");
    let output = dir.join("captions.ass");
    let ext_backup = output.with_extension("ass.backup");
    let suffixed_backup = dir.join("captions.ass.backup");
    fs::write(&output, "old").expect("old output");
    fs::write(&ext_backup, "stale-1").expect("stale ext backup");
    fs::write(&suffixed_backup, "stale-2").expect("stale suffixed backup");

    let temporary = write_unique_part_file(&output, b"fresh").expect("temp part");
    publish_file(&temporary, &output, true).expect("overwrite despite stale backups");

    assert_eq!(fs::read(&output).expect("published"), b"fresh");
    assert!(!has_part_leftovers(&dir));
    fs::remove_dir_all(dir).expect("cleanup dir");
}

#[test]
fn publish_file_refuses_overwrite_when_disabled_and_cleans_temporary() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-ass-no-overwrite-{stamp}"));
    fs::create_dir_all(&dir).expect("test dir");
    let output = dir.join("captions.ass");
    fs::write(&output, b"original").expect("original output");
    let temporary = write_unique_part_file(&output, b"replacement").expect("temp part");
    assert!(temporary.exists());

    let error = publish_file(&temporary, &output, false).expect_err("must refuse overwrite");
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&output).expect("original intact"), b"original");
    assert!(!temporary.exists(), "temporary file must be removed");
    assert!(!has_part_leftovers(&dir));
    fs::remove_dir_all(dir).expect("cleanup dir");
}

#[test]
fn publish_file_cleans_temporary_on_error() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-ass-error-cleanup-{stamp}"));
    fs::create_dir_all(&dir).expect("test dir");
    let temporary = write_unique_part_file(&dir.join("captions.ass"), b"payload").expect("temp");
    let missing_parent_target = dir.join("nonexistent-dir").join("captions.ass");

    let error = publish_file(&temporary, &missing_parent_target, true)
        .expect_err("must fail on missing dir");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(!temporary.exists(), "temporary file must be cleaned up");
    assert!(!has_part_leftovers(&dir));
    fs::remove_dir_all(dir).expect("cleanup dir");
}

#[test]
fn part_writer_cleans_up_temp_file_on_drop_without_publish() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-part-writer-drop-{stamp}"));
    fs::create_dir_all(&dir).expect("test dir");
    let target = dir.join("multi.dot.output.ass");
    {
        let mut part = PartWriter::create(&target).expect("create PartWriter");
        assert!(part.path().exists());
        assert!(
            part.path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("multi.dot.output.ass.")
        );
        writeln!(part.writer_mut(), "uncommitted line").expect("write");
    }
    assert!(!target.exists());
    assert!(!has_part_leftovers(&dir));
    fs::remove_dir_all(dir).expect("cleanup dir");
}

#[test]
fn concurrent_unique_part_and_publish_file_do_not_collide() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-ass-concurrent-{stamp}"));
    fs::create_dir_all(&dir).expect("test dir");
    let shared_target = dir.join("shared.ass");

    std::thread::scope(|scope| {
        for thread_id in 0..8_usize {
            let dir_ref = &dir;
            let shared_ref = &shared_target;
            scope.spawn(move || {
                let sibling_target = dir_ref.join(format!("worker-{thread_id}.caption.pes.jsonl"));
                for iter in 0..25_usize {
                    let shared_payload = format!("shared-thread={thread_id};iter={iter}");
                    let shared_part = write_unique_part_file(shared_ref, shared_payload.as_bytes())
                        .expect("create shared part");
                    publish_file(&shared_part, shared_ref, true).expect("publish shared");

                    let (sibling_part, sibling_file) =
                        create_unique_part_file(&sibling_target).expect("create sibling part");
                    let mut writer = BufWriter::new(sibling_file);
                    write!(writer, "sibling-thread={thread_id};iter={iter}")
                        .expect("write sibling");
                    finish_buf_writer(writer).expect("finish sibling writer");
                    publish_file(&sibling_part, &sibling_target, true).expect("publish sibling");
                }
            });
        }
    });

    let shared_content = fs::read_to_string(&shared_target).expect("read shared");
    assert!(shared_content.starts_with("shared-thread="));
    assert!(shared_content.contains(";iter="));
    for thread_id in 0..8_usize {
        let sibling_target = dir.join(format!("worker-{thread_id}.caption.pes.jsonl"));
        assert_eq!(
            fs::read_to_string(&sibling_target).expect("read sibling"),
            format!("sibling-thread={thread_id};iter=24")
        );
    }
    assert!(!has_part_leftovers(&dir));
    fs::remove_dir_all(dir).expect("cleanup dir");
}

#[test]
fn concurrent_write_ass_font_directory_does_not_collide() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-fonts-concurrent-{stamp}"));
    fs::create_dir_all(&dir).expect("test dir");
    let output = dir.join("captions.ass");

    std::thread::scope(|scope| {
        for _ in 0..4_usize {
            let output_ref = &output;
            scope.spawn(move || {
                for _ in 0..5_usize {
                    write_ass_font_directory(output_ref, true).expect("write font directory");
                }
            });
        }
    });

    let font_dir = output.with_extension("fonts");
    assert!(font_dir.join("rounded-mplus-1m-arib.ttf").exists());
    assert!(font_dir.join("LICENSE.rounded-mplus-1m-arib.txt").exists());
    assert!(!has_part_leftovers(&font_dir));
    fs::remove_dir_all(dir).expect("cleanup dir");
}

#[test]
fn archive_is_json_lines_with_a_header_and_summary() {
    let path =
        std::env::temp_dir().join(format!("arib-caption-archive-{}.jsonl", std::process::id()));
    let mut writer = BufWriter::new(File::create(&path).expect("archive"));
    write_archive_header(&mut writer, Path::new("sample.ts"), "arib_std_b24").expect("header");
    write_archive_record(&mut writer, "summary", &B24DecodeSummary::default()).expect("summary");
    writer.flush().expect("flush");
    let lines = fs::read_to_string(&path)
        .expect("archive text")
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("json line"))
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["type"], "arib_caption_studio_archive");
    assert_eq!(lines[0]["schemaVersion"], CAPTION_ARCHIVE_SCHEMA_VERSION);
    assert_eq!(lines[0]["version"], CAPTION_ARCHIVE_SCHEMA_VERSION);
    assert_eq!(lines[0]["format"], "jsonl");
    assert_eq!(lines[0]["source"], "sample.ts");
    assert_eq!(lines[1]["type"], "summary");
    fs::remove_file(path).expect("cleanup");
}

#[test]
fn raw_pes_export_is_jsonl_with_source_metadata_and_lossless_hex() {
    let path = std::env::temp_dir().join(format!("arib-caption-raw-{}.jsonl", std::process::id()));
    let mut writer = BufWriter::new(File::create(&path).expect("raw"));
    write_raw_header(&mut writer, Path::new("sample.ts"), "arib_std_b24").expect("header");
    write_raw_pes_record(&mut writer, 0x1200, 188, &[0, 0, 1, 0xbd, 0x7f]).expect("record");
    writer.flush().expect("flush");
    let lines = fs::read_to_string(&path)
        .expect("raw text")
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("json line"))
        .collect::<Vec<_>>();
    assert_eq!(lines[0]["type"], "arib_caption_raw_pes");
    assert_eq!(lines[1]["pid"], 0x1200);
    assert_eq!(lines[1]["packet_offset"], 188);
    assert_eq!(lines[1]["pes_hex"], "000001bd7f");
    fs::remove_file(path).expect("cleanup");
}

#[test]
fn webvtt_compatibility_export_writes_cues_from_ass_dialogue() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let ass = std::env::temp_dir().join(format!("arib-webvtt-{stamp}.ass"));
    fs::write(
        &ass,
        "[Events]\nDialogue: 0,0:00:01.20,0:00:02.34,Default,,0,0,0,,{\\pos(10,20)}字幕\\N次行\n",
    )
    .expect("ASS fixture");
    let vtt = write_webvtt_from_ass(&ass, &ass, false)
        .expect("export WebVTT")
        .expect("WebVTT path");
    let text = fs::read_to_string(&vtt).expect("read WebVTT");
    assert!(text.starts_with("WEBVTT"));
    assert!(text.contains("00:00:01.200 --> 00:00:02.340"));
    assert!(text.contains("字幕\n次行"));
    fs::remove_file(ass).expect("cleanup ASS");
    fs::remove_file(vtt).expect("cleanup WebVTT");
}

#[test]
fn webvtt_text_removes_ass_tags_and_marks_drcs_drawings() {
    assert_eq!(
        ass_to_webvtt_text("{\\an7\\pos(10,20)}字幕\\N次行"),
        "字幕\n次行"
    );
    assert_eq!(ass_to_webvtt_text("{\\p1}m 0 0 l 2 0"), "[DRCS glyph]");
    assert_eq!(ass_to_webvtt_text("{\\p1}m 0 0{\\p0}文字"), "文字");
}

#[test]
fn srt_compatibility_export_writes_plain_numbered_cues() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let ass = std::env::temp_dir().join(format!("arib-srt-{stamp}.ass"));
    fs::write(
        &ass,
        "[Events]\nDialogue: 0,0:00:01.20,0:00:02.34,Default,,0,0,0,,{\\pos(10,20)}字幕\\N次行\n",
    )
    .expect("ASS fixture");
    let srt = write_srt_from_ass(&ass, &ass, false)
        .expect("export SRT")
        .expect("SRT path");
    let text = fs::read_to_string(&srt).expect("read SRT");
    assert!(text.starts_with("1\n00:00:01,200 --> 00:00:02,340"));
    assert!(text.contains("字幕\n次行"));
    fs::remove_file(ass).expect("cleanup ASS");
    fs::remove_file(srt).expect("cleanup SRT");
}

#[test]
fn no_ass_selection_keeps_only_requested_compatibility_output() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let ass = std::env::temp_dir().join(format!("arib-no-ass-{stamp}.ass"));
    fs::write(
        &ass,
        "[Events]\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,字幕\n",
    )
    .expect("ASS fixture");
    let options = ConversionOptions {
        srt: true,
        keep_ass: false,
        ..ConversionOptions::default()
    };
    let (kept_ass, font_directory, srt, webvtt) =
        finalize_ass_outputs(&ass, None, &options).expect("finalize selected outputs");
    assert!(kept_ass.is_none());
    assert!(font_directory.is_none());
    assert!(webvtt.is_none());
    assert!(!ass.exists());
    let srt = srt.expect("SRT retained");
    assert!(srt.exists());
    fs::remove_file(srt).expect("cleanup SRT");
}

#[test]
fn compatibility_outputs_use_the_editable_ass_stream_and_remove_it() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let ass = std::env::temp_dir().join(format!("arib-faithful-{stamp}.ass"));
    let editable = std::env::temp_dir().join(format!("arib-editable-{stamp}.ass.part"));
    fs::write(
        &ass,
        "[Events]\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,上\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,下\n",
    )
    .expect("faithful ASS fixture");
    fs::write(
        &editable,
        "[Events]\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,上\\N下\n",
    )
    .expect("editable ASS fixture");
    let options = ConversionOptions {
        srt: true,
        webvtt: true,
        ..ConversionOptions::default()
    };
    let (kept_ass, _, srt, webvtt) =
        finalize_ass_outputs(&ass, Some(&editable), &options).expect("finalize outputs");
    assert_eq!(kept_ass.as_deref(), Some(ass.as_path()));
    assert!(!editable.exists());
    let srt = srt.expect("SRT output");
    let webvtt = webvtt.expect("WebVTT output");
    assert_eq!(
        fs::read_to_string(&srt)
            .expect("SRT")
            .matches(" --> ")
            .count(),
        1
    );
    assert_eq!(
        fs::read_to_string(&webvtt)
            .expect("WebVTT")
            .matches(" --> ")
            .count(),
        1
    );
    assert!(fs::read_to_string(&srt).expect("SRT").contains("上\n下"));
    fs::remove_file(ass).expect("cleanup ASS");
    fs::remove_file(srt).expect("cleanup SRT");
    fs::remove_file(webvtt).expect("cleanup WebVTT");
}

#[path = "tests/corpus.rs"]
mod corpus;
#[path = "tests/transport_ts.rs"]
mod transport_ts;
use transport_ts::{m2ts_from_ts_packets, private_pes_ttml_ts_fixture};

fn mpeg2_crc32_bytes(data: &[u8]) -> [u8; 4] {
    let mut crc = 0xffff_ffff_u32;
    for byte in data {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    crc.to_be_bytes()
}

fn synthetic_b24_ts_fixture() -> Vec<u8> {
    let mut pat_payload = vec![0x00];
    pat_payload.extend(crate::synthetic::make_pat(1, 0x0100));

    let pmt_head = [
        0x02, 0xb0, 0x19, 0x00, 0x01, 0xc1, 0x00, 0x00, 0xe1, 0x01, 0xf0, 0x00, 0x06, 0xe1, 0x20,
        0xf0, 0x07, 0x52, 0x01, 0x30, 0xfd, 0x02, 0x00, 0x08,
    ];
    let mut pmt_payload = vec![0x00];
    pmt_payload.extend_from_slice(&pmt_head);
    pmt_payload.extend_from_slice(&mpeg2_crc32_bytes(&pmt_head));

    let b24_valid = [
        0x80, 0xff, 0xf0, 0x04, 0x00, 0x00, 0x00, 0x4e, 0x3f, 0x00, 0x00, 0x4a, 0x1f, 0x20, 0x00,
        0x00, 0x01, 0x0c, 0x1f, 0x20, 0x00, 0x00, 0x3f, 0x9b, 0x37, 0x20, 0x53, 0x9b, 0x31, 0x37,
        0x30, 0x3b, 0x33, 0x30, 0x20, 0x5f, 0x9b, 0x36, 0x32, 0x30, 0x3b, 0x34, 0x38, 0x30, 0x20,
        0x56, 0x1d, 0x61, 0x9b, 0x33, 0x36, 0x3b, 0x33, 0x36, 0x20, 0x57, 0x9b, 0x34, 0x20, 0x58,
        0x9b, 0x32, 0x34, 0x20, 0x59, 0x8a, 0x87, 0x90, 0x20, 0x44, 0x90, 0x51, 0x9b, 0x31, 0x37,
        0x30, 0x3b, 0x35, 0x30, 0x39, 0x20, 0x61, 0x7d, 0x7a, 0x21, 0x41, 0x4f, 0xf1,
    ];
    let pes1 = crate::synthetic::make_pes(0xbd, &b24_valid, Some(90_000));
    let pes2 = crate::synthetic::make_pes(0xbd, &b24_valid, Some(270_000));

    let mut ts = Vec::new();
    ts.extend(crate::synthetic::make_ts_packet(0x0000, true, &pat_payload));
    ts.extend(crate::synthetic::make_ts_packet(0x0100, true, &pmt_payload));
    ts.extend(crate::synthetic::make_ts_packet(0x0120, true, &pes1));
    ts.extend(crate::synthetic::make_ts_packet(0x0120, true, &pes2));
    ts.extend(crate::synthetic::make_ts_packet(0x1fff, false, &[]));
    ts
}

fn assert_no_truncated_2026_11_entries(dir: &Path) {
    for entry in fs::read_dir(dir).expect("read output directory") {
        let name = entry
            .expect("directory entry")
            .file_name()
            .to_string_lossy()
            .into_owned();
        assert!(
            !name.starts_with("2026.11.") || name.starts_with("2026.11.25_NHK"),
            "unexpected truncated sidecar entry: {name}"
        );
        assert!(
            !name.ends_with(".part"),
            "unexpected leftover .part file: {name}"
        );
    }
}

#[test]
fn sidecar_b24_ts_conversion_preserves_multi_dot_extensionless_and_ass_outputs() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-sidecar-b24-{stamp}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    let input = dir.join("sample.ts");
    fs::write(&input, synthetic_b24_ts_fixture()).expect("write B24 TS fixture");

    let output = dir.join("2026.11.25_NHK");
    let options = ConversionOptions {
        ttml: true,
        srt: true,
        webvtt: true,
        archive: true,
        raw: true,
        preserve_position: false,
        preserve_color: false,
        preserve_ruby: false,
        overwrite: true,
        ..ConversionOptions::default()
    };
    let report =
        convert_with_options_and_cancel(&input, &output, options.clone(), |_| {}, || false)
            .expect("convert B24 TS to extensionless dotted path");
    assert_eq!(report.ass.as_deref(), Some(output.as_path()));
    assert_eq!(report.ttml, Some(dir.join("2026.11.25_NHK.ttml")));
    assert_eq!(report.srt, Some(dir.join("2026.11.25_NHK.srt")));
    assert_eq!(report.webvtt, Some(dir.join("2026.11.25_NHK.vtt")));
    assert_eq!(
        report.archive,
        Some(dir.join("2026.11.25_NHK.caption.jsonl"))
    );
    assert_eq!(
        report.raw,
        Some(dir.join("2026.11.25_NHK.caption.pes.jsonl"))
    );
    assert_eq!(
        report.font_directory,
        Some(dir.join("2026.11.25_NHK.fonts"))
    );
    for expected in [
        dir.join("2026.11.25_NHK"),
        dir.join("2026.11.25_NHK.ttml"),
        dir.join("2026.11.25_NHK.srt"),
        dir.join("2026.11.25_NHK.vtt"),
        dir.join("2026.11.25_NHK.caption.jsonl"),
        dir.join("2026.11.25_NHK.caption.pes.jsonl"),
        dir.join("2026.11.25_NHK.fonts"),
    ] {
        assert!(expected.exists(), "missing expected output {expected:?}");
    }
    assert_no_truncated_2026_11_entries(&dir);

    let ass_output = dir.join("episode.01.ass");
    let ass_report =
        convert_with_options_and_cancel(&input, &ass_output, options, |_| {}, || false)
            .expect("convert B24 TS to dotted .ass output");
    assert_eq!(ass_report.ttml, Some(dir.join("episode.01.ttml")));
    assert_eq!(ass_report.srt, Some(dir.join("episode.01.srt")));
    assert_eq!(ass_report.webvtt, Some(dir.join("episode.01.vtt")));
    assert_eq!(
        ass_report.archive,
        Some(dir.join("episode.01.caption.jsonl"))
    );
    assert_eq!(
        ass_report.raw,
        Some(dir.join("episode.01.caption.pes.jsonl"))
    );
    assert_eq!(
        ass_report.font_directory,
        Some(dir.join("episode.01.fonts"))
    );

    fs::remove_dir_all(&dir).expect("cleanup temp dir");
}

#[test]
fn sidecar_tlv_conversion_preserves_multi_dot_extensionless_output_paths() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-sidecar-tlv-{stamp}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    let input = dir.join("sample.tlv");

    #[cfg(feature = "libaribtlv")]
    {
        let document = br#"<?xml version="1.0"?><tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="0s" end="1s">sidecar</p></div></body></tt>"#;
        let mut source = crate::synthetic::make_b62_tlv_stream(document);
        source.extend([0x7f, 0xff, 0, 0].repeat(2));
        fs::write(&input, source).expect("write native TLV fixture");
    }

    #[cfg(not(feature = "libaribtlv"))]
    {
        let ttml = br#"<?xml version="1.0"?><tt><body><p begin="00:00:00.000" end="00:00:02.000">sidecar</p></body></tt>"#;
        let presentation_ntp = 0x1234_5678_9abc_def0_u64;
        let mut mpt_body = vec![0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        mpt_body.extend(*b"stpp");
        mpt_body.extend([0, 1, 0, 0x04, 0x5a]);
        mpt_body.extend(15_u16.to_be_bytes());
        mpt_body.extend([0, 1, 12]);
        mpt_body.extend(1_u32.to_be_bytes());
        mpt_body.extend(presentation_ntp.to_be_bytes());
        let mut table = vec![0x20, 0x00];
        table.extend((mpt_body.len() as u16).to_be_bytes());
        table.extend(mpt_body);
        let mut signal_message = vec![0x80, 0x00, 0x00];
        signal_message.extend((table.len() as u16).to_be_bytes());
        signal_message.extend(table);
        let mut signal_mmtp = vec![0, 0x02, 0x04, 0x5a, 0, 0, 0, 0];
        signal_mmtp.extend(1_u32.to_be_bytes());
        signal_mmtp.extend([0, 0]);
        signal_mmtp.extend(signal_message);

        let mut closed_caption = vec![0, 0, 0, 0, 0];
        closed_caption.extend((ttml.len() as u16).to_be_bytes());
        closed_caption.extend(ttml);
        let mut mfu = vec![0, 0, 0, 0];
        mfu.extend(closed_caption);
        let mut mpu = vec![0x20, 0];
        mpu.extend(1_u32.to_be_bytes());
        mpu.extend(mfu);
        let mut mpu_payload = Vec::new();
        mpu_payload.extend((mpu.len() as u16).to_be_bytes());
        mpu_payload.extend(mpu);
        let mut mpu_mmtp = vec![0, 0x00, 0x04, 0x5a, 0, 0, 0, 0];
        mpu_mmtp.extend(2_u32.to_be_bytes());
        mpu_mmtp.extend(mpu_payload);

        let tlv_packet = |packet_type: u8, payload: Vec<u8>| {
            let mut packet = vec![0x7f, packet_type];
            packet.extend((payload.len() as u16).to_be_bytes());
            packet.extend(payload);
            packet
        };
        let mut source = Vec::new();
        let mut signal_hcfb = vec![0, 0, 0x61];
        signal_hcfb.extend(signal_mmtp);
        source.extend(tlv_packet(0x03, signal_hcfb));
        let mut mpu_hcfb = vec![0, 0, 0x61];
        mpu_hcfb.extend(mpu_mmtp);
        source.extend(tlv_packet(0x03, mpu_hcfb));
        for packet_type in 0..2 {
            source.extend(tlv_packet(packet_type, vec![0]));
        }
        fs::write(&input, source).expect("write bounded TLV fixture");
    }

    let output = dir.join("2026.11.25_NHK");
    let options = ConversionOptions {
        ttml: true,
        srt: true,
        webvtt: true,
        archive: true,
        raw: true,
        preserve_position: false,
        preserve_color: false,
        preserve_ruby: false,
        overwrite: true,
        ..ConversionOptions::default()
    };
    let report = convert_with_options_and_cancel(&input, &output, options, |_| {}, || false)
        .expect("convert TLV to extensionless dotted path");
    assert_eq!(report.ass.as_deref(), Some(output.as_path()));
    assert_eq!(report.ttml, Some(dir.join("2026.11.25_NHK.ttml")));
    assert_eq!(report.srt, Some(dir.join("2026.11.25_NHK.srt")));
    assert_eq!(report.webvtt, Some(dir.join("2026.11.25_NHK.vtt")));
    assert_eq!(
        report.archive,
        Some(dir.join("2026.11.25_NHK.caption.jsonl"))
    );
    assert_eq!(
        report.raw,
        Some(dir.join("2026.11.25_NHK.caption.mmtp.jsonl"))
    );
    assert_eq!(
        report.font_directory,
        Some(dir.join("2026.11.25_NHK.fonts"))
    );
    for expected in [
        dir.join("2026.11.25_NHK"),
        dir.join("2026.11.25_NHK.ttml"),
        dir.join("2026.11.25_NHK.srt"),
        dir.join("2026.11.25_NHK.vtt"),
        dir.join("2026.11.25_NHK.caption.jsonl"),
        dir.join("2026.11.25_NHK.caption.mmtp.jsonl"),
        dir.join("2026.11.25_NHK.fonts"),
    ] {
        assert!(expected.exists(), "missing expected output {expected:?}");
    }
    assert_no_truncated_2026_11_entries(&dir);

    fs::remove_dir_all(&dir).expect("cleanup temp dir");
}

#[test]
fn sidecar_drcs_reports_and_finalize_ass_outputs_preserve_multi_dot_names() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("arib-sidecar-drcs-ass-{stamp}"));
    fs::create_dir_all(&dir).expect("create temp dir");

    let output = dir.join("2026.11.25_NHK");
    fs::write(
        &output,
        "[Events]\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,字幕\n",
    )
    .expect("write ASS fixture");
    let options = ConversionOptions {
        srt: true,
        webvtt: true,
        keep_ass: true,
        preserve_gaiji: true,
        ..ConversionOptions::default()
    };
    let (ass, font_dir, srt, webvtt) =
        finalize_ass_outputs(&output, None, &options).expect("finalize ASS outputs");
    assert_eq!(ass.as_deref(), Some(output.as_path()));
    assert_eq!(font_dir, Some(dir.join("2026.11.25_NHK.fonts")));
    assert_eq!(srt, Some(dir.join("2026.11.25_NHK.srt")));
    assert_eq!(webvtt, Some(dir.join("2026.11.25_NHK.vtt")));

    let drcs_dir = derive_sidecar_path(&output, "drcs");
    let b24_glyph = native_b24::DrcsGlyph {
        drcs_code: 0x2a7f,
        width: 16,
        height: 16,
        depth: 4,
        depth_bits: 2,
        alternative_codepoint: 0,
        md5: "hash".into(),
        alternative_text: String::new(),
        pixels: vec![0; 64],
    };
    let mut b24_glyphs = BTreeMap::new();
    b24_glyphs.insert(drcs_asset_key(&b24_glyph), b24_glyph);
    let b24_report = write_drcs_report(
        &output,
        Path::new("sample.ts"),
        &drcs_dir,
        &b24_glyphs,
        true,
    )
    .expect("write B24 DRCS report")
    .expect("B24 DRCS report path");
    assert_eq!(b24_report, dir.join("2026.11.25_NHK.drcs.json"));

    let font_bytes = b"wOF2\0\x01\0\0\0\0\0\x30\0\x01font".to_vec();
    let digest = resource_sha256(&font_bytes);
    let mapping_id = b62_drcs_mapping_key(&digest, 0xe000);
    let mut b62_glyphs = BTreeMap::new();
    b62_glyphs.insert(
        mapping_id.clone(),
        B62DrcsReportGlyph {
            mapping_id,
            source_codepoint: 0xe000,
            resource: std::sync::Arc::new(TlvSubtitleResource {
                index: 1,
                data_type: 1,
                bytes: font_bytes,
            }),
        },
    );
    let b62_report = write_b62_drcs_report(&output, Path::new("sample.tlv"), &b62_glyphs, true)
        .expect("write B62 DRCS report")
        .expect("B62 DRCS report path");
    assert_eq!(b62_report, dir.join("2026.11.25_NHK.drcs.json"));
    assert!(dir.join("2026.11.25_NHK.drcs").is_dir());

    assert_no_truncated_2026_11_entries(&dir);
    fs::remove_dir_all(&dir).expect("cleanup temp dir");
}
