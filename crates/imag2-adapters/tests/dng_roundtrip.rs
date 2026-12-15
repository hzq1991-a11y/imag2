//! M4 synthetic DNG acceptance. Set IMAG2_DNG_FIXTURES to a fresh directory
//! to export the small fixtures and a larger 16-bit gradient for CLI checks.
mod dng_fixtures;

use dng_fixtures::{Fixture, Jpeg, JpegFixture, MULTI, Order, SINGLE, matrix, tiled};
use imag2_adapters::{
    AdapterConfig, JxlBackend, discover,
    dng::{DngIfd, DngInspection, DngStorage, inspect_dng, rewrite_uncompressed, verify_dng},
};
use imag2_core::*;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

fn directory<'a>(info: &'a DngInspection, role: &str) -> &'a DngIfd {
    info.ifds.iter().find(|d| d.role == role).unwrap()
}

fn check_layout(info: &DngInspection, sample: Fixture, compression: u64, tiled: bool) {
    let raw = directory(info, "primary_raw");
    assert_eq!(info.ifds.len(), 4);
    assert_eq!(
        info.byte_order,
        match sample.order {
            Order::Little => "little_endian",
            Order::Big => "big_endian",
        }
    );
    assert_eq!(raw.width, Some(sample.width.into()));
    assert_eq!(raw.height, Some(sample.height.into()));
    assert_eq!(raw.photometric, Some(34892));
    assert_eq!(raw.compression, compression);
    assert_eq!(raw.samples_per_pixel, 3);
    assert_eq!(raw.bits_per_sample, [u64::from(sample.bits); 3]);
    assert_eq!(raw.sample_format, [1; 3]);
    assert!(raw.jxl_parameters_allowed);
    if tiled {
        assert!(raw.strips.is_none());
        let tiles = raw.tiles.as_ref().unwrap();
        assert_eq!(
            (tiles.count, tiles.tile_width, tiles.tile_height),
            (4, Some(16), Some(16))
        );
    } else {
        assert!(raw.tiles.is_none());
        let strips = raw.strips.as_ref().unwrap();
        assert_eq!(strips.count, sample.height.div_ceil(sample.rows) as usize);
        assert_eq!(strips.rows_per_strip, Some(sample.rows.into()));
    }
    let preview = directory(info, "reduced_resolution_preview");
    assert_eq!(preview.compression, 1);
    if sample.sub_ifd {
        assert_eq!(raw.reached_via, "sub_ifd");
        assert_eq!(raw.parent_offset, Some(preview.offset));
    } else {
        assert_eq!(raw.next_ifd, Some(preview.offset));
    }
    for role in ["exif", "gps"] {
        assert_eq!(
            directory(info, role).parent_offset,
            Some(info.ifds[0].offset)
        );
    }
}

#[test]
fn synthetic_linear_raw_fixtures() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synthetic.dng");
    for sample in matrix() {
        fs::write(&path, sample.build()).unwrap();
        let info = inspect_dng(&path).unwrap();
        assert!(
            info.eligible_layout && info.can_recompress,
            "{sample:?}: {:?}",
            info.rejection_reasons
        );
        assert_eq!(info.dng_backward_version, Some([1, 3, 0, 0]));
        check_layout(&info, sample, 1, false);
    }
    fs::write(&path, tiled()).unwrap();
    let info = inspect_dng(&path).unwrap();
    assert!(!info.can_recompress);
    assert_eq!(
        directory(&info, "primary_raw")
            .tiles
            .as_ref()
            .unwrap()
            .count,
        1
    );

    if let Some(path) = std::env::var_os("IMAG2_DNG_FIXTURES") {
        let dir = PathBuf::from(path);
        assert!(dir.is_absolute(), "use an absolute fixture directory");
        fs::create_dir_all(&dir).unwrap();
        let smooth = Fixture {
            order: Order::Little,
            width: 2048,
            height: 1536,
            rows: 256,
            ..MULTI
        };
        for (name, sample) in [
            ("linear8-le.dng", SINGLE),
            ("linear16-be-subifd.dng", MULTI),
            ("smooth16-le.dng", smooth),
        ] {
            let file = dir.join(name);
            fs::File::create_new(&file)
                .unwrap()
                .write_all(&sample.build())
                .unwrap();
            let info = inspect_dng(&file).unwrap();
            assert!(info.can_recompress, "{:?}", info.rejection_reasons);
            check_layout(&info, sample, 1, false);
        }
    }
}

