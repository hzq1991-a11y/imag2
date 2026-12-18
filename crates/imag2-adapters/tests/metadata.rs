//! Independent M2-06 ordinary metadata acceptance through public backend APIs.
//! Fixtures encode pixels with `image`, then hand-write container metadata. No
//! imag2 metadata/exif reader or writer participates in either fixture or oracle.
#[path = "metadata/gps.rs"]
mod gps;
use imag2_adapters::{RasterBackend, VipsBackend};
use imag2_core::*;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Rgb, RgbImage};
use std::{
    fs::{self, File},
    io::{BufReader, Write},
    path::Path,
};

const WIDTH: u32 = 40;
const HEIGHT: u32 = 24;
const EXIF_ORIENTATION: usize = 30;
const SRGB: &[u8] = include_bytes!("fixtures/icc/sRGB.icc");
const JPEG_XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const JPEG_PHOTOSHOP: &[u8] = b"Photoshop 3.0\0";
const XMP: &[u8] = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Orientation="1" dc:description="M2-06 &amp; raw payload"/>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

#[derive(Clone, Copy, Debug)]
enum Container {
    Jpeg,
    Png,
    Webp,
    Tiff,
}
impl Container {
    fn encoder(self) -> EncoderConfig {
        match self {
            Self::Jpeg => EncoderConfig::Jpeg {
                quality: 97,
                background: [255; 3],
            },
            Self::Png => EncoderConfig::Png {
                compression: PngCompression::Fast,
            },
            Self::Webp => EncoderConfig::WebpLossless,
            Self::Tiff => EncoderConfig::Tiff,
        }
    }
    fn extension(self) -> &'static str {
        self.encoder().extension()
    }
}
const EXIF_CONTAINERS: [Container; 3] = [Container::Jpeg, Container::Png, Container::Webp];
const PHOTOSHOP_CONTAINERS: [Container; 3] = [Container::Jpeg, Container::Png, Container::Tiff];
const ALL_CONTAINERS: [Container; 4] = [
    Container::Jpeg,
    Container::Png,
    Container::Webp,
    Container::Tiff,
];

#[derive(Clone, Copy, Debug)]
enum Endian {
    Little,
    Big,
}
impl Endian {
    fn of(bytes: &[u8]) -> Self {
        match &bytes[..2] {
            b"II" => Self::Little,
            b"MM" => Self::Big,
            other => panic!("unexpected TIFF order {other:?}"),
        }
    }
    fn short(self, bytes: &[u8]) -> u16 {
        let bytes = bytes[..2].try_into().unwrap();
        match self {
            Self::Little => u16::from_le_bytes(bytes),
            Self::Big => u16::from_be_bytes(bytes),
        }
    }
    fn long(self, bytes: &[u8]) -> u32 {
        let bytes = bytes[..4].try_into().unwrap();
        match self {
            Self::Little => u32::from_le_bytes(bytes),
            Self::Big => u32::from_be_bytes(bytes),
        }
    }
    fn put_short(self, bytes: &mut [u8], value: u16) {
        let value = match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        };
        bytes[..2].copy_from_slice(&value);
    }
    fn put_long(self, bytes: &mut [u8], value: u32) {
        let value = match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        };
        bytes[..4].copy_from_slice(&value);
    }
    fn entry(self, bytes: &mut [u8], tag: u16, kind: u16, count: u32, value: u32) {
        self.put_short(bytes, tag);
        self.put_short(&mut bytes[2..], kind);
        self.put_long(&mut bytes[4..], count);
        self.put_long(&mut bytes[8..], value);
    }
}

// IFD0: ImageDescription ASCII, Orientation SHORT, ExifIFD LONG. The child
// contains ExifVersion and an opaque MakerNote with nonzero padding around it.
fn exif(endian: Endian, orientation: u16) -> Vec<u8> {
    let mut bytes = vec![0xa5; 176];
    bytes[..2].copy_from_slice(match endian {
        Endian::Little => b"II",
        Endian::Big => b"MM",
    });
    endian.put_short(&mut bytes[2..], 42);
    endian.put_long(&mut bytes[4..], 8);
    endian.put_short(&mut bytes[8..], 3);
    let description = b"M2-06 camera description\0";
    endian.entry(&mut bytes[10..], 0x010e, 2, description.len() as u32, 64);
    endian.entry(&mut bytes[22..], 0x0112, 3, 1, 0xa5a5a5a5);
    endian.put_short(&mut bytes[EXIF_ORIENTATION..], orientation);
    endian.entry(&mut bytes[34..], 0x8769, 4, 1, 96);
    endian.put_long(&mut bytes[46..], 0);
    bytes[64..64 + description.len()].copy_from_slice(description);
    endian.put_short(&mut bytes[96..], 2);
    endian.entry(&mut bytes[98..], 0x9000, 7, 4, 0);
    bytes[106..110].copy_from_slice(b"0231");
    let maker = b"opaque\0MakerNote!";
    endian.entry(&mut bytes[110..], 0x927c, 7, maker.len() as u32, 144);
    endian.put_long(&mut bytes[122..], 0);
    bytes[144..144 + maker.len()].copy_from_slice(maker);
    bytes
}
fn photoshop() -> Vec<u8> {
    let caption = b"M2-06 IPTC title";
    let mut iptc = vec![0x1c, 2, 5]; // IIM record 2, ObjectName dataset 5.
    iptc.extend_from_slice(&(caption.len() as u16).to_be_bytes());
    iptc.extend_from_slice(caption);
    let mut resource = b"8BIM\x04\x04\x03m2x".to_vec();
    resource.extend_from_slice(&(iptc.len() as u32).to_be_bytes());
    resource.extend_from_slice(&iptc);
    if iptc.len() % 2 == 1 {
        resource.push(0xa7);
    }
    resource
}

