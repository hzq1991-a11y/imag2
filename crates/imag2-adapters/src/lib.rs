//! Adapter discovery is explicit: finding a DLL is not proof of a usable codec.
pub mod dng;
mod exif;
pub mod hardware;
pub mod icc;
pub mod jpegli;
pub mod jxl;
pub mod lazy;
mod metadata;
mod preview;
pub mod raster;
pub mod runtime;
pub mod vips;

use imag2_core::*;
pub use jpegli::LazyJpegli;
pub use jxl::JxlBackend;
pub use lazy::LazyJxlBackend;
pub use raster::RasterBackend;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
pub use vips::VipsBackend;

#[derive(Debug, Clone)]
pub struct AdapterConfig {
    pub vips_library: Option<PathBuf>,
    pub jxl_library: Option<PathBuf>,
    pub jpegli_library: Option<PathBuf>,
    pub backend_threads: usize,
}

impl Default for AdapterConfig {
    fn default() -> Self {
        Self {
            vips_library: None,
            jxl_library: None,
            jpegli_library: None,
            backend_threads: SchedulerConfig::default().backend_threads,
        }
    }
}

pub struct DiscoveredAdapters {
    pub backends: Vec<Arc<dyn ProcessingBackend>>,
    pub components: Vec<ComponentStatus>,
}

/// Startup discovery keeps libjxl unopened until a related request is made.
pub fn discover(config: &AdapterConfig) -> DiscoveredAdapters {
    discover_inner(config, false)
}

/// Explicit diagnostic discovery checks the native libjxl symbols and ABI.
pub fn discover_with_probe(config: &AdapterConfig) -> DiscoveredAdapters {
    discover_inner(config, true)
}

pub fn discover_gpu(config: &AdapterConfig) -> DiscoveredAdapters {
    discover_options(config, true, true)
}

fn discover_inner(config: &AdapterConfig, probe_jxl: bool) -> DiscoveredAdapters {
    discover_options(config, probe_jxl, false)
}

fn discover_options(
    config: &AdapterConfig,
    probe_jxl: bool,
    probe_gpu: bool,
) -> DiscoveredAdapters {
    let mut backends: Vec<Arc<dyn ProcessingBackend>> = Vec::new();
    let mut components = Vec::new();
    let mut pixels = None;
    let icc_status = match VipsBackend::load_with_archive_jxl(
        config.vips_library.as_deref(),
        config.backend_threads.max(1),
        config.jxl_library.as_deref(),
        config.jpegli_library.as_deref(),
    ) {
        Ok(backend) => {
            components.push(ComponentStatus {
                id: "vips".into(),
                available: true,
                version: Some(backend.version()),
                detail: backend.diagnostics(),
            });
            let status = backend.icc_status();
            components.push(if probe_jxl {
                backend.probe_jpegli_component()
            } else {
                backend.jpegli_status()
            });
            pixels = Some(backend.clone());
            backends.push(Arc::new(backend));
            status
        }
        Err(error) => {
            components.push(ComponentStatus {
                id: "vips".into(),
                available: false,
                version: None,
                detail: error.to_string(),
            });
            ComponentStatus {
                id: "metadata-color".into(),
                available: false,
                version: None,
                detail: format!("ICC pixel processing requires libvips: {error}"),
            }
        }
    };
    let jxl =
        Arc::new(LazyJxlBackend::new(config.jxl_library.as_deref()).with_pixels(pixels.clone()));
    let jpeg =
        hardware::JpegBackend::intel(pixels.clone(), jxl.clone(), config.backend_threads.max(1));
    let nvidia_jpeg =
        hardware::JpegBackend::nvidia(pixels.clone(), jxl.clone(), config.backend_threads.max(1));
    let gpu = hardware::Gpu::adapters(pixels, jxl.clone(), config.backend_threads.max(1));
    components.insert(
        0,
        if probe_jxl {
            jxl.probe_component()
        } else {
            jxl.status()
        },
    );
    let dng = dng::DngBackend::new(jxl.clone());
    backends.insert(0, jxl);
    for backend in gpu {
        components.push(if probe_gpu {
            backend.probe_component()
        } else {
            backend.status()
        });
        backends.push(Arc::new(backend));
    }
    components.push(if probe_gpu {
        jpeg.probe_component()
    } else {
        jpeg.status()
    });
    backends.push(Arc::new(jpeg));
    components.push(if probe_gpu {
        nvidia_jpeg.probe_component()
    } else {
        nvidia_jpeg.status()
    });
    backends.push(Arc::new(nvidia_jpeg));
    // RasterBackend remains a reference implementation for parity tests only.
    components.push(if probe_jxl {
        dng.probe_component()
    } else {
        dng.status()
    });
    backends.push(Arc::new(dng));
    components.push(icc_status);
    components.extend(hardware::component_statuses());
    DiscoveredAdapters {
        backends,
        components,
    }
}