fn field(ifd: &DngIfd, id: u16) -> usize {
    ifd.tags
        .iter()
        .find(|tag| tag.id == id)
        .unwrap()
        .value_offset as usize
}

fn storage(ifd: &DngIfd) -> &DngStorage {
    ifd.strips.as_ref().or(ifd.tiles.as_ref()).unwrap()
}

fn blocks<'a>(data: &'a [u8], ifd: &DngIfd) -> Vec<&'a [u8]> {
    storage(ifd)
        .ranges
        .iter()
        .map(|r| &data[r.offset as usize..r.end_exclusive as usize])
        .collect()
}

// Compare every non-relocated field, including unknown data, by its actual
// bytes. Compare the referred-to preview and uncompressed strips in row order.
fn check_preservation(
    source: &Path,
    output: &Path,
    sample: Fixture,
    original: &[u8],
    compression: u64,
    tiled: bool,
) {
    assert_eq!(fs::read(source).unwrap(), original);
    let encoded = fs::read(output).unwrap();
    let before = inspect_dng(source).unwrap();
    let after = inspect_dng(output).unwrap();
    check_layout(&after, sample, compression, tiled);
    for old in &before.ifds {
        let new = directory(&after, old.role);
        assert_eq!(old.tags.len(), new.tags.len());
        for tag in &old.tags {
            let copy = new.tags.iter().find(|t| t.id == tag.id).unwrap();
            assert_eq!((tag.field_type, tag.count), (copy.field_type, copy.count));
            if matches!(tag.id, 273 | 324 | 330 | 34665 | 34853)
                || (compression == 52546
                    && (matches!(tag.id, 50706 | 50707)
                        || (old.role == "primary_raw" && matches!(tag.id, 259 | 279 | 325))))
            {
                continue;
            }
            let len = tag.byte_length as usize;
            let i = tag.value_offset as usize;
            let j = copy.value_offset as usize;
            assert_eq!(
                original[i..i + len],
                encoded[j..j + len],
                "{} tag {}",
                old.role,
                tag.id
            );
        }
        if old.strips.is_some() && new.compression == 1 {
            assert_eq!(blocks(original, old), blocks(&encoded, new));
        }
    }
    if compression == 52546 {
        assert_eq!(after.dng_version, [1, 7, 0, 0]);
        assert_eq!(after.dng_backward_version, Some([1, 7, 0, 0]));
        assert!(!after.can_recompress);
    }
}

#[test]
fn uncompressed_rewrite_relocates_ifds_preserving_all_samples_and_metadata() {
    for sample in matrix() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.dng");
        let output = dir.path().join("rewrite.dng");
        fs::write(&source, sample.build()).unwrap();
        rewrite_uncompressed(&source, &output).unwrap();
        assert_ne!(
            inspect_dng(&source).unwrap().ifds[0].offset,
            inspect_dng(&output).unwrap().ifds[0].offset
        );
        check_preservation(&source, &output, sample, &sample.build(), 1, false);
    }
}