#[derive(Clone, Default)]
struct Payloads {
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
    photoshop: Option<Vec<u8>>,
}
fn exif_xmp(endian: Endian, orientation: u16) -> Payloads {
    Payloads {
        exif: Some(exif(endian, orientation)),
        xmp: Some(XMP.to_vec()),
        photoshop: None,
    }
}
fn xmp_photoshop() -> Payloads {
    Payloads {
        exif: None,
        xmp: Some(XMP.to_vec()),
        photoshop: Some(photoshop()),
    }
}
fn full_payloads(endian: Endian, orientation: u16) -> Payloads {
    Payloads {
        photoshop: Some(photoshop()),
        ..exif_xmp(endian, orientation)
    }
}

fn encode_pixels(path: &Path, container: Container, profile: Option<&[u8]>) {
    let rgb = RgbImage::from_fn(WIDTH, HEIGHT, |x, y| {
        Rgb([(x * 5) as u8, (y * 9) as u8, (x * 2 + y * 3) as u8])
    });
    fn attach(encoder: &mut impl ImageEncoder, profile: Option<&[u8]>) {
        if let Some(profile) = profile {
            encoder.set_icc_profile(profile.to_vec()).unwrap();
        }
    }
    match container {
        Container::Jpeg => {
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(File::create(path).unwrap(), 98);
            attach(&mut encoder, profile);
            encoder.encode_image(&DynamicImage::ImageRgb8(rgb)).unwrap();
        }
        Container::Png => {
            let mut encoder = image::codecs::png::PngEncoder::new(File::create(path).unwrap());
            attach(&mut encoder, profile);
            encoder
                .write_image(rgb.as_raw(), WIDTH, HEIGHT, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        Container::Webp => {
            let mut encoder =
                image::codecs::webp::WebPEncoder::new_lossless(File::create(path).unwrap());
            attach(&mut encoder, profile);
            encoder
                .write_image(rgb.as_raw(), WIDTH, HEIGHT, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        Container::Tiff => {
            let mut encoder = image::codecs::tiff::TiffEncoder::new(File::create(path).unwrap());
            attach(&mut encoder, profile);
            encoder
                .write_image(rgb.as_raw(), WIDTH, HEIGHT, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
    }
}
fn app(marker: u8, prefix: &[u8], payload: &[u8]) -> Vec<u8> {
    let length = u16::try_from(prefix.len() + payload.len() + 2).unwrap();
    let mut bytes = vec![0xff, marker];
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(prefix);
    bytes.extend_from_slice(payload);
    bytes
}
fn inject_jpeg(original: &[u8], payloads: &Payloads) -> Vec<u8> {
    assert_eq!(&original[..2], b"\xff\xd8");
    let mut bytes = original[..2].to_vec();
    if let Some(exif) = &payloads.exif {
        bytes.extend(app(0xe1, b"Exif\0\0", exif));
    }
    if let Some(xmp) = &payloads.xmp {
        bytes.extend(app(0xe1, JPEG_XMP, xmp));
    }
    if let Some(photoshop) = &payloads.photoshop {
        bytes.extend(app(0xed, JPEG_PHOTOSHOP, photoshop));
    }
    bytes.extend_from_slice(&original[2..]);
    bytes
}
// Independent IEEE CRC32 table, intentionally not crc32fast from the writer.
fn crc32(bytes: &[u8]) -> u32 {
    let table: [u32; 256] = std::array::from_fn(|index| {
        let mut value = index as u32;
        for _ in 0..8 {
            value = (value >> 1) ^ (0xedb88320_u32.wrapping_mul(value & 1));
        }
        value
    });
    let mut crc = !0_u32;
    for &byte in bytes {
        crc = (crc >> 8) ^ table[((crc ^ u32::from(byte)) & 255) as usize];
    }
    !crc
}
fn png_chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut bytes = (payload.len() as u32).to_be_bytes().to_vec();
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(payload);
    let checksum = crc32(&bytes[4..]);
    bytes.extend_from_slice(&checksum.to_be_bytes());
    bytes
}
fn raw_8bim(payload: &[u8]) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut text = format!("Raw profile type 8bim\0\n8bim\n{}\n", payload.len());
    for byte in payload {
        write!(&mut text, "{byte:02x}").unwrap();
    }
    text.push('\n');
    text.into_bytes()
}
fn inject_png(original: &[u8], payloads: &Payloads) -> Vec<u8> {
    assert_eq!(&original[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&original[12..16], b"IHDR");
    let mut bytes = original[..33].to_vec();
    if let Some(exif) = &payloads.exif {
        bytes.extend(png_chunk(b"eXIf", exif));
    }
    if let Some(xmp) = &payloads.xmp {
        let mut text = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        text.extend_from_slice(xmp);
        bytes.extend(png_chunk(b"iTXt", &text));
    }
    if let Some(photoshop) = &payloads.photoshop {
        bytes.extend(png_chunk(b"tEXt", &raw_8bim(photoshop)));
    }
    bytes.extend_from_slice(&original[33..]);
    bytes
}
fn riff_chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut bytes = kind.to_vec();
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        bytes.push(0);
    }
    bytes
}
fn riff_chunks(bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WEBP");
    assert_eq!(
        u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize + 8,
        bytes.len()
    );
    let mut records = Vec::new();
    let mut at = 12;
    while at < bytes.len() {
        let kind = bytes[at..at + 4].try_into().unwrap();
        let length = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        records.push((kind, &bytes[at + 8..at + 8 + length]));
        at += 8 + length + length % 2;
    }
    assert_eq!(at, bytes.len());
    records
}
fn finish_riff(bytes: &mut [u8]) {
    let length = u32::try_from(bytes.len() - 8).unwrap();
    bytes[4..8].copy_from_slice(&length.to_le_bytes());
}
fn inject_webp(original: &[u8], payloads: &Payloads) -> Vec<u8> {
    assert!(payloads.photoshop.is_none());
    let chunks = riff_chunks(original);
    let mut extended = [0; 10];
    if let Some((_, old)) = chunks.iter().find(|(kind, _)| kind == b"VP8X") {
        extended.copy_from_slice(old);
    }
    extended[0] |= (u8::from(payloads.exif.is_some()) * 8) | (u8::from(payloads.xmp.is_some()) * 4);
    extended[4..7].copy_from_slice(&(WIDTH - 1).to_le_bytes()[..3]);
    extended[7..10].copy_from_slice(&(HEIGHT - 1).to_le_bytes()[..3]);
    let mut bytes = b"RIFF\0\0\0\0WEBP".to_vec();
    bytes.extend(riff_chunk(b"VP8X", &extended));
    for (kind, payload) in chunks {
        if &kind != b"VP8X" {
            bytes.extend(riff_chunk(&kind, payload));
        }
    }
    if let Some(exif) = &payloads.exif {
        bytes.extend(riff_chunk(b"EXIF", exif));
    }
    if let Some(xmp) = &payloads.xmp {
        bytes.extend(riff_chunk(b"XMP ", xmp));
    }
    finish_riff(&mut bytes);
    bytes
}
fn inject_tiff(original: &[u8], payloads: &Payloads) -> Vec<u8> {
    assert!(
        payloads.exif.is_none(),
        "standalone EXIF must never be guessed into TIFF offsets"
    );
    let endian = Endian::of(original);
    assert_eq!(endian.short(&original[2..]), 42);
    let ifd = endian.long(&original[4..]) as usize;
    let count = usize::from(endian.short(&original[ifd..]));
    let mut entries = (0..count)
        .map(|index| {
            let at = ifd + 2 + index * 12;
            <[u8; 12]>::try_from(&original[at..at + 12]).unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(endian.long(&original[ifd + 2 + count * 12..]), 0);
    let mut bytes = original.to_vec();
    for (tag, payload) in [(700, &payloads.xmp), (34377, &payloads.photoshop)] {
        if let Some(payload) = payload {
            if bytes.len() % 2 == 1 {
                bytes.push(0);
            }
            let mut entry = [0; 12];
            endian.entry(&mut entry, tag, 1, payload.len() as u32, bytes.len() as u32);
            entries.push(entry);
            bytes.extend_from_slice(payload);
        }
    }
    entries.sort_by_key(|entry| endian.short(entry));
    if bytes.len() % 2 == 1 {
        bytes.push(0);
    }
    let directory = bytes.len() as u32;
    let mut header = [0; 2];
    endian.put_short(&mut header, entries.len() as u16);
    bytes.extend_from_slice(&header);
    for entry in entries {
        bytes.extend_from_slice(&entry);
    }
    bytes.extend_from_slice(&[0; 4]);
    endian.put_long(&mut bytes[4..], directory);
    bytes
}
fn fixture(path: &Path, container: Container, payloads: &Payloads, profile: Option<&[u8]>) {
    encode_pixels(path, container, profile);
    let original = fs::read(path).unwrap();
    let bytes = match container {
        Container::Jpeg => inject_jpeg(&original, payloads),
        Container::Png => inject_png(&original, payloads),
        Container::Webp => inject_webp(&original, payloads),
        Container::Tiff => inject_tiff(&original, payloads),
    };
    fs::write(path, bytes).unwrap();
}

#[derive(Debug)]
struct Decoded {
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
    icc: Option<Vec<u8>>,
}
fn decoded(path: &Path) -> Decoded {
    fn inspect(mut decoder: impl ImageDecoder) -> Decoded {
        Decoded {
            exif: decoder.exif_metadata().unwrap(),
            xmp: decoder.xmp_metadata().unwrap(),
            icc: decoder.icc_profile().unwrap(),
        }
    }
    if path
        .extension()
        .is_some_and(|extension| extension == "tiff")
    {
        // Avoid ImageReader reducing TIFF metadata limits to a tiny pixel buffer.
        inspect(
            image::codecs::tiff::TiffDecoder::new(BufReader::new(File::open(path).unwrap()))
                .unwrap(),
        )
    } else {
        inspect(
            ImageReader::open(path)
                .unwrap()
                .with_guessed_format()
                .unwrap()
                .into_decoder()
                .unwrap(),
        )
    }
}
fn png_chunks(bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut at = 8;
    let mut records = Vec::new();
    while at < bytes.len() {
        let length = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let kind = bytes[at + 4..at + 8].try_into().unwrap();
        assert_eq!(
            crc32(&bytes[at + 4..at + 8 + length]),
            u32::from_be_bytes(bytes[at + 8 + length..at + 12 + length].try_into().unwrap())
        );
        records.push((kind, &bytes[at + 8..at + 8 + length]));
        at += length + 12;
    }
    assert_eq!(at, bytes.len());
    records
}
fn tiff_tag(bytes: &[u8], target: u16) -> Option<Vec<u8>> {
    let endian = Endian::of(bytes);
    let at = endian.long(&bytes[4..]) as usize;
    let count = usize::from(endian.short(&bytes[at..]));
    for entry in bytes[at + 2..at + 2 + count * 12].as_chunks::<12>().0 {
        if endian.short(entry) == target {
            let width = match endian.short(&entry[2..]) {
                1 | 2 | 7 => 1,
                3 => 2,
                4 | 13 => 4,
                kind => panic!("unhandled oracle TIFF field type {kind}"),
            };
            let size = endian.long(&entry[4..]) as usize * width;
            return Some(if size <= 4 {
                entry[8..8 + size].to_vec()
            } else {
                let offset = endian.long(&entry[8..]) as usize;
                bytes[offset..offset + size].to_vec()
            });
        }
    }
    None
}
fn observed_photoshop(path: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(path).unwrap();
    if bytes.starts_with(b"\xff\xd8") {
        let mut found = None;
        let mut at = 2;
        while at + 4 <= bytes.len() {
            assert_eq!(bytes[at], 0xff);
            let marker = bytes[at + 1];
            if matches!(marker, 0xda | 0xd9) {
                break;
            }
            let size = u16::from_be_bytes(bytes[at + 2..at + 4].try_into().unwrap()) as usize;
            let payload = &bytes[at + 4..at + 2 + size];
            if marker == 0xed && payload.starts_with(JPEG_PHOTOSHOP) {
                assert!(found.is_none(), "duplicate Photoshop output segment");
                found = Some(payload[JPEG_PHOTOSHOP.len()..].to_vec());
            }
            at += 2 + size;
        }
        found
    } else if bytes.starts_with(b"\x89PNG") {
        let mut found = None;
        for (kind, payload) in png_chunks(&bytes) {
            if &kind != b"tEXt" {
                continue;
            }
            let Some(hex) = payload.strip_prefix(b"Raw profile type 8bim\0") else {
                continue;
            };
            assert!(found.is_none(), "duplicate Photoshop output chunk");
            let text = std::str::from_utf8(hex).unwrap();
            let mut words = text.split_ascii_whitespace();
            assert_eq!(words.next(), Some("8bim"));
            let count = words.next().unwrap().parse::<usize>().unwrap();
            let hex = words.collect::<String>();
            assert_eq!(hex.len(), count * 2);
            found = Some(
                (0..count)
                    .map(|index| u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).unwrap())
                    .collect(),
            );
        }
        found
    } else if bytes.starts_with(b"II") || bytes.starts_with(b"MM") {
        tiff_tag(&bytes, 34377)
    } else {
        assert!(bytes.starts_with(b"RIFF"));
        assert!(
            !riff_chunks(&bytes)
                .iter()
                .any(|(kind, _)| matches!(kind, b"IPTC" | b"8BIM"))
        );
        None
    }
}
fn assert_payloads(path: &Path, expected: &Payloads) {
    let observed = decoded(path);
    assert_eq!(observed.exif, expected.exif, "EXIF in {path:?}");
    assert_eq!(observed.xmp, expected.xmp, "XMP in {path:?}");
    assert_eq!(
        observed_photoshop(path),
        expected.photoshop,
        "Photoshop/IPTC in {path:?}"
    );
}
fn request(backend: &dyn ProcessingBackend, source: &Path, container: Container) -> ImageJob {
    ImageJob {
        source: source.into(),
        operations: Vec::new(),
        export: ExportSpec {
            encoder: container.encoder(),
            metadata: MetadataPolicy::Preserve,
            color: ColorPolicy::Unmanaged,
            backend: match backend.id() {
                "raster" => BackendPreference::Raster,
                "vips" => BackendPreference::Vips,
                id => panic!("unexpected backend {id}"),
            },
            naming: "{stem}.{ext}".into(),
        },
    }
}
fn run(backend: &dyn ProcessingBackend, job: &ImageJob, output: &Path) -> Verification {
    let source_before = fs::read(&job.source).unwrap();
    backend.supports(job).unwrap();
    let verification = backend
        .execute(
            job,
            output,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap();
    assert!(
        fs::read(&job.source).unwrap() == source_before,
        "metadata processing changed the source"
    );
    verification
}
fn rejected(
    backend: &dyn ProcessingBackend,
    job: &ImageJob,
    output: &Path,
    expected: ErrorKind,
    limits: &SchedulerConfig,
    check_supports: bool,
) -> Error {
    let source_before = fs::read(&job.source).unwrap();
    assert!(!output.exists());
    if check_supports {
        assert_eq!(
            backend.supports(job).unwrap_err().kind(),
            expected,
            "preflight for {:?}",
            job.source
        );
    }
    let error = backend
        .execute(job, output, limits, &CancellationToken::default())
        .unwrap_err();
    assert_eq!(error.kind(), expected, "{error}");
    assert!(!output.exists(), "rejected metadata created an output");
    assert_eq!(
        fs::read(&job.source).unwrap(),
        source_before,
        "rejected metadata changed the source"
    );
    error
}

fn exif_xmp_matrix(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    for (order, endian) in [Endian::Little, Endian::Big].into_iter().enumerate() {
        let payloads = exif_xmp(endian, 1);
        for (i, input) in EXIF_CONTAINERS.into_iter().enumerate() {
            let source = directory
                .path()
                .join(format!("source-{order}-{i}.{}", input.extension()));
            fixture(&source, input, &payloads, None);
            assert_payloads(&source, &payloads);
            for (j, target) in EXIF_CONTAINERS.into_iter().enumerate() {
                let output = directory
                    .path()
                    .join(format!("out-{order}-{i}-{j}.{}", target.extension()));
                let verified = run(backend, &request(backend, &source, target), &output);
                assert_eq!(
                    (verified.width, verified.height),
                    (Some(WIDTH), Some(HEIGHT))
                );
                assert!(verified.method.contains("metadata preserve"));
                assert_payloads(&output, &payloads);
                if !matches!(target, Container::Jpeg) {
                    let actual = image::open(&output).unwrap().to_rgb8();
                    let expected = image::open(&source).unwrap().to_rgb8();
                    assert_eq!(actual.dimensions(), expected.dimensions());
                    let tolerance = if backend.id() == "vips" && matches!(input, Container::Jpeg) {
                        3
                    } else {
                        0
                    };
                    let maximum = actual
                        .as_raw()
                        .iter()
                        .zip(expected.as_raw())
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap();
                    assert!(
                        maximum <= tolerance,
                        "{} {input:?} -> {target:?}: max RGB error={maximum}",
                        backend.id()
                    );
                }
            }
        }
    }
}
fn jpeg_png_jpeg_chain(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    for (index, endian) in [Endian::Little, Endian::Big].into_iter().enumerate() {
        let expected = full_payloads(endian, 1);
        let source = directory.path().join(format!("camera-{index}.jpg"));
        let png = directory.path().join(format!("middle-{index}.png"));
        let jpeg = directory.path().join(format!("roundtrip-{index}.jpg"));
        fixture(&source, Container::Jpeg, &expected, Some(SRGB));
        let mut job = request(backend, &source, Container::Png);
        job.export.color = ColorPolicy::PreserveIcc;
        run(backend, &job, &png);
        assert_payloads(&png, &expected);
        job.source = png;
        job.export.encoder = Container::Jpeg.encoder();
        run(backend, &job, &jpeg);
        assert_payloads(&jpeg, &expected);
        assert_eq!(decoded(&jpeg).icc.as_deref(), Some(SRGB));
    }
}
fn photoshop_matrix(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    let expected = xmp_photoshop();
    for (i, input) in PHOTOSHOP_CONTAINERS.into_iter().enumerate() {
        let source = directory
            .path()
            .join(format!("source-{i}.{}", input.extension()));
        fixture(&source, input, &expected, None);
        assert_payloads(&source, &expected);
        for (j, target) in PHOTOSHOP_CONTAINERS.into_iter().enumerate() {
            let output = directory
                .path()
                .join(format!("out-{i}-{j}.{}", target.extension()));
            run(backend, &request(backend, &source, target), &output);
            assert_payloads(&output, &expected);
        }
    }
}
fn orientation_pixels(backend: &dyn ProcessingBackend, tolerance: u8) {
    let directory = tempfile::tempdir().unwrap();
    let mut maximum_error = 0;
    for (i, endian) in [Endian::Little, Endian::Big].into_iter().enumerate() {
        let original = exif_xmp(endian, 6);
        let source = directory.path().join(format!("rotated-{i}.jpg"));
        fixture(&source, Container::Jpeg, &original, None);
        assert_payloads(&source, &original);
        let decoder = ImageReader::open(&source).unwrap().into_decoder().unwrap();
        let mut oriented = DynamicImage::from_decoder(decoder).unwrap();
        assert_eq!((oriented.width(), oriented.height()), (WIDTH, HEIGHT));
        // The oracle starts with raw JPEG samples and applies Orientation=6
        // explicitly, independently of the backend's load/operation functions.
        oriented.apply_orientation(image::metadata::Orientation::from_exif(6).unwrap());
        for user_rotate in [false, true] {
            let output = directory
                .path()
                .join(format!("normalized-{i}-{user_rotate}.png"));
            let expected = if user_rotate {
                oriented.rotate90()
            } else {
                oriented.clone()
            }
            .to_rgba8();
            let mut job = request(backend, &source, Container::Png);
            if user_rotate {
                job.operations.push(Operation::Rotate { degrees: 90 });
            }
            run(backend, &job, &output);
            let mut normalized = original.clone();
            endian.put_short(
                &mut normalized.exif.as_mut().unwrap()[EXIF_ORIENTATION..],
                1,
            );
            assert_payloads(&output, &normalized);
            let actual = image::open(&output).unwrap().to_rgba8();
            assert_eq!(actual.dimensions(), expected.dimensions());
            for (actual, expected) in actual.pixels().zip(expected.pixels()) {
                for channel in 0..3 {
                    let difference = actual[channel].abs_diff(expected[channel]);
                    maximum_error = maximum_error.max(difference);
                    assert!(
                        difference <= tolerance,
                        "orientation pixel mismatch: {actual:?} != {expected:?}; error={difference}, allowed={tolerance}"
                    );
                }
                assert_eq!(actual[3], expected[3]);
            }
            let mut decoder = ImageReader::open(&output).unwrap().into_decoder().unwrap();
            assert_eq!(
                decoder.orientation().unwrap(),
                image::metadata::Orientation::NoTransforms
            );
        }
    }
    println!(
        "{} Orientation=6 oracle: maximum RGB channel error={maximum_error}; allowed={tolerance}",
        backend.id()
    );
}
fn strip_with_icc(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    for (i, input) in PHOTOSHOP_CONTAINERS.into_iter().enumerate() {
        let expected = if matches!(input, Container::Tiff) {
            xmp_photoshop()
        } else {
            full_payloads(Endian::Little, 6)
        };
        let source = directory
            .path()
            .join(format!("tagged-{i}.{}", input.extension()));
        fixture(&source, input, &expected, Some(SRGB));
        assert_payloads(&source, &expected);
        assert_eq!(decoded(&source).icc.as_deref(), Some(SRGB));
        for (j, target) in ALL_CONTAINERS.into_iter().enumerate() {
            let output = directory
                .path()
                .join(format!("stripped-{i}-{j}.{}", target.extension()));
            let mut job = request(backend, &source, target);
            job.export.metadata = MetadataPolicy::Strip;
            job.export.color = ColorPolicy::PreserveIcc;
            let verified = run(backend, &job, &output);
            assert!(verified.method.contains("metadata strip"));
            assert_payloads(&output, &Payloads::default());
            assert_eq!(decoded(&output).icc.as_deref(), Some(SRGB));
        }
    }
    let source = directory.path().join("unmanaged-source.jpg");
    let output = directory.path().join("unmanaged-output.png");
    let expected = full_payloads(Endian::Big, 1);
    fixture(&source, Container::Jpeg, &expected, Some(SRGB));
    run(backend, &request(backend, &source, Container::Png), &output);
    assert_payloads(&output, &expected);
    assert_eq!(
        decoded(&output).icc,
        None,
        "ordinary Preserve must not override Unmanaged ICC"
    );
}
fn unsupported_layouts(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    let limits = SchedulerConfig::default();
    for (i, input) in EXIF_CONTAINERS.into_iter().enumerate() {
        let source = directory
            .path()
            .join(format!("exif-{i}.{}", input.extension()));
        fixture(&source, input, &exif_xmp(Endian::Little, 1), None);
        let output = directory.path().join(format!("relocation-{i}.tiff"));
        let error = rejected(
            backend,
            &request(backend, &source, Container::Tiff),
            &output,
            ErrorKind::UnsupportedPolicy,
            &limits,
            true,
        );
        assert!(error.to_string().contains("relocation"));
    }
    for (i, input) in PHOTOSHOP_CONTAINERS.into_iter().enumerate() {
        let source = directory
            .path()
            .join(format!("photoshop-{i}.{}", input.extension()));
        fixture(&source, input, &xmp_photoshop(), None);
        let output = directory.path().join(format!("unsupported-{i}.webp"));
        let error = rejected(
            backend,
            &request(backend, &source, Container::Webp),
            &output,
            ErrorKind::UnsupportedPolicy,
            &limits,
            true,
        );
        assert!(error.to_string().contains("WebP"));
    }
    let source = directory.path().join("remove-gps.jpg");
    fixture(&source, Container::Jpeg, &exif_xmp(Endian::Little, 1), None);
    let mut job = request(backend, &source, Container::Png);
    job.export.metadata = MetadataPolicy::RemoveGps;
    rejected(
        backend,
        &job,
        &directory.path().join("remove-gps.png"),
        ErrorKind::UnsupportedPolicy,
        &limits,
        true,
    );
    // A valid large PNG XMP packet cannot fit a standard single JPEG APP1.
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><padding>{}</padding></x:xmpmeta>",
        "a".repeat(70_000)
    );
    let source = directory.path().join("too-large-for-jpeg.png");
    fixture(
        &source,
        Container::Png,
        &Payloads {
            xmp: Some(xmp.into_bytes()),
            ..Default::default()
        },
        None,
    );
    rejected(
        backend,
        &request(backend, &source, Container::Jpeg),
        &directory.path().join("too-large.jpg"),
        ErrorKind::UnsupportedPolicy,
        &limits,
        true,
    );
}
fn malformed_exif(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    for (order, endian) in [Endian::Little, Endian::Big].into_iter().enumerate() {
        for case in 0..7 {
            let mut broken = exif(endian, 6);
            match case {
                0 => broken.truncate(10),
                1 => endian.put_short(&mut broken[EXIF_ORIENTATION..], 9),
                2 => endian.put_short(&mut broken[24..], 4),
                3 => endian.put_long(&mut broken[42..], u32::MAX),
                4 => endian.put_long(&mut broken[42..], 8),
                5 => endian.put_long(&mut broken[14..], u32::MAX),
                _ => {
                    endian.entry(&mut broken[10..], 0x0112, 3, 1, 0);
                    endian.put_short(&mut broken[18..], 6);
                }
            }
            let source = directory.path().join(format!("bad-{order}-{case}.jpg"));
            fixture(
                &source,
                Container::Jpeg,
                &Payloads {
                    exif: Some(broken),
                    ..Default::default()
                },
                None,
            );
            let output = directory.path().join(format!("bad-{order}-{case}.png"));
            rejected(
                backend,
                &request(backend, &source, Container::Png),
                &output,
                ErrorKind::SourceUnreadable,
                &SchedulerConfig::default(),
                true,
            );
        }
    }
}
fn duplicate_and_corrupt(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    let payloads = exif_xmp(Endian::Little, 1);
    for (i, container) in EXIF_CONTAINERS.into_iter().enumerate() {
        for xmp in [false, true] {
            let source = directory
                .path()
                .join(format!("duplicate-{i}-{xmp}.{}", container.extension()));
            fixture(&source, container, &payloads, None);
            let extra = if xmp {
                Payloads {
                    xmp: payloads.xmp.clone(),
                    ..Default::default()
                }
            } else {
                Payloads {
                    exif: payloads.exif.clone(),
                    ..Default::default()
                }
            };
            let original = fs::read(&source).unwrap();
            let bytes = match container {
                Container::Jpeg => inject_jpeg(&original, &extra),
                Container::Png => inject_png(&original, &extra),
                Container::Webp => {
                    let mut bytes = original;
                    if xmp {
                        bytes.extend(riff_chunk(b"XMP ", extra.xmp.as_deref().unwrap()));
                    } else {
                        bytes.extend(riff_chunk(b"EXIF", extra.exif.as_deref().unwrap()));
                    }
                    finish_riff(&mut bytes);
                    bytes
                }
                Container::Tiff => unreachable!(),
            };
            fs::write(&source, bytes).unwrap();
            let output = directory
                .path()
                .join(format!("duplicate-{i}-{xmp}-output.png"));
            rejected(
                backend,
                &request(backend, &source, Container::Png),
                &output,
                ErrorKind::SourceUnreadable,
                &SchedulerConfig::default(),
                true,
            );
        }
    }
    let source = directory.path().join("crc.png");
    fixture(&source, Container::Png, &payloads, None);
    let mut bytes = fs::read(&source).unwrap();
    assert_eq!(&bytes[37..41], b"eXIf");
    let length = u32::from_be_bytes(bytes[33..37].try_into().unwrap()) as usize;
    bytes[41 + length] ^= 1;
    fs::write(&source, bytes).unwrap();
    rejected(
        backend,
        &request(backend, &source, Container::Png),
        &directory.path().join("crc-output.png"),
        ErrorKind::SourceUnreadable,
        &SchedulerConfig::default(),
        true,
    );
}
fn metadata_budgets(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("compressed-text.png");
    encode_pixels(&source, Container::Png, None);
    let original = fs::read(&source).unwrap();
    let text = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><padding>{}</padding></x:xmpmeta>",
        "b".repeat(100_000)
    );
    let mut compressor = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    compressor.write_all(text.as_bytes()).unwrap();
    let compressed = compressor.finish().unwrap();
    let mut payload = b"XML:com.adobe.xmp\0\x01\0\0\0".to_vec();
    payload.extend_from_slice(&compressed);
    let mut bytes = original[..33].to_vec();
    bytes.extend(png_chunk(b"iTXt", &payload));
    bytes.extend_from_slice(&original[33..]);
    fs::write(&source, bytes).unwrap();
    let job = request(backend, &source, Container::Png);
    let limits = SchedulerConfig {
        memory_budget_mb: 1,
        ..Default::default()
    };
    let error = rejected(
        backend,
        &job,
        &directory.path().join("expansion.png"),
        ErrorKind::BudgetExceeded,
        &limits,
        false,
    );
    assert!(
        error.to_string().contains("decompression"),
        "expected the metadata decompression bound, got {error}"
    );
    let source = directory.path().join("input-budget.jpg");
    fixture(&source, Container::Jpeg, &exif_xmp(Endian::Big, 1), None);
    let job = request(backend, &source, Container::Png);
    let limits = SchedulerConfig {
        max_input_bytes: fs::metadata(&source).unwrap().len() - 1,
        ..Default::default()
    };
    rejected(
        backend,
        &job,
        &directory.path().join("input-budget.png"),
        ErrorKind::BudgetExceeded,
        &limits,
        false,
    );
}
fn large_raw_profile(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    let mut photoshop = photoshop();
    // Keep the small, valid IPTC resource and add one opaque resource. The raw
    // payload is 9 MiB, while PNG's required hexadecimal text exceeds 18 MiB.
    let opaque_length = 9 * 1024 * 1024 - photoshop.len() - 12;
    photoshop.extend_from_slice(b"8BIM\x0f\x00\0\0");
    photoshop.extend_from_slice(&(opaque_length as u32).to_be_bytes());
    photoshop.extend((0..opaque_length).map(|index| (index % 251) as u8));
    if opaque_length % 2 == 1 {
        photoshop.push(0);
    }
    let payloads = Payloads {
        photoshop: Some(photoshop),
        ..Default::default()
    };
    for (i, input) in [Container::Tiff, Container::Png].into_iter().enumerate() {
        let source = directory
            .path()
            .join(format!("large-raw-{i}.{}", input.extension()));
        fixture(&source, input, &payloads, None);
        let source_payload = observed_photoshop(&source).unwrap();
        assert!(
            source_payload.as_slice() == payloads.photoshop.as_deref().unwrap(),
            "independent fixture readback differs"
        );
        drop(source_payload);
        let output = directory.path().join(format!("large-raw-output-{i}.png"));
        run(backend, &request(backend, &source, Container::Png), &output);
        assert!(fs::metadata(&output).unwrap().len() > 18 * 1024 * 1024);
        let actual = observed_photoshop(&output).unwrap();
        assert!(
            actual.as_slice() == payloads.photoshop.as_deref().unwrap(),
            "9 MiB raw Photoshop payload changed in PNG hex transport"
        );
        let ancillary = decoded(&output);
        assert_eq!(ancillary.exif, None);
        assert_eq!(ancillary.xmp, None);
        assert_eq!(ancillary.icc, None);
    }
}
fn conflicting_xmp_orientation(backend: &dyn ProcessingBackend) {
    let directory = tempfile::tempdir().unwrap();
    let conflict = std::str::from_utf8(XMP)
        .unwrap()
        .replace("tiff:Orientation=\"1\"", "tiff:Orientation=\"6\"");
    let element = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/"><tiff:Orientation>6</tiff:Orientation></x:xmpmeta>"#;
    for (i, xmp) in [
        conflict.as_bytes(),
        element.as_slice(),
        b"<!DOCTYPE x [<!ENTITY e '1'>]><x/>".as_slice(),
    ]
    .into_iter()
    .enumerate()
    {
        let source = directory.path().join(format!("conflict-{i}.jpg"));
        fixture(
            &source,
            Container::Jpeg,
            &Payloads {
                xmp: Some(xmp.to_vec()),
                ..Default::default()
            },
            None,
        );
        rejected(
            backend,
            &request(backend, &source, Container::Png),
            &directory.path().join(format!("conflict-{i}.png")),
            ErrorKind::UnsupportedPolicy,
            &SchedulerConfig::default(),
            true,
        );
    }
}

#[test]
fn raster_exif_and_xmp_are_identical_for_all_nine_container_pairs_and_both_endians() {
    exif_xmp_matrix(&RasterBackend);
}
#[test]
fn raster_jpeg_png_jpeg_round_trip_keeps_exif_xmp_photoshop_and_icc_bytes() {
    jpeg_png_jpeg_chain(&RasterBackend);
}
#[test]
fn raster_xmp_and_photoshop_iptc_are_identical_for_all_nine_supported_pairs() {
    photoshop_matrix(&RasterBackend);
}
#[test]
fn raster_orientation_is_normalized_after_autorotation_with_and_without_user_rotation() {
    orientation_pixels(&RasterBackend, 0);
}
#[test]
fn raster_strip_and_preserve_icc_are_independent_for_every_target_container() {
    strip_with_icc(&RasterBackend);
}
#[test]
fn raster_unsupported_metadata_layouts_fail_before_output_creation() {
    unsupported_layouts(&RasterBackend);
}
#[test]
fn raster_bad_exif_is_rejected_without_source_changes_or_output_creation() {
    malformed_exif(&RasterBackend);
}
#[test]
fn raster_duplicate_blocks_and_corrupt_metadata_crc_are_not_silently_dropped() {
    duplicate_and_corrupt(&RasterBackend);
}
#[test]
fn raster_metadata_decompression_and_source_byte_budgets_are_enforced() {
    metadata_budgets(&RasterBackend);
}
#[test]
fn raster_nine_mib_raw_photoshop_survives_png_hex_expansion() {
    large_raw_profile(&RasterBackend);
}
#[test]
fn raster_nonidentity_xmp_orientation_and_dtd_are_explicitly_unsupported() {
    conflicting_xmp_orientation(&RasterBackend);
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with JPEG/PNG/WebP/TIFF codecs"]
fn native_metadata_cross_container_bytes_and_jpeg_png_jpeg_round_trip() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    exif_xmp_matrix(&backend);
    jpeg_png_jpeg_chain(&backend);
    photoshop_matrix(&backend);
}
#[test]
#[ignore = "requires pinned libvips >=8.19 with JPEG/PNG/WebP/TIFF codecs"]
fn native_metadata_orientation_pixels_and_independent_icc_policy() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    // Native libjpeg and the independent Rust JPEG decoder can round RGB by a
    // few levels. Geometry, normalized EXIF bytes, dimensions and alpha are exact.
    orientation_pixels(&backend, 3);
    strip_with_icc(&backend);
}
#[test]
#[ignore = "requires pinned libvips >=8.19 with JPEG/PNG/WebP/TIFF codecs"]
fn native_metadata_rejections_preserve_source_and_precede_output_creation() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    unsupported_layouts(&backend);
    malformed_exif(&backend);
    duplicate_and_corrupt(&backend);
    conflicting_xmp_orientation(&backend);
}
#[test]
#[ignore = "requires pinned libvips >=8.19 with JPEG/PNG/WebP/TIFF codecs"]
fn native_metadata_decompression_and_source_byte_budgets_are_enforced() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    metadata_budgets(&backend);
    large_raw_profile(&backend);
}