/// Minimal header check, without decoding TIFF pixel data. Never flatten extra IFDs.
fn reject_multipage_tiff(path: &Path) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(source_error)?;
    let length = file.metadata().map_err(source_error)?.len();
    let mut header = [0_u8; 16];
    let count = file.read(&mut header).map_err(source_error)?;
    if count < 8 {
        return Err(Error::coded(ErrorKind::SourceUnreadable, "truncated TIFF"));
    }
    let le = match &header[..2] {
        b"II" => true,
        b"MM" => false,
        _ => {
            return Err(Error::coded(
                ErrorKind::SourceUnreadable,
                "invalid TIFF byte order",
            ));
        }
    };
    let u16_at = |b: &[u8]| {
        if le {
            u16::from_le_bytes(b.try_into().unwrap())
        } else {
            u16::from_be_bytes(b.try_into().unwrap())
        }
    };
    let u32_at = |b: &[u8]| {
        if le {
            u32::from_le_bytes(b.try_into().unwrap())
        } else {
            u32::from_be_bytes(b.try_into().unwrap())
        }
    };
    let u64_at = |b: &[u8]| {
        if le {
            u64::from_le_bytes(b.try_into().unwrap())
        } else {
            u64::from_be_bytes(b.try_into().unwrap())
        }
    };
    let (offset, entry_size, count_size, next_size) = match u16_at(&header[2..4]) {
        42 => (u64::from(u32_at(&header[4..8])), 12_u64, 2_u64, 4_usize),
        43 if count == 16 && u16_at(&header[4..6]) == 8 => (u64_at(&header[8..16]), 20, 8, 8),
        _ => {
            return Err(Error::coded(
                ErrorKind::SourceUnreadable,
                "unsupported TIFF header",
            ));
        }
    };
    if offset < 8
        || offset
            .checked_add(count_size)
            .is_none_or(|end| end > length)
    {
        return Err(Error::coded(
            ErrorKind::SourceUnreadable,
            "TIFF IFD offset outside file",
        ));
    }
    file.seek(SeekFrom::Start(offset)).map_err(source_error)?;
    let mut bytes = [0_u8; 8];
    file.read_exact(&mut bytes[..count_size as usize])
        .map_err(source_error)?;
    let count = if count_size == 2 {
        u64::from(u16_at(&bytes[..2]))
    } else {
        u64_at(&bytes)
    };
    let next_pos = count
        .checked_mul(entry_size)
        .and_then(|x| x.checked_add(offset + count_size))
        .ok_or_else(|| Error::coded(ErrorKind::SourceUnreadable, "TIFF IFD size overflow"))?;
    if next_pos
        .checked_add(next_size as u64)
        .is_none_or(|end| end > length)
    {
        return Err(Error::coded(
            ErrorKind::SourceUnreadable,
            "TIFF IFD outside file",
        ));
    }
    file.seek(SeekFrom::Start(next_pos)).map_err(source_error)?;
    file.read_exact(&mut bytes[..next_size])
        .map_err(source_error)?;
    let next = if next_size == 4 {
        u64::from(u32_at(&bytes[..4]))
    } else {
        u64_at(&bytes)
    };
    if next != 0 {
        return Err(Error::coded(
            ErrorKind::UnsupportedFormat,
            "multi-page TIFF requires a frame-aware adapter",
        ));
    }
    Ok(())
}

fn source_error(error: impl std::fmt::Display) -> Error {
    Error::coded(ErrorKind::SourceUnreadable, error.to_string())
}