#[test]
fn rewrite_never_overwrites_an_existing_path_or_leaves_partial_files() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    let output = dir.path().join("rewrite.dng");
    let bytes = SINGLE.build();
    fs::write(&source, &bytes).unwrap();
    assert!(rewrite_uncompressed(&source, &source).is_err());
    assert_eq!(fs::read(&source).unwrap(), bytes);
    fs::write(&output, b"untouched").unwrap();
    assert!(rewrite_uncompressed(&source, &output).is_err());
    assert_eq!(fs::read(&output).unwrap(), b"untouched");
    let broken = dir.path().join("broken.dng");
    fs::write(&broken, &bytes[..bytes.len() - 1]).unwrap();
    let rejected = dir.path().join("rejected.dng");
    assert!(rewrite_uncompressed(&broken, &rejected).is_err());
    assert!(!rejected.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

fn backend() -> Arc<dyn ProcessingBackend> {
    discover(&AdapterConfig::default())
        .backends
        .into_iter()
        .find(|backend| backend.id() == "dng-jxl")
        .unwrap()
}

fn request(source: &Path) -> ImageJob {
    ImageJob {
        source: source.into(),
        operations: vec![],
        export: ExportSpec {
            encoder: EncoderConfig::DngJxl { effort: 3 },
            metadata: MetadataPolicy::Preserve,
            color: ColorPolicy::PreserveIcc,
            backend: BackendPreference::Auto,
            naming: "{stem}.{ext}".into(),
        },
    }
}

fn compress(backend: &dyn ProcessingBackend, sample: Fixture, source: &Path, output: &Path) {
    fs::write(source, sample.build()).unwrap();
    compress_file(backend, sample, source, output);
}

fn compress_file(backend: &dyn ProcessingBackend, sample: Fixture, source: &Path, output: &Path) {
    let limits = SchedulerConfig::default();
    let job = request(source);
    backend.supports(&job).unwrap();
    let info = backend.probe(source, &limits).unwrap();
    assert_eq!((info.width, info.height), (sample.width, sample.height));
    assert_eq!(
        (info.channels, info.bits_per_channel),
        (3, sample.bits as u8)
    );
    let memory = backend.estimate_memory(&job, &info).unwrap();
    assert!(memory > 0 && memory <= limits.memory_budget_mb * 1024 * 1024);
    let report = backend
        .execute(&job, output, &limits, &CancellationToken::default())
        .unwrap();
    assert_eq!(
        (report.width, report.height),
        (Some(sample.width), Some(sample.height))
    );
    assert!(!report.method.is_empty());
}

#[test]
#[ignore = "requires native libjxl 0.13+"]
fn lossless_52546_roundtrip_matrix() {
    let backend = backend();
    assert!(!backend.status().available);
    let jxl = JxlBackend::load(None).unwrap();
    for sample in matrix() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.dng");
        let output = dir.path().join("compressed.dng");
        compress(&*backend, sample, &source, &output);
        assert!(backend.status().available);
        let encoded = fs::read(&output).unwrap();
        assert!(!verify_dng(&source, &output, &jxl).unwrap().is_empty());
        assert_eq!(fs::read(&output).unwrap(), encoded);
        check_preservation(&source, &output, sample, &sample.build(), 52546, false);
        assert!(backend.probe(&output, &SchedulerConfig::default()).is_err());
    }
}

fn jpeg_matrix() -> impl Iterator<Item = JpegFixture> {
    [Order::Little, Order::Big].into_iter().flat_map(|order| {
        [false, true].into_iter().flat_map(move |tiled| {
            [
                (8, Jpeg::Lossless(8)),
                (12, Jpeg::Lossless(12)),
                (16, Jpeg::Lossless(16)),
                (16, Jpeg::Lossless(12)),
                (8, Jpeg::Baseline),
            ]
            .map(|(bits, codec)| JpegFixture::new(order, bits, codec, tiled))
        })
    })
}

