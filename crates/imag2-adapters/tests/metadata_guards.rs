//! Public-backend regressions for malformed or unbounded ordinary metadata.
use imag2_adapters::RasterBackend;
use imag2_core::*;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use std::{io::Cursor, path::Path};

const JPEG_XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

fn encoded(format: ImageFormat) -> Vec<u8> {
    let pixels = RgbImage::from_fn(8, 6, |x, y| Rgb([(x * 23) as u8, (y * 31) as u8, 91]));
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(pixels)
        .write_to(&mut output, format)
        .unwrap();
    output.into_inner()
}

fn request(source: &Path, encoder: EncoderConfig) -> ImageJob {
    ImageJob {
        source: source.into(),
        operations: vec![],
        export: ExportSpec {
            encoder,
            metadata: MetadataPolicy::Preserve,
            color: ColorPolicy::Unmanaged,
            backend: BackendPreference::Raster,
            naming: "{stem}.{ext}".into(),
        },
    }
}

fn rejects_without_writes(bytes: &[u8], extension: &str, kind: ErrorKind) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join(format!("source.{extension}"));
    let output = dir.path().join("output.tiff");
    std::fs::write(&source, bytes).unwrap();
    let job = request(&source, EncoderConfig::Tiff);

    let error = RasterBackend.supports(&job).unwrap_err();
    assert_eq!(error.kind(), kind, "preflight diagnostic: {error}");
    assert_eq!(
        std::fs::read(&source).unwrap(),
        bytes,
        "preflight changed source bytes"
    );
    assert!(!output.exists());

    let error = RasterBackend
        .execute(
            &job,
            &output,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap_err();
    assert_eq!(error.kind(), kind, "execution diagnostic: {error}");
    assert_eq!(
        std::fs::read(&source).unwrap(),
        bytes,
        "execution changed source bytes"
    );
    assert!(
        !output.exists(),
        "metadata rejection must precede output creation"
    );
}

fn jpeg_app1(payload: &[u8]) -> Vec<u8> {
    let length = u16::try_from(payload.len() + 2).unwrap();
    let mut segment = vec![0xff, 0xe1];
    segment.extend_from_slice(&length.to_be_bytes());
    segment.extend_from_slice(payload);
    segment
}

fn first_jpeg_scan(bytes: &[u8]) -> usize {
    assert_eq!(&bytes[..2], b"\xff\xd8");
    let mut at = 2;
    loop {
        assert_eq!(bytes[at], 0xff);
        let marker = bytes[at + 1];
        if marker == 0xda {
            return at;
        }
        assert!(!matches!(marker, 0xd8 | 0xd9 | 0x00));
        let length = usize::from(u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]));
        assert!(length >= 2);
        at += 2 + length;
    }
}

#[test]
fn jpeg_app1_after_the_first_scan_is_rejected_before_output_creation() {
    let original = encoded(ImageFormat::Jpeg);
    assert!(original.ends_with(b"\xff\xd9"));
    let insertion = original.len() - 2;
    assert!(first_jpeg_scan(&original) < insertion);

    // A complete empty classic-TIFF EXIF block, placed after entropy-coded
    // pixels and before EOI. Its late location is the unsupported feature.
    let mut payload = b"Exif\0\0II*\0".to_vec();
    payload.extend_from_slice(&8_u32.to_le_bytes());
    payload.extend_from_slice(&0_u16.to_le_bytes());
    payload.extend_from_slice(&0_u32.to_le_bytes());
    let mut bytes = original[..insertion].to_vec();
    bytes.extend_from_slice(&jpeg_app1(&payload));
    bytes.extend_from_slice(&original[insertion..]);
    rejects_without_writes(&bytes, "jpg", ErrorKind::UnsupportedPolicy);
}

#[test]
fn jpeg_marker_fill_bytes_are_charged_to_the_work_budget() {
    let original = encoded(ImageFormat::Jpeg);
    let mut bytes = original[..2].to_vec();
    // JPEG permits FF fill bytes before a marker. This has very few markers,
    // so a budget that counts only marker records does not bound its work.
    bytes.resize(bytes.len() + 100_001, 0xff);
    bytes.extend_from_slice(&original[2..]);
    rejects_without_writes(&bytes, "jpg", ErrorKind::BudgetExceeded);
}

fn xmp_with_attributes(count: usize) -> Vec<u8> {
    let mut xml = String::from(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" xmlns:g=\"urn:imag2:metadata-guards\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description",
    );
    for index in 0..count {
        xml.push_str(&format!(" g:a{index}=\"1\""));
    }
    xml.push_str("/></rdf:RDF></x:xmpmeta>");
    xml.into_bytes()
}

