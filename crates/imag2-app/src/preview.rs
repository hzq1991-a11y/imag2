//! Blocking preview work for background callers. Export semantics stay in the engine.
use crate::{AppService, PreviewKey};
use imag2_core::*;
use imag2_engine::{BranchPlan, JobState, compile_workflow};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, FileTimes},
    io::{Read, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod interactive;
const MAGIC: &[u8; 8] = b"IMAG2PV1";
const REVISION: &str = "export-then-srgb-rgba-v3-vips";
const MAX_EDGE: u32 = 4096;
const HEADER_LIMIT: usize = 16 * 1024;
const WAIT: Duration = Duration::from_millis(25);

#[derive(Debug, Clone)]
pub struct PreviewConfig {
    /// Dedicated cache directory; only <64 lowercase hex digits>.preview is managed.
    pub directory: PathBuf,
    pub capacity_bytes: u64,
}
impl Default for PreviewConfig {
    fn default() -> Self {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        Self {
            directory: native_path(base).join("imag2").join("preview-cache"),
            capacity_bytes: 512 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PreviewRequest {
    pub source: PathBuf,
    pub workflow: Workflow,
    /// Explicit export node ID; separate DAG branches never share a preview.
    pub branch: String,
    pub maximum_edge: u32,
    pub scheduler: SchedulerConfig,
}

#[derive(Debug, Clone)]
pub struct PreviewImage {
    pub key: String,
    pub width: u32,
    pub height: u32,
    /// Display sRGB RGBA8 (unmanaged inputs are interpreted as sRGB).
    pub rgba: Arc<[u8]>,
    pub source_info: ImageInfo,
    pub backend_id: String,
    pub backend_version: String,
    pub cache_hit: bool,
    pub elapsed_ms: u64,
}

#[derive(Clone)]
pub struct PreviewService(Arc<Inner>);
struct Inner {
    app: AppService,
    config: PreviewConfig,
    // OS-managed lock is released even if the process exits unexpectedly.
    // Drop the lock before removing a per-instance temporary cache.
    lease: Option<File>,
    _temporary: Option<tempfile::TempDir>,
    state: Mutex<State>,
    changed: Condvar,
    interactive: Mutex<interactive::InteractiveCache>,
}
#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    flights: HashMap<String, Arc<Flight>>,
    used: u64,
    clock: u128,
    rendering: bool,
}
struct Entry {
    bytes: u64,
    used: u128,
}
#[derive(Default)]
struct Flight {
    result: Mutex<Option<std::result::Result<PreviewImage, Failure>>>,
    changed: Condvar,
}
#[derive(Clone)]
struct Failure {
    kind: ErrorKind,
    message: String,
}
impl From<&Error> for Failure {
    fn from(error: &Error) -> Self {
        Self {
            kind: error.kind(),
            message: error.to_string(),
        }
    }
}
impl Failure {
    fn error(&self) -> Error {
        Error::coded(self.kind, self.message.clone())
    }
}
struct Prepared {
    key: String,
    workflow: Workflow,
    source_sha256: String,
    fingerprint: imag2_engine::SourceFingerprint,
    source_info: ImageInfo,
    backend_id: String,
    backend_version: String,
    export: ExportSpec,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    revision: String,
    key: String,
    width: u32,
    height: u32,
    rgba_sha256: String,
    source_info: ImageInfo,
    backend_id: String,
    backend_version: String,
}

impl PreviewService {
    pub fn new(app: AppService, config: PreviewConfig) -> Result<Self> {
        Self::open(app, config, None)
    }

    /// Keep in-memory thumbnails independent of the persistent cache lease.
    pub fn for_desktop(app: AppService) -> (Self, Option<String>) {
        Self::with_fallback(app, PreviewConfig::default(), &std::env::temp_dir())
    }

    fn with_fallback(
        app: AppService,
        config: PreviewConfig,
        temp: &Path,
    ) -> (Self, Option<String>) {
        let reason = match Self::new(app.clone(), config.clone()) {
            Ok(service) => return (service, None),
            Err(error) => format!("预览缓存不可用（{}）：{error}", config.directory.display()),
        };
        let private = || -> Result<Self> {
            let dir = tempfile::Builder::new()
                .prefix("imag2-preview-")
                .tempdir_in(temp)?;
            let mut private = config.clone();
            private.directory = dir.path().to_owned();
            Self::open(app.clone(), private, Some(dir))
        };
        match private() {
            Ok(service) => (service, Some(format!("已使用本次会话的临时缓存。{reason}"))),
            Err(error) => (
                Self::assemble(app, config, State::default(), None, None),
                Some(format!(
                    "仅快速预览可用。{reason}。临时缓存也不可用：{error}"
                )),
            ),
        }
    }

    fn open(
        app: AppService,
        mut config: PreviewConfig,
        temporary: Option<tempfile::TempDir>,
    ) -> Result<Self> {
        if config.capacity_bytes == 0 || config.directory.as_os_str().is_empty() {
            return Err(Error::Invalid(
                "preview cache directory and capacity must be nonzero".into(),
            ));
        }
        fs::create_dir_all(&config.directory)?;
        config.directory = config.directory.canonicalize()?;
        let lease = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(config.directory.join(".preview.lock"))?;
        lease.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => Error::coded(ErrorKind::OutputConflict,
                "preview cache directory is in use; clone the existing PreviewService or use another directory"),
            fs::TryLockError::Error(error) => Error::Io(error),
        })?;
        let mut state = State::default();
        for entry in fs::read_dir(&config.directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(key) = name.to_str().and_then(cache_key) else {
                continue;
            };
            if !entry.file_type()?.is_file() {
                continue;
            }
            if state.entries.len() >= 100_000 {
                return Err(Error::coded(
                    ErrorKind::BudgetExceeded,
                    "too many preview cache entries",
                ));
            }
            let metadata = entry.metadata()?;
            let used = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            state.used = state.used.checked_add(metadata.len()).ok_or_else(|| {
                Error::coded(ErrorKind::BudgetExceeded, "preview cache size overflow")
            })?;
            state.clock = state.clock.max(used);
            state.entries.insert(
                key.to_owned(),
                Entry {
                    bytes: metadata.len(),
                    used,
                },
            );
        }
        let service = Self::assemble(app, config, state, Some(lease), temporary);
        service.evict(&mut lock(&service.0.state), 0)?;
        Ok(service)
    }

    fn assemble(
        app: AppService,
        config: PreviewConfig,
        state: State,
        lease: Option<File>,
        temporary: Option<tempfile::TempDir>,
    ) -> Self {
        Self(Arc::new(Inner {
            app,
            config,
            lease,
            _temporary: temporary,
            state: Mutex::new(state),
            changed: Condvar::new(),
            interactive: Mutex::new(interactive::InteractiveCache::default()),
        }))
    }

    /// Hash/probe, decode, encode and cache I/O all happen on the caller's thread.
    /// Call from a worker. Clones share request deduplication and one render permit.
    pub fn render(
        &self,
        request: &PreviewRequest,
        cancel: &CancellationToken,
    ) -> Result<PreviewImage> {
        let start = Instant::now();
        cancel.check()?;
        if self.0.lease.is_none() {
            return Err(Error::coded(
                ErrorKind::Io,
                "精确导出需要可写的预览缓存或临时目录。请切换到快速预览。",
            ));
        }
        let prepared = self.prepare(request)?;
        cancel.check()?;
        let (flight, leader) = {
            let mut state = lock(&self.0.state);
            cancel.check()?;
            if let Some(image) = self.cached(&mut state, &prepared, request)? {
                imag2_engine::check_fingerprint(
                    &request.source,
                    &prepared.fingerprint,
                    request.scheduler.max_input_bytes,
                )?;
                cancel.check()?;
                return Ok(timed(image, start));
            }
            if let Some(flight) = state.flights.get(&prepared.key) {
                (Arc::clone(flight), false)
            } else {
                let flight = Arc::new(Flight::default());
                state
                    .flights
                    .insert(prepared.key.clone(), Arc::clone(&flight));
                (flight, true)
            }
        };
        if !leader {
            let mut result = lock(&flight.result);
            loop {
                cancel.check()?;
                if let Some(result) = &*result {
                    if result.is_ok() {
                        imag2_engine::check_fingerprint(
                            &request.source,
                            &prepared.fingerprint,
                            request.scheduler.max_input_bytes,
                        )?;
                        cancel.check()?;
                    }
                    return result
                        .clone()
                        .map(|image| timed(image, start))
                        .map_err(|error| error.error());
                }
                result = flight
                    .changed
                    .wait_timeout(result, WAIT)
                    .unwrap_or_else(|poison| poison.into_inner())
                    .0;
            }
        }
        // Always publish a result, including adapter panics, so joiners cannot hang.
        let result = catch_unwind(AssertUnwindSafe(|| {
            self.generate(request, &prepared, cancel)
        }))
        .unwrap_or_else(|_| {
            Err(Error::coded(
                ErrorKind::BackendPanic,
                "preview worker panicked",
            ))
        })
        .map(|image| timed(image, start));
        {
            let mut state = lock(&self.0.state);
            *lock(&flight.result) = Some(result.as_ref().map(Clone::clone).map_err(Failure::from));
            state.flights.remove(&prepared.key);
        }
        flight.changed.notify_all();
        result
    }

    fn prepare(&self, request: &PreviewRequest) -> Result<Prepared> {
        request.scheduler.validate()?;
        if request.maximum_edge == 0 || request.maximum_edge > MAX_EDGE {
            return Err(Error::Invalid(format!(
                "preview edge must be 1..{MAX_EDGE}"
            )));
        }
        let compiled = compile_workflow(&request.workflow)?;
        let branch = compiled
            .branches
            .iter()
            .find(|branch| branch.id == request.branch)
            .ok_or_else(|| Error::Invalid(format!("unknown preview branch {}", request.branch)))?;
        if !matches!(
            branch.export.encoder,
            EncoderConfig::Jpeg { .. }
                | EncoderConfig::Jpegli { .. }
                | EncoderConfig::Png { .. }
                | EncoderConfig::WebpLossless
                | EncoderConfig::Tiff
                | EncoderConfig::Jxl { .. }
                | EncoderConfig::Avif { .. }
                | EncoderConfig::Heic { .. }
                | EncoderConfig::Vips { .. }
        ) {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "preview requires a JPEG/PNG/WebP/TIFF/JXL/AVIF/HEIC pixel export; reconstruction and RAW are separate paths",
            ));
        }
        if matches!(&branch.export.encoder, EncoderConfig::Vips {name,..} if matches!(name.as_str(),"dzsave"|"rawsave"))
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "Deep Zoom and headerless pixels have no standalone display preview; use quick preview",
            ));
        }
        let workflow = branch_workflow(branch);
        // Planning never creates this directory. Even a cache hit must honor the
        // current input/pixel/memory limits and the original backend's rejection.
        let plan = self.0.app.plan(&BatchRequest {
            workflow: workflow.clone(),
            inputs: vec![request.source.clone()],
            output_dir: self.0.config.directory.join(".preview-preflight"),
            collision: CollisionPolicy::Error,
            scheduler: request.scheduler.clone(),
        })?;
        let job = &plan.jobs[0];
        if let Some(error) = &job.preflight_error {
            return Err(Error::coded(error.code, error.message.clone()));
        }
        let fingerprint = job
            .source_fingerprint
            .as_ref()
            .ok_or_else(|| Error::Processing("preview plan has no source fingerprint".into()))?;
        let source_info = job
            .image_info
            .clone()
            .ok_or_else(|| Error::Processing("preview plan has no source probe".into()))?;
        let backend_id = job
            .backend_id
            .clone()
            .ok_or_else(|| Error::Unavailable("preview plan has no backend".into()))?;
        let mut statuses = self.0.app.registry.statuses();
        // Reading back the first hardware export probes its decoder. Probe
        // history is diagnostic text, not a change to the codec or pixels.
        // Keep availability, codec versions and the startup component snapshot.
        for status in &mut statuses {
            if matches!(
                status.id.as_str(),
                "nvidia-avif" | "intel-avif" | "nvidia-heic" | "intel-heic"
            ) {
                status.detail.clear();
            }
        }
        let backend_version = statuses
            .iter()
            .find(|status| status.id == backend_id)
            .and_then(|status| status.version.clone())
            .ok_or_else(|| Error::Unavailable("selected preview backend has no version".into()))?;
        // Display conversion can also use vips/LCMS after an ICC-preserving export.
        // Include the actual adapter set and renderer revision, not a hardcoded DLL version.
        let mut versions = format!(
            "{REVISION}:{}:{}:{}:{}",
            backend_id,
            backend_version,
            serde_json::to_string(&statuses)?,
            serde_json::to_string(self.0.app.components())?
        );
        // Old exact previews of mirrored DNGs can have the wrong pixels even
        // when the source digest and dimensions are unchanged.
        if request
            .source
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
        {
            versions.push_str(":dng-ifd0-orientation-v1");
        }
        let base = PreviewKey::new(
            fingerprint.sha256.clone(),
            &request.workflow,
            request.maximum_edge,
            versions,
        )?;
        let key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                base,
                &request.branch,
                &request.scheduler
            ))?)
        );
        Ok(Prepared {
            key,
            workflow,
            source_sha256: fingerprint.sha256.clone(),
            fingerprint: fingerprint.clone(),
            source_info,
            backend_id,
            backend_version,
            export: branch.export.clone(),
        })
    }

    fn generate(
        &self,
        request: &PreviewRequest,
        prepared: &Prepared,
        cancel: &CancellationToken,
    ) -> Result<PreviewImage> {
        let _permit = self.permit(cancel)?;
        {
            let mut state = lock(&self.0.state);
            if let Some(image) = self.cached(&mut state, prepared, request)? {
                imag2_engine::check_fingerprint(
                    &request.source,
                    &prepared.fingerprint,
                    request.scheduler.max_input_bytes,
                )?;
                cancel.check()?;
                return Ok(image);
            }
        }
        cancel.check()?;
        let scratch = tempfile::Builder::new()
            .prefix(".render-")
            .tempdir_in(&self.0.config.directory)?;
        let report = self.0.app.run(
            &BatchRequest {
                workflow: prepared.workflow.clone(),
                inputs: vec![request.source.clone()],
                output_dir: scratch.path().join("export"),
                collision: CollisionPolicy::Error,
                scheduler: request.scheduler.clone(),
            },
            cancel,
            |_| {},
        )?;
        let output = checked_output(&report)?;
        if output.source_hash != prepared.source_sha256 {
            return Err(Error::coded(
                ErrorKind::SourceChanged,
                "source changed while preparing preview",
            ));
        }
        if output.backend.as_deref() != Some(&prepared.backend_id)
            || output.backend_version.as_deref() != Some(&prepared.backend_version)
        {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                "preview backend changed after preflight",
            ));
        }
        // Export first: JPEG quality/background and all metadata/color rejections
        // are real. Only then reduce the exported pixels for screen display.
        let mut display_limits = request.scheduler.clone();
        display_limits.max_input_bytes = display_limits.memory_budget_mb * 1024 * 1024;
        let display_color = if prepared.export.color == ColorPolicy::PreserveIcc
            && (matches!(
                prepared.export.encoder,
                EncoderConfig::Jxl { .. } | EncoderConfig::Avif { .. } | EncoderConfig::Heic { .. }
            ) || imag2_adapters::icc::read_profile(&output.output, &display_limits)?.is_some())
        {
            ColorPolicy::ConvertSrgb
        } else {
            ColorPolicy::Unmanaged
        };
        let display_backend = if display_color == ColorPolicy::ConvertSrgb
            && !matches!(
                prepared.export.encoder,
                EncoderConfig::Avif { .. } | EncoderConfig::Heic { .. }
            ) {
            BackendPreference::Auto
        } else {
            match prepared.backend_id.as_str() {
                "raster" => BackendPreference::Raster,
                "nvidia-avif" | "nvidia-heic" => BackendPreference::Auto,
                "intel-avif" | "intel-heic"
                    if matches!(
                        prepared.export.encoder,
                        EncoderConfig::Avif { .. } | EncoderConfig::Heic { .. }
                    ) =>
                {
                    BackendPreference::Intel
                }
                "intel-avif" | "intel-heic" => BackendPreference::Auto,
                "intel-jpeg" if matches!(prepared.export.encoder, EncoderConfig::Jpeg { .. }) => {
                    BackendPreference::Intel
                }
                "intel-jpeg" => BackendPreference::Auto,
                "nvidia-jpeg" => BackendPreference::Auto,
                "vips" => BackendPreference::Vips,
                _ => prepared.export.backend,
            }
        };
        let mut operations = vec![];
        if let EncoderConfig::Vips { name, args } = &prepared.export.encoder {
            let loader = vips::readback(name).ok_or_else(|| {
                Error::coded(
                    ErrorKind::UnsupportedFormat,
                    format!("no exact preview decoder for {name}"),
                )
            })?;
            let mut options = vips::Args::new();
            if name == "csvsave"
                && let Some(separator) = args.get("separator")
            {
                options.insert("separator".into(), separator.clone());
            }
            operations.push(Operation::Vips {
                name: loader.into(),
                args: options,
            });
        }
        operations.push(Operation::Resize {
            width: request.maximum_edge,
            height: request.maximum_edge,
            fit: Fit::Inside,
            upscale: false,
        });
        let display = branch_workflow(&BranchPlan {
            id: "display".into(),
            operations,
            export: ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                metadata: MetadataPolicy::Strip,
                color: display_color,
                backend: display_backend,
                naming: "display.{ext}".into(),
            },
        });
        let display_report = self.0.app.run(
            &BatchRequest {
                workflow: display,
                inputs: vec![output.output.clone()],
                output_dir: scratch.path().join("display"),
                collision: CollisionPolicy::Error,
                scheduler: display_limits.clone(),
            },
            cancel,
            |_| {},
        )?;
        let display_output = checked_output(&display_report)?;
        cancel.check()?;
        let mut reader = image::ImageReader::open(&display_output.output)?.with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(request.maximum_edge);
        limits.max_image_height = Some(request.maximum_edge);
        limits.max_alloc = Some(display_limits.memory_budget_mb * 1024 * 1024);
        reader.limits(limits);
        let image = reader
            .decode()
            .map_err(|error| Error::coded(ErrorKind::VerificationFailed, error.to_string()))?
            .into_rgba8();
        let (width, height) = image.dimensions();
        let image = PreviewImage {
            key: prepared.key.clone(),
            width,
            height,
            rgba: image.into_raw().into(),
            source_info: prepared.source_info.clone(),
            backend_id: prepared.backend_id.clone(),
            backend_version: prepared.backend_version.clone(),
            cache_hit: false,
            elapsed_ms: 0,
        };
        imag2_engine::check_fingerprint(
            &request.source,
            &prepared.fingerprint,
            request.scheduler.max_input_bytes,
        )?;
        cancel.check()?;
        self.store(&mut lock(&self.0.state), &image)?;
        cancel.check()?;
        Ok(image)
    }

    fn permit(&self, cancel: &CancellationToken) -> Result<Permit<'_>> {
        let mut state = lock(&self.0.state);
        while state.rendering {
            cancel.check()?;
            state = self
                .0
                .changed
                .wait_timeout(state, WAIT)
                .unwrap_or_else(|poison| poison.into_inner())
                .0;
        }
        cancel.check()?;
        state.rendering = true;
        Ok(Permit(self))
    }

    fn path(&self, key: &str) -> PathBuf {
        self.0.config.directory.join(format!("{key}.preview"))
    }

    fn cached(
        &self,
        state: &mut State,
        prepared: &Prepared,
        request: &PreviewRequest,
    ) -> Result<Option<PreviewImage>> {
        if !state.entries.contains_key(&prepared.key) {
            return Ok(None);
        }
        let path = self.path(&prepared.key);
        let loaded = read_cache(&path, prepared, request);
        match loaded {
            Ok(image) => {
                state.clock = state.clock.max(now()).saturating_add(1);
                if let Some(entry) = state.entries.get_mut(&prepared.key) {
                    entry.used = state.clock;
                }
                // A disk timestamp preserves recency across process restarts.
                if let Ok(file) = File::options().write(true).open(&path) {
                    let _ = file.set_times(FileTimes::new().set_modified(SystemTime::now()));
                }
                Ok(Some(image))
            }
            Err(_) => {
                // A truncated/foreign cache entry is never interpreted as an image.
                self.remove(state, &prepared.key)?;
                Ok(None)
            }
        }
    }

    fn store(&self, state: &mut State, image: &PreviewImage) -> Result<()> {
        let header = serde_json::to_vec(&Header {
            revision: REVISION.into(),
            key: image.key.clone(),
            width: image.width,
            height: image.height,
            rgba_sha256: format!("{:x}", Sha256::digest(&image.rgba)),
            source_info: image.source_info.clone(),
            backend_id: image.backend_id.clone(),
            backend_version: image.backend_version.clone(),
        })?;
        let bytes = (MAGIC.len() + 4 + header.len() + image.rgba.len()) as u64;
        // An oversized result is usable for this request, but cannot displace the whole cache.
        if bytes > self.0.config.capacity_bytes {
            return Ok(());
        }
        self.evict(state, bytes)?;
        let path = self.path(&image.key);
        // The directory lease keeps accounting exclusive. Replace only our
        // generated filename atomically; source paths never enter this writer.
        let mut file = tempfile::NamedTempFile::new_in(&self.0.config.directory)?;
        file.write_all(MAGIC)?;
        file.write_all(&(header.len() as u32).to_le_bytes())?;
        file.write_all(&header)?;
        file.write_all(&image.rgba)?;
        file.as_file().sync_all()?;
        file.persist(&path)
            .map_err(|error| Error::Io(error.error))?;
        state.clock = state.clock.max(now()).saturating_add(1);
        if let Some(previous) = state.entries.insert(
            image.key.clone(),
            Entry {
                bytes,
                used: state.clock,
            },
        ) {
            state.used = state.used.saturating_sub(previous.bytes);
        }
        state.used += bytes;
        Ok(())
    }

    fn evict(&self, state: &mut State, incoming: u64) -> Result<()> {
        while state.used > self.0.config.capacity_bytes.saturating_sub(incoming) {
            let Some(key) = state
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.remove(state, &key)?;
        }
        Ok(())
    }
    fn remove(&self, state: &mut State, key: &str) -> Result<()> {
        let path = self.path(key);
        debug_assert_eq!(path.parent(), Some(self.0.config.directory.as_path()));
        match fs::remove_file(path) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        if let Some(entry) = state.entries.remove(key) {
            state.used = state.used.saturating_sub(entry.bytes);
        }
        Ok(())
    }
}