#[test]
fn jpeg_strip_and_padded_tile_preflight_matrix() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    for case in jpeg_matrix() {
        let original = case.build();
        fs::write(&source, &original).unwrap();
        let info = inspect_dng(&source).unwrap();
        assert!(
            info.eligible_layout && info.can_recompress,
            "{case:?}: {:?}",
            info.rejection_reasons
        );
        check_layout(
            &info,
            case.sample,
            case.codec.compression().into(),
            case.tiled,
        );
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

fn marker(block: &[u8], code: u8) -> usize {
    block.windows(2).position(|b| b == [0xff, code]).unwrap()
}

#[test]
fn malformed_or_mixed_jpeg_blocks_fail_before_loading_the_codec() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    let output = dir.path().join("rejected.dng");
    let backend = backend();
    let limits = SchedulerConfig::default();
    let reject = |name: &str, data: Vec<u8>| {
        fs::write(&source, &data).unwrap();
        if let Ok(info) = inspect_dng(&source) {
            assert!(!info.can_recompress, "{name}");
        }
        let error = backend.probe(&source, &limits).expect_err(name);
        assert!(
            matches!(
                error.kind(),
                ErrorKind::UnsupportedFormat | ErrorKind::SourceUnreadable
            ),
            "{name}: {error}"
        );
        assert!(
            backend
                .execute(
                    &request(&source),
                    &output,
                    &limits,
                    &CancellationToken::default()
                )
                .is_err(),
            "{name}"
        );
        assert!(!output.exists(), "{name}");
        assert_eq!(fs::read(&source).unwrap(), data);
    };
    for (codec, other) in [
        (Jpeg::Lossless(8), Jpeg::Baseline),
        (Jpeg::Baseline, Jpeg::Lossless(8)),
    ] {
        let case = JpegFixture::new(Order::Big, 8, codec, true);
        let mut old = case.build();
        fs::write(&source, &old).unwrap();
        let info = inspect_dng(&source).unwrap();
        for id in [50706, 50707] {
            old[field(&info.ifds[0], id) + 1] -= 1;
        }
        reject("DNG version too early", old);
        reject(
            "mixed JPEG processes",
            case.with_last_block(|b| *b = other.block(16, 16, 3)),
        );
        reject(
            "cropped edge tile",
            case.with_last_block(|b| *b = codec.block(14, 3, 3)),
        );
        reject("missing SOI", case.with_last_block(|b| b[0] = 0));
        reject(
            "missing EOI",
            case.with_last_block(|b| b.truncate(b.len() - 2)),
        );
        reject("junk after EOI", case.with_last_block(|b| b.push(0)));
        reject(
            "missing Huffman tables",
            case.with_last_block(|b| {
                while let Some(pos) = b.windows(2).position(|pair| pair == [0xff, 0xc4]) {
                    let len = u16::from_be_bytes([b[pos + 2], b[pos + 3]]) as usize;
                    b.drain(pos..pos + 2 + len);
                }
            }),
        );
    }
    let lossless = JpegFixture::new(Order::Little, 12, Jpeg::Lossless(12), false);
    for (name, code, offset, value) in [
        ("SOF3 precision exceeds TIFF bits", 0xc3, 4, 16),
        ("SOF3 subsampling", 0xc3, 11, 0x21),
        ("point transform", 0xda, 13, 1),
        ("invalid predictor", 0xda, 11, 0),
    ] {
        reject(
            name,
            lossless.with_last_block(|b| {
                let at = marker(b, code) + offset;
                b[at] = value;
            }),
        );
    }
    let baseline = JpegFixture::new(Order::Little, 8, Jpeg::Baseline, false);
    reject(
        "one referenced Huffman table missing",
        baseline.with_last_block(|b| {
            // Remove just the first table, even if several share a DHT.
            let pos = marker(b, 0xc4);
            let len = u16::from_be_bytes([b[pos + 2], b[pos + 3]]);
            let table = b[pos + 4];
            let sos = marker(b, 0xda);
            let selectors = b[sos + 6];
            assert!(table == selectors >> 4 || table == 0x10 | (selectors & 15));
            let symbols: u16 = b[pos + 5..pos + 21].iter().copied().map(u16::from).sum();
            let remaining = len - (17 + symbols);
            if remaining == 2 {
                b.drain(pos..pos + 2 + usize::from(len));
            } else {
                b[pos + 2..pos + 4].copy_from_slice(&remaining.to_be_bytes());
                b.drain(pos + 4..pos + 21 + usize::from(symbols));
            }
            assert!(b.windows(2).any(|pair| pair == [0xff, 0xc4]));
        }),
    );
    for (name, offset, value) in [
        ("progressive JPEG", 1, 0xc2),
        ("SOF0 precision", 4, 12),
        ("SOF0 component count", 9, 1),
    ] {
        reject(
            name,
            baseline.with_last_block(|b| {
                let at = marker(b, 0xc0);
                b[at + offset] = value;
            }),
        );
    }
    reject(
        "non-RGB8 TIFF",
        JpegFixture::new(Order::Little, 16, Jpeg::Baseline, false).build(),
    );
    assert!(!backend.status().available);
}