fn with_jpeg_xmp(xml: &[u8]) -> Vec<u8> {
    let original = encoded(ImageFormat::Jpeg);
    let mut payload = JPEG_XMP.to_vec();
    payload.extend_from_slice(xml);
    let mut bytes = original[..2].to_vec();
    bytes.extend_from_slice(&jpeg_app1(&payload));
    bytes.extend_from_slice(&original[2..]);
    bytes
}

fn with_png_xmp(xml: &[u8]) -> Vec<u8> {
    let original = encoded(ImageFormat::Png);
    assert_eq!(&original[12..16], b"IHDR");
    let ihdr_length = u32::from_be_bytes(original[8..12].try_into().unwrap()) as usize;
    let insertion = 8 + 12 + ihdr_length;
    let mut payload = b"XML:com.adobe.xmp".to_vec();
    payload.extend_from_slice(&[0; 5]);
    payload.extend_from_slice(xml);
    let mut chunk = (payload.len() as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(b"iTXt");
    chunk.extend_from_slice(&payload);
    let mut crc = crc32fast::Hasher::new();
    crc.update(b"iTXt");
    crc.update(&payload);
    chunk.extend_from_slice(&crc.finalize().to_be_bytes());
    let mut bytes = original[..insertion].to_vec();
    bytes.extend_from_slice(&chunk);
    bytes.extend_from_slice(&original[insertion..]);
    bytes
}

#[test]
fn xmp_attribute_budget_applies_inside_a_single_element_for_jpeg_and_png() {
    for extension in ["jpg", "png"] {
        let wrap = |xml: &[u8]| {
            if extension == "jpg" {
                with_jpeg_xmp(xml)
            } else {
                with_png_xmp(xml)
            }
        };
        // The same valid packet at the limit must pass public preflight. This
        // keeps the rejection tied to attribute work, not malformed XML/CRC.
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join(format!("control.{extension}"));
        let control = wrap(&xmp_with_attributes(128));
        std::fs::write(&source, &control).unwrap();
        RasterBackend
            .supports(&request(
                &source,
                EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
            ))
            .unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), control);

        let bytes = wrap(&xmp_with_attributes(129));
        rejects_without_writes(&bytes, extension, ErrorKind::BudgetExceeded);
    }
}

#[derive(Clone, Copy)]
struct TiffEndian(bool);
impl TiffEndian {
    fn short(self, bytes: &[u8]) -> u16 {
        let bytes = bytes.try_into().unwrap();
        if self.0 {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        }
    }
    fn long(self, bytes: &[u8]) -> u32 {
        let bytes = bytes.try_into().unwrap();
        if self.0 {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    }
    fn put_short(self, value: u16) -> [u8; 2] {
        if self.0 {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        }
    }
    fn put_long(self, value: u32) -> [u8; 4] {
        if self.0 {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        }
    }
}

fn tiff_with_aliased_description(alias_header: bool) -> Vec<u8> {
    let mut bytes = encoded(ImageFormat::Tiff);
    let endian = match &bytes[..2] {
        b"II" => TiffEndian(true),
        b"MM" => TiffEndian(false),
        _ => panic!("TIFF encoder returned an invalid signature"),
    };
    let original_ifd = endian.long(&bytes[4..8]) as usize;
    let count = usize::from(endian.short(&bytes[original_ifd..original_ifd + 2]));
    let mut entries: Vec<[u8; 12]> = bytes[original_ifd + 2..original_ifd + 2 + count * 12]
        .as_chunks::<12>()
        .0
        .to_vec();
    assert!(entries.iter().all(|entry| endian.short(&entry[..2]) != 270));
    if bytes.len() & 1 != 0 {
        bytes.push(0);
    }
    let directory = u32::try_from(bytes.len()).unwrap();
    let mut description = [0; 12];
    description[..2].copy_from_slice(&endian.put_short(270));
    description[2..4].copy_from_slice(&endian.put_short(2));
    description[4..8].copy_from_slice(&endian.put_long(8));
    let payload = if alias_header { 0 } else { directory + 2 };
    description[8..12].copy_from_slice(&endian.put_long(payload));
    entries.push(description);
    entries.sort_by_key(|entry| endian.short(&entry[..2]));
    bytes.extend_from_slice(&endian.put_short(u16::try_from(entries.len()).unwrap()));
    for entry in entries {
        bytes.extend_from_slice(&entry);
    }
    bytes.extend_from_slice(&endian.put_long(0));
    bytes[4..8].copy_from_slice(&endian.put_long(directory));
    bytes
}

#[test]
fn tiff_flat_metadata_cannot_alias_the_header_or_its_directory() {
    for alias_header in [true, false] {
        // ImageDescription is opaque ASCII to the transport layer; choosing
        // it avoids a later XML parser accidentally providing this rejection.
        let bytes = tiff_with_aliased_description(alias_header);
        rejects_without_writes(&bytes, "tiff", ErrorKind::SourceUnreadable);
    }
}