fn read_cache(path: &Path, prepared: &Prepared, request: &PreviewRequest) -> Result<PreviewImage> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(Error::Processing(
            "cache entry is not a regular file".into(),
        ));
    }
    let mut file = File::open(path)?;
    let mut magic = [0; 8];
    file.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(Error::Processing("invalid preview cache signature".into()));
    }
    let mut size = [0; 4];
    file.read_exact(&mut size)?;
    let size = u32::from_le_bytes(size) as usize;
    if size > HEADER_LIMIT {
        return Err(Error::Processing("oversized preview cache header".into()));
    }
    let mut header = vec![0; size];
    file.read_exact(&mut header)?;
    let header: Header = serde_json::from_slice(&header)?;
    let bytes = u64::from(header.width)
        .checked_mul(u64::from(header.height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| Error::Processing("preview cache dimensions overflow".into()))?;
    if header.revision != REVISION
        || header.key != prepared.key
        || header.backend_id != prepared.backend_id
        || header.backend_version != prepared.backend_version
        || header.width == 0
        || header.height == 0
        || header.width > request.maximum_edge
        || header.height > request.maximum_edge
        || bytes / 4 > request.scheduler.max_pixels
        || bytes > request.scheduler.memory_budget_mb * 1024 * 1024
        || metadata.len() != 12 + size as u64 + bytes
    {
        return Err(Error::Processing(
            "invalid preview cache dimensions or identity".into(),
        ));
    }
    let mut rgba = vec![0; bytes as usize];
    file.read_exact(&mut rgba)?;
    if format!("{:x}", Sha256::digest(&rgba)) != header.rgba_sha256 {
        return Err(Error::Processing(
            "preview cache pixel hash mismatch".into(),
        ));
    }
    Ok(PreviewImage {
        key: header.key,
        width: header.width,
        height: header.height,
        rgba: rgba.into(),
        source_info: header.source_info,
        backend_id: header.backend_id,
        backend_version: header.backend_version,
        cache_hit: true,
        elapsed_ms: 0,
    })
}
fn checked_output(report: &imag2_engine::BatchReport) -> Result<&imag2_engine::JobReport> {
    let job = report
        .jobs
        .first()
        .ok_or_else(|| Error::Processing("preview produced no job".into()))?;
    if job.state != JobState::Succeeded {
        return Err(job
            .error
            .as_ref()
            .map(|error| Error::coded(error.code, error.message.clone()))
            .unwrap_or_else(|| Error::Processing("preview export did not complete".into())));
    }
    Ok(job)
}
fn branch_workflow(branch: &BranchPlan) -> Workflow {
    let mut nodes = vec![Node {
        id: "source".into(),
        inputs: vec![],
        kind: NodeKind::Source,
    }];
    let mut previous = "source".to_owned();
    for (index, operation) in branch.operations.iter().enumerate() {
        let id = format!("step-{index}");
        nodes.push(Node {
            id: id.clone(),
            inputs: vec![previous],
            kind: NodeKind::Operation {
                operation: operation.clone(),
            },
        });
        previous = id;
    }
    let mut export = branch.export.clone();
    export.naming = "result.{ext}".into();
    nodes.push(Node {
        id: "output".into(),
        inputs: vec![previous],
        kind: NodeKind::Export { export },
    });
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "Preview".into(),
        nodes,
    }
}
fn cache_key(name: &str) -> Option<&str> {
    let key = name.strip_suffix(".preview")?;
    (key.len() == 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    .then_some(key)
}
fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}
fn timed(mut image: PreviewImage, start: Instant) -> PreviewImage {
    image.elapsed_ms = start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    image
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}
struct Permit<'a>(&'a PreviewService);
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        lock(&self.0.0.state).rendering = false;
        self.0.0.changed.notify_all();
    }
}

#[cfg(test)]
mod tests;