#[test]
#[ignore = "requires native libjxl 0.13+"]
fn jpeg_blocks_roundtrip_preserves_source_and_detects_last_block_changes() {
    let backend = backend();
    let jxl = JxlBackend::load(None).unwrap();
    let limits = SchedulerConfig::default();
    let cancel = CancellationToken::default();
    for case in jpeg_matrix() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.dng");
        let output = dir.path().join("compressed.dng");
        let damaged = dir.path().join("damaged.dng");
        let original = case.build();
        fs::write(&source, &original).unwrap();
        assert_eq!(
            backend
                .execute(&request(&source), &source, &limits, &cancel)
                .unwrap_err()
                .kind(),
            ErrorKind::OutputConflict
        );
        assert_eq!(fs::read(&source).unwrap(), original);
        compress_file(&*backend, case.sample, &source, &output);
        check_preservation(&source, &output, case.sample, &original, 52546, case.tiled);
        verify_dng(&source, &output, &jxl).unwrap();
        let encoded = fs::read(&output).unwrap();
        let info = inspect_dng(&output).unwrap();
        let raw = directory(&info, "primary_raw");
        if matches!(case.codec, Jpeg::Baseline) {
            // Use the standalone reconstruction path on each stored JXL block.
            let input = inspect_dng(&source).unwrap();
            let expected = blocks(&original, directory(&input, "primary_raw"));
            for (i, bytes) in blocks(&encoded, raw).into_iter().enumerate() {
                let path = dir.path().join(format!("block-{i}.jxl"));
                let restored = dir.path().join(format!("block-{i}.jpg"));
                fs::write(&path, bytes).unwrap();
                let mut job = request(&path);
                job.export.encoder = EncoderConfig::JxlToJpeg;
                jxl.execute(&job, &restored, &limits, &cancel).unwrap();
                assert_eq!(fs::read(restored).unwrap(), expected[i]);
            }
        }
        let mut bad = encoded.clone();
        bad[storage(raw).ranges.last().unwrap().offset as usize] ^= 1;
        fs::write(&damaged, &bad).unwrap();
        assert_eq!(
            verify_dng(&source, &damaged, &jxl).unwrap_err().kind(),
            ErrorKind::VerificationFailed
        );
        assert_eq!(fs::read(&damaged).unwrap(), bad);

        // Keep the source decodable. For SOF3 change the final difference
        // (inside padding on tiles). For SOF0 modify only the JPEG comment.
        let changed = case.with_last_block(|b| {
            let at = match case.codec {
                Jpeg::Lossless(_) => b.len() - 3,
                Jpeg::Baseline => marker(b, 0xfe) + 4,
            };
            b[at] ^= 1;
        });
        fs::write(&damaged, &changed).unwrap();
        assert!(inspect_dng(&damaged).unwrap().can_recompress);
        assert_eq!(
            verify_dng(&damaged, &output, &jxl).unwrap_err().kind(),
            ErrorKind::VerificationFailed
        );
        assert_eq!(fs::read(&source).unwrap(), original);
        assert_eq!(fs::read(&output).unwrap(), encoded);
    }
}

#[test]
#[ignore = "requires native libjxl 0.13+"]
fn compressed_digest_covers_stored_jxl_segments_and_rejects_tampering() {
    use md5::{Digest, Md5};
    let backend = backend();
    let jxl = JxlBackend::load(None).unwrap();
    let digest = |file: &Path| {
        let info = inspect_dng(file).unwrap();
        let data = fs::read(file).unwrap();
        let mut hashes = Vec::new();
        for chunk in blocks(&data, directory(&info, "primary_raw")) {
            hashes.extend_from_slice(&Md5::digest(chunk));
        }
        <[u8; 16]>::from(Md5::digest(hashes))
    };
    for (codec, id) in [
        (Jpeg::Lossless(8), 50972),
        (Jpeg::Lossless(8), 51111),
        (Jpeg::Baseline, 51111),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.dng");
        let output = dir.path().join("output.dng");
        let mut case = JpegFixture::new(Order::Big, 8, codec, true);
        fs::write(&source, case.build()).unwrap();
        let before = if matches!(codec, Jpeg::Baseline) {
            digest(&source)
        } else {
            [0; 16]
        };
        case.digest = Some((id, before));
        fs::write(&source, case.build()).unwrap();
        compress_file(&*backend, case.sample, &source, &output);
        let mut data = fs::read(&output).unwrap();
        let index = field(&inspect_dng(&output).unwrap().ifds[0], id);
        assert_eq!(data[index..index + 16], digest(&output));
        assert_ne!(data[index..index + 16], before);
        if matches!(codec, Jpeg::Baseline) {
            let original = case.build();
            let mut altered = original.clone();
            altered[field(&inspect_dng(&source).unwrap().ifds[0], id)] ^= 1;
            fs::write(&source, altered).unwrap();
            assert!(verify_dng(&source, &output, &jxl).is_err());
            fs::write(&source, original).unwrap();
        }
        data[index] ^= 1;
        fs::write(&output, data).unwrap();
        assert!(verify_dng(&source, &output, &jxl).is_err());
    }
}

#[test]
#[ignore = "requires native libjxl 0.13+"]
fn packed_raw_split_at_whole_rows_including_a_one_row_tail() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    let output = dir.path().join("compressed.dng");
    let sample = Fixture {
        width: 2048,
        height: 1025,
        rows: 1025,
        bits: 12,
        ..MULTI
    };
    compress(&*backend(), sample, &source, &output);
    let doc = inspect_dng(&output).unwrap();
    let strips = directory(&doc, "primary_raw").strips.as_ref().unwrap();
    assert_eq!((strips.count, strips.rows_per_strip), (2, Some(1024)));
    let codec = JxlBackend::load(None).unwrap();
    verify_dng(&source, &output, &codec).unwrap();
    let mut bytes = fs::read(&source).unwrap();
    let info = inspect_dng(&source).unwrap();
    let last = directory(&info, "primary_raw")
        .strips
        .as_ref()
        .unwrap()
        .ranges[0]
        .end_exclusive;
    bytes[last as usize - 1] ^= 1;
    fs::write(&source, bytes).unwrap();
    assert_eq!(
        verify_dng(&source, &output, &codec).unwrap_err().kind(),
        ErrorKind::VerificationFailed
    );
}

#[test]
#[ignore = "requires native libjxl 0.13+"]
fn verification_rejects_bad_layout_metadata_preview_and_decoded_samples() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    let output = dir.path().join("compressed.dng");
    let damaged = dir.path().join("damaged.dng");
    compress(&*backend(), MULTI, &source, &output);
    let jxl = JxlBackend::load(None).unwrap();
    let encoded = fs::read(&output).unwrap();
    let info = inspect_dng(&output).unwrap();
    let root = &info.ifds[0];
    let raw = directory(&info, "primary_raw");
    let last = raw.strips.as_ref().unwrap().ranges.last().unwrap();
    let preview = root.strips.as_ref().unwrap().ranges[0].offset as usize;
    for (name, position) in [
        ("strip offset", field(raw, 273)),
        ("strip length", field(raw, 279)),
        ("last JXL strip", last.offset as usize),
        ("SubIFD offset", field(root, 330)),
        ("backward version", field(root, 50707) + 1),
        ("matrix", field(root, 50721) + 3),
        ("white level", field(raw, 50717) + 3),
        ("private tag", field(root, 65000) + 7),
        ("Exif", field(directory(&info, "exif"), 36867)),
        ("GPS", field(directory(&info, "gps"), 2) + 3),
        ("preview", preview),
    ] {
        let mut bad = encoded.clone();
        bad[position] ^= 1;
        fs::write(&damaged, &bad).unwrap();
        let error = verify_dng(&source, &damaged, &jxl).expect_err(name);
        assert_eq!(
            error.kind(),
            ErrorKind::VerificationFailed,
            "{name}: {error}"
        );
        assert_eq!(fs::read(&damaged).unwrap(), bad);
    }
    // Output is still fully decodable; only the low bit of the final source
    // sample differs. Header checks or an 8-bit decoder would miss this.
    let input = inspect_dng(&source).unwrap();
    let strips = directory(&input, "primary_raw").strips.as_ref().unwrap();
    let mut other = MULTI.build();
    other[strips.ranges.last().unwrap().end_exclusive as usize - 1] ^= 1;
    fs::write(&damaged, &other).unwrap();
    assert_eq!(
        verify_dng(&damaged, &output, &jxl).unwrap_err().kind(),
        ErrorKind::VerificationFailed
    );
    assert_eq!(fs::read(&source).unwrap(), MULTI.build());
    assert_eq!(fs::read(&output).unwrap(), encoded);
}

#[test]
fn unsupported_or_broken_inputs_fail_preflight_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    let output = dir.path().join("rejected.dng");
    let backend = backend();
    let limits = SchedulerConfig::default();
    let original = Fixture { bits: 16, ..SINGLE }.build();
    fs::write(&source, &original).unwrap();
    let info = inspect_dng(&source).unwrap();
    let raw = directory(&info, "primary_raw");
    let reject = |name: &str, data: &[u8]| {
        fs::write(&source, data).unwrap();
        let error = backend.probe(&source, &limits).expect_err(name);
        assert!(
            matches!(
                error.kind(),
                ErrorKind::UnsupportedFormat
                    | ErrorKind::SourceUnreadable
                    | ErrorKind::UnsupportedPolicy
            ),
            "{name}: {error}"
        );
        assert!(
            backend
                .execute(
                    &request(&source),
                    &output,
                    &limits,
                    &CancellationToken::default()
                )
                .is_err(),
            "{name}"
        );
        assert!(!output.exists(), "{name}");
        assert_eq!(fs::read(&source).unwrap(), data);
    };
    for (name, id, value, count) in [
        ("CFA", 262, 32803u16, 1),
        ("JPEG", 259, 7, 1),
        ("float", 339, 3, 3),
        ("planar", 284, 2, 1),
    ] {
        let mut changed = original.clone();
        let start = field(raw, id);
        changed[start..start + 2 * count].copy_from_slice(&value.to_le_bytes().repeat(count));
        reject(name, &changed);
    }
    let mut overlap = original.clone();
    let start = field(raw, 273);
    overlap[start..start + 4].copy_from_slice(&4u32.to_le_bytes());
    reject("overlapping header", &overlap);
    reject("tile", &tiled());
    reject("truncated", &original[..original.len() - 1]);
}

#[test]
fn relocation_refuses_odd_width_packed_12_bit_makernote_and_private_long() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    let output = dir.path().join("rejected.dng");
    let bytes = Fixture { bits: 16, ..SINGLE }.build();
    fs::write(&source, &bytes).unwrap();
    let info = inspect_dng(&source).unwrap();
    let raw = directory(&info, "primary_raw");
    let reject = |data: &[u8]| {
        fs::write(&source, data).unwrap();
        let inspection = inspect_dng(&source).unwrap();
        assert!(!inspection.can_recompress);
        assert!(rewrite_uncompressed(&source, &output).is_err());
        assert!(!output.exists());
        assert_eq!(fs::read(&source).unwrap(), data);
    };

    // Adjust the byte count too: odd 12-bit rows must pass TIFF range checks.
    let mut packed = bytes.clone();
    let bits = field(raw, 258);
    packed[bits..bits + 6].copy_from_slice(&12u16.to_le_bytes().repeat(3));
    let count = field(raw, 279);
    let n = (SINGLE.width * 3 * 12).div_ceil(8) * SINGLE.height;
    packed[count..count + 4].copy_from_slice(&n.to_le_bytes());
    reject(&packed);

    // Both changes target the last sorted entry. Leave all offsets valid.
    let entry = |ifd: &DngIfd| ifd.offset as usize + 2 + 12 * (ifd.tags.len() - 1);
    let mut maker = bytes.clone();
    let at = entry(directory(&info, "exif"));
    maker[at..at + 2].copy_from_slice(&37500u16.to_le_bytes());
    maker[at + 2..at + 4].copy_from_slice(&7u16.to_le_bytes());
    reject(&maker);
    let mut private = bytes;
    let at = entry(raw);
    private[at + 2..at + 4].copy_from_slice(&4u16.to_le_bytes());
    private[at + 4..at + 8].copy_from_slice(&1u32.to_le_bytes());
    reject(&private);
}

#[test]
fn strict_policies_limits_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    let output = dir.path().join("rejected.dng");
    fs::write(&source, MULTI.build()).unwrap();
    let backend = backend();
    let job = request(&source);
    let mut altered = job.clone();
    altered.export.color = ColorPolicy::ConvertSrgb;
    assert_eq!(
        backend.supports(&altered).unwrap_err().kind(),
        ErrorKind::UnsupportedPolicy
    );
    altered = job.clone();
    altered.export.metadata = MetadataPolicy::Strip;
    assert_eq!(
        backend.supports(&altered).unwrap_err().kind(),
        ErrorKind::UnsupportedPolicy
    );
    altered = job.clone();
    altered.operations.push(Operation::Grayscale);
    assert_eq!(
        backend.supports(&altered).unwrap_err().kind(),
        ErrorKind::UnsupportedOperation
    );
    for limits in [
        SchedulerConfig {
            max_pixels: 100,
            ..Default::default()
        },
        SchedulerConfig {
            max_input_bytes: 100,
            ..Default::default()
        },
        SchedulerConfig {
            memory_budget_mb: 1,
            ..Default::default()
        },
    ] {
        assert_eq!(
            backend.probe(&source, &limits).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
    }
    let token = CancellationToken::default();
    token.cancel();
    assert_eq!(
        backend
            .execute(&job, &output, &SchedulerConfig::default(), &token)
            .unwrap_err()
            .kind(),
        ErrorKind::Cancelled
    );
    assert!(!output.exists());
    assert_eq!(fs::read(&source).unwrap(), MULTI.build());
    assert!(!backend.status().available);
}

#[test]
fn missing_explicit_codec_fails_only_after_layout_and_budget_checks() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    let config = AdapterConfig {
        jxl_library: Some(dir.path().join("missing-library.dll")),
        ..Default::default()
    };
    let backend = discover(&config)
        .backends
        .into_iter()
        .find(|b| b.id() == "dng-jxl")
        .unwrap();
    let limits = SchedulerConfig::default();
    fs::write(&source, tiled()).unwrap();
    assert_eq!(
        backend.probe(&source, &limits).unwrap_err().kind(),
        ErrorKind::UnsupportedFormat
    );
    fs::write(&source, SINGLE.build()).unwrap();
    let small = SchedulerConfig {
        max_pixels: 1,
        ..limits
    };
    assert_eq!(
        backend.probe(&source, &small).unwrap_err().kind(),
        ErrorKind::BudgetExceeded
    );
    assert_eq!(
        backend.probe(&source, &limits).unwrap_err().kind(),
        ErrorKind::BackendUnavailable
    );
    assert!(!backend.status().available);
    assert_eq!(fs::read(&source).unwrap(), SINGLE.build());
}
