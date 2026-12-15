//! UI preview scheduling. All rendering and RGBA -> BGRA conversion happen off-thread.
use gpui_kit::{App, RenderImage, Window};
use imag2_app::{
    AppService, BackendPreference, CancellationToken, ColorPolicy, EncoderConfig, ExportSpec, Fit,
    ImageInfo, MetadataPolicy, Node, NodeKind, Operation, PngCompression, SCHEMA_VERSION, Workflow,
    preview::{PreviewImage, PreviewRequest, PreviewService},
};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
};

pub const THUMBNAIL_EDGE: u32 = 96;
pub const SELECTED_EDGE: u32 = 1024;
// The 350 logical px panel has ~477 image pixels at 150% scaling. A 512px
// request can use a VGA camera preview instead of decoding a full-size JPEG.
pub const DNG_SELECTED_EDGE: u32 = 512;
const MAX_QUEUED: usize = 32;
const MAX_THUMBNAILS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Thumbnail,
    Selected,
}

/// Interactive previews decode straight to display pixels. Exact previews run
/// the real export and verify it, so they may be much slower.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewQuality {
    Interactive,
    Exact,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RequestId {
    generation: u64,
    source: PathBuf,
    kind: PreviewKind,
    quality: PreviewQuality,
}

struct Work {
    id: RequestId,
    request: PreviewRequest,
    cancel: CancellationToken,
    /// Explicit refresh must bypass the service's metadata-keyed display cache.
    refresh: bool,
}
#[derive(Default)]
struct RequestQueue {
    generation: u64,
    queued: VecDeque<Work>,
    active: Option<(RequestId, CancellationToken)>,
    refresh: bool,
}
impl RequestQueue {
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.queued.clear();
        if let Some((_, cancel)) = &self.active {
            cancel.cancel();
        }
    }

    fn enqueue(
        &mut self,
        kind: PreviewKind,
        quality: PreviewQuality,
        request: PreviewRequest,
    ) -> bool {
        let id = RequestId {
            generation: self.generation,
            source: request.source.clone(),
            kind,
            quality,
        };
        if self.queued.iter().any(|work| work.id == id)
            || self
                .active
                .as_ref()
                .is_some_and(|(active, _)| *active == id)
        {
            return false;
        }
        if self.queued.len() == MAX_QUEUED {
            if kind == PreviewKind::Thumbnail {
                return false;
            }
            self.queued.pop_back();
        }
        let work = Work {
            id,
            request,
            cancel: CancellationToken::default(),
            refresh: false,
        };
        if kind == PreviewKind::Selected {
            // The selected image takes priority over the remaining visible thumbnails.
            if let Some((active, cancel)) = &self.active
                && active.kind == PreviewKind::Thumbnail
            {
                cancel.cancel();
            }
            self.queued.push_front(work);
        } else {
            self.queued.push_back(work);
        }
        true
    }

    fn visible(&mut self, paths: &[PathBuf]) {
        self.queued.retain(|work| {
            work.id.kind == PreviewKind::Selected || paths.contains(&work.id.source)
        });
        if let Some((active, cancel)) = &self.active
            && active.kind == PreviewKind::Thumbnail
            && !paths.contains(&active.source)
        {
            cancel.cancel();
        }
    }

    fn take_next(&mut self) -> Option<Work> {
        if self.active.is_some() {
            return None;
        }
        let mut work = self.queued.pop_front()?;
        work.refresh = std::mem::take(&mut self.refresh);
        self.active = Some((work.id.clone(), work.cancel.clone()));
        Some(work)
    }

    fn restore(&mut self, work: Work) {
        self.active = None;
        self.queued.push_front(work);
    }

    fn complete(&mut self, id: &RequestId) -> bool {
        if !self.active.as_ref().is_some_and(|(active, _)| active == id) {
            return false;
        }
        let (_, cancel) = self.active.take().expect("matched active preview");
        id.generation == self.generation && !cancel.is_cancelled()
    }
}

/// A fixed-size cache includes failures, preventing repeated decoding of an unsupported source.
struct BoundedCache<T> {
    entries: BTreeMap<PathBuf, T>,
    order: VecDeque<PathBuf>,
    capacity: usize,
}
impl<T> BoundedCache<T> {
    fn new(capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            order: VecDeque::new(),
            capacity,
        }
    }
    fn get(&self, path: &Path) -> Option<&T> {
        self.entries.get(path)
    }
    fn touch(&mut self, path: &Path) {
        if self.entries.contains_key(path) {
            self.order.retain(|entry| entry != path);
            self.order.push_back(path.to_path_buf());
        }
    }
    fn insert(&mut self, path: PathBuf, value: T) -> Option<T> {
        self.order.retain(|entry| *entry != path);
        self.order.push_back(path.clone());
        let replaced = self.entries.insert(path, value);
        if self.entries.len() > self.capacity {
            let oldest = self.order.pop_front().expect("cache has an oldest entry");
            self.entries.remove(&oldest)
        } else {
            replaced
        }
    }
    fn drain(&mut self) -> impl Iterator<Item = T> + '_ {
        self.order.clear();
        std::mem::take(&mut self.entries).into_values()
    }
}

pub struct DisplayPreview {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
    pub source_info: ImageInfo,
    pub backend_id: String,
    pub backend_version: String,
    pub cache_hit: bool,
    pub elapsed_ms: u64,
    pub quality: PreviewQuality,
}
pub type PreviewOutcome = Result<DisplayPreview, String>;

enum PreviewEvent {
    Ready(Option<String>),
    Finished {
        id: RequestId,
        outcome: Box<PreviewOutcome>,
    },
    Fatal(String),
}

pub struct PreviewController {
    commands: SyncSender<Work>,
    events: Receiver<PreviewEvent>,
    queue: RequestQueue,
    thumbnails: BoundedCache<PreviewOutcome>,
    selected: Option<PreviewOutcome>,
    selected_quality: Option<PreviewQuality>,
    retired: Vec<Arc<RenderImage>>,
    pub ready: bool,
    pub cache_notice: Option<String>,
    pub error: Option<String>,
}
impl PreviewController {
    pub fn new(app: AppService) -> Result<(Self, async_channel::Receiver<()>), String> {
        let (commands, command_rx) = mpsc::sync_channel(1);
        let (event_tx, events) = mpsc::sync_channel(2);
        let (wake, notifications) = async_channel::bounded(1);
        let fatal = event_tx.clone();
        std::thread::Builder::new()
            .name("imag2-preview".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    preview_worker(app, command_rx, event_tx, wake)
                }));
                if result.is_err() {
                    let _ = fatal.send(PreviewEvent::Fatal("预览线程异常退出。".into()));
                }
            })
            .map_err(|error| format!("无法启动预览线程：{error}"))?;
        Ok((
            Self {
                commands,
                events,
                queue: RequestQueue::default(),
                thumbnails: BoundedCache::new(MAX_THUMBNAILS),
                selected: None,
                selected_quality: None,
                retired: Vec::new(),
                ready: false,
                cache_notice: None,
                error: None,
            },
            notifications,
        ))
    }

    pub fn invalidate(&mut self, thumbnails: bool) {
        self.queue.invalidate();
        if let Some(Ok(previous)) = self.selected.take() {
            self.retired.push(previous.image);
        }
        self.selected_quality = None;
        if thumbnails {
            for previous in self.thumbnails.drain().flatten() {
                self.retired.push(previous.image);
            }
        }
    }

    pub fn pause(&mut self) {
        self.queue.invalidate();
    }

    /// Discard display-cache entries before the next work item, including
    /// sources whose size and mtime were preserved by an external editor.
    pub fn refresh(&mut self) {
        self.queue.refresh = true;
    }

    pub fn thumbnail(&self, source: &Path) -> Option<&PreviewOutcome> {
        self.thumbnails.get(source)
    }
    pub fn selected(&self) -> Option<&PreviewOutcome> {
        self.selected.as_ref()
    }
    pub fn visible(&mut self, sources: &[PathBuf]) {
        self.queue.visible(sources);
        for source in sources {
            self.thumbnails.touch(source);
        }
    }
    pub fn request(&mut self, kind: PreviewKind, quality: PreviewQuality, request: PreviewRequest) {
        let already_loaded = match kind {
            PreviewKind::Thumbnail => self.thumbnails.get(&request.source).is_some(),
            PreviewKind::Selected => {
                self.selected.is_some() && self.selected_quality == Some(quality)
            }
        };
        if self.ready && !already_loaded {
            self.queue.enqueue(kind, quality, request);
        }
    }

    pub fn poll(&mut self, window: &mut Window, cx: &mut App) -> bool {
        for image in self.retired.drain(..) {
            cx.drop_image(image, Some(window));
        }
        let mut changed = false;
        for _ in 0..8 {
            let event = match self.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.error.is_none() {
                        self.error = Some("预览服务已断开；重新打开应用可重试。".into());
                        self.ready = false;
                        self.queue.invalidate();
                        changed = true;
                    }
                    break;
                }
            };
            changed = true;
            match event {
                PreviewEvent::Ready(notice) => {
                    self.cache_notice = notice;
                    self.ready = true;
                }
                PreviewEvent::Fatal(error) => {
                    self.ready = false;
                    self.error = Some(error);
                    self.queue.invalidate();
                }
                PreviewEvent::Finished { id, outcome } => {
                    let outcome = *outcome;
                    if !self.queue.complete(&id) {
                        release(outcome, window, cx);
                        continue;
                    }
                    match id.kind {
                        PreviewKind::Selected => {
                            self.selected_quality = Some(id.quality);
                            if let Some(previous) = self.selected.replace(outcome) {
                                release(previous, window, cx);
                            }
                        }
                        PreviewKind::Thumbnail => {
                            if let Some(previous) = self.thumbnails.insert(id.source, outcome) {
                                release(previous, window, cx);
                            }
                        }
                    }
                }
            }
        }
        changed
    }

    pub fn dispatch(&mut self) -> bool {
        if self.ready
            && let Some(work) = self.queue.take_next()
        {
            match self.commands.try_send(work) {
                Ok(()) => {}
                Err(TrySendError::Full(work)) => self.queue.restore(work),
                Err(TrySendError::Disconnected(_)) => {
                    self.ready = false;
                    self.error = Some("预览请求通道已断开。".into());
                    self.queue.invalidate();
                    return true;
                }
            }
        }
        false
    }
}
impl Drop for PreviewController {
    fn drop(&mut self) {
        self.queue.invalidate();
    }
}

fn release(outcome: PreviewOutcome, window: &mut Window, cx: &mut App) {
    if let Ok(preview) = outcome {
        cx.drop_image(preview.image, Some(window));
    }
}

fn preview_worker(
    app: AppService,
    commands: Receiver<Work>,
    events: SyncSender<PreviewEvent>,
    wake: async_channel::Sender<()>,
) {
    let (service, notice) = PreviewService::for_desktop(app);
    if events.send(PreviewEvent::Ready(notice)).is_err() {
        return;
    }
    while let Ok(work) = commands.recv() {
        let quality = work.id.quality;
        if work.refresh {
            service.refresh_interactive();
        }
        let rendered = match quality {
            PreviewQuality::Interactive => service.render_interactive(&work.request, &work.cancel),
            PreviewQuality::Exact => service.render(&work.request, &work.cancel),
        };
        let outcome = rendered
            .map_err(|error| format!("{}: {error}", error.kind()))
            .and_then(|preview| display_preview(preview, quality));
        if events
            .send(PreviewEvent::Finished {
                id: work.id,
                outcome: Box::new(outcome),
            })
            .is_err()
        {
            return;
        }
        // Publish first. A single pending wake covers all queued events, and
        // the regular timer still handles startup, edits and disconnection.
        let _ = wake.try_send(());
    }
}

fn bgra_pixels(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(rgba.len()) {
        return Err("预览像素尺寸与数据长度不一致。".into());
    }
    let mut pixels = rgba.to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(pixels)
}

fn display_preview(preview: PreviewImage, quality: PreviewQuality) -> PreviewOutcome {
    let pixels = bgra_pixels(preview.width, preview.height, &preview.rgba)?;
    let buffer = image::RgbaImage::from_raw(preview.width, preview.height, pixels)
        .ok_or_else(|| "无法构造预览图像。".to_string())?;
    Ok(DisplayPreview {
        image: Arc::new(RenderImage::new([image::Frame::new(buffer)])),
        width: preview.width,
        height: preview.height,
        source_info: preview.source_info,
        backend_id: preview.backend_id,
        backend_version: preview.backend_version,
        cache_hit: preview.cache_hit,
        elapsed_ms: preview.elapsed_ms,
        quality,
    })
}

/// Source-only display, independent of the edited branch and export quality.
pub fn dng_source_workflow() -> (Workflow, String) {
    let branch = "embedded".to_owned();
    let workflow = Workflow {
        schema_version: SCHEMA_VERSION,
        name: "DNG embedded JPEG".into(),
        nodes: vec![
            Node {
                id: "input".into(),
                inputs: vec![],
                kind: NodeKind::Source,
            },
            Node {
                id: branch.clone(),
                inputs: vec!["input".into()],
                kind: NodeKind::Export {
                    export: ExportSpec {
                        encoder: EncoderConfig::DngJxl { effort: 7 },
                        metadata: MetadataPolicy::Preserve,
                        color: ColorPolicy::PreserveIcc,
                        backend: BackendPreference::Auto,
                        naming: "{stem}_{branch}.{ext}".into(),
                    },
                },
            },
        ],
    };
    (workflow, branch)
}

pub fn thumbnail_workflow(managed: bool) -> Workflow {
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "Input thumbnail".into(),
        nodes: vec![
            Node {
                id: "input".into(),
                inputs: Vec::new(),
                kind: NodeKind::Source,
            },
            Node {
                id: "thumbnail_size".into(),
                inputs: vec!["input".into()],
                kind: NodeKind::Operation {
                    operation: Operation::Resize {
                        width: THUMBNAIL_EDGE,
                        height: THUMBNAIL_EDGE,
                        fit: Fit::Inside,
                        upscale: false,
                    },
                },
            },
            Node {
                id: "thumbnail".into(),
                inputs: vec!["thumbnail_size".into()],
                kind: NodeKind::Export {
                    export: ExportSpec {
                        encoder: EncoderConfig::Png {
                            compression: PngCompression::Fast,
                        },
                        metadata: MetadataPolicy::Strip,
                        color: if managed {
                            ColorPolicy::ConvertSrgb
                        } else {
                            ColorPolicy::Unmanaged
                        },
                        backend: BackendPreference::Auto,
                        naming: "{stem}_{branch}.{ext}".into(),
                    },
                },
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BoundedCache, MAX_QUEUED, PreviewKind, PreviewQuality, RequestQueue, SELECTED_EDGE,
        bgra_pixels, thumbnail_workflow,
    };
    use imag2_app::{
        ColorPolicy, MetadataPolicy, NodeKind, SchedulerConfig, preview::PreviewRequest,
    };
    use std::path::PathBuf;

    fn request(source: &str) -> PreviewRequest {
        PreviewRequest {
            source: source.into(),
            workflow: thumbnail_workflow(true),
            branch: "thumbnail".into(),
            maximum_edge: SELECTED_EDGE,
            scheduler: SchedulerConfig::default(),
        }
    }

    #[test]
    fn old_generation_and_cancelled_results_cannot_replace_current_images() {
        let mut queue = RequestQueue::default();
        assert!(queue.enqueue(
            PreviewKind::Selected,
            PreviewQuality::Interactive,
            request("old.png")
        ));
        let old = queue.take_next().unwrap();
        queue.invalidate();
        assert!(old.cancel.is_cancelled());
        assert!(queue.enqueue(
            PreviewKind::Selected,
            PreviewQuality::Interactive,
            request("new.png")
        ));
        assert!(queue.take_next().is_none());
        assert!(!queue.complete(&old.id));
        let current = queue.take_next().unwrap();
        assert_eq!(current.request.source, PathBuf::from("new.png"));
        assert!(queue.complete(&current.id));
        assert!(!queue.complete(&current.id));
    }

    #[test]
    fn scheduling_deduplicates_queued_and_active_requests_and_bounds_backlog() {
        let mut queue = RequestQueue::default();
        for index in 0..1000 {
            queue.enqueue(
                PreviewKind::Thumbnail,
                PreviewQuality::Interactive,
                request(&format!("{index}.png")),
            );
        }
        assert_eq!(queue.queued.len(), MAX_QUEUED);
        assert!(!queue.enqueue(
            PreviewKind::Thumbnail,
            PreviewQuality::Interactive,
            request("0.png")
        ));
        let first = queue.take_next().unwrap();
        assert!(!queue.enqueue(
            PreviewKind::Thumbnail,
            PreviewQuality::Interactive,
            request("0.png")
        ));
        assert!(queue.enqueue(
            PreviewKind::Selected,
            PreviewQuality::Interactive,
            request("selected.png")
        ));
        assert!(first.cancel.is_cancelled());
        assert!(queue.queued.len() <= MAX_QUEUED);
        assert!(!queue.complete(&first.id));
        assert_eq!(queue.take_next().unwrap().id.kind, PreviewKind::Selected);
    }

    #[test]
    fn fast_and_exact_previews_of_one_source_are_distinct_requests() {
        let mut queue = RequestQueue::default();
        assert!(queue.enqueue(
            PreviewKind::Selected,
            PreviewQuality::Interactive,
            request("same.png")
        ));
        let first = queue.take_next().unwrap();
        assert_eq!(first.id.quality, PreviewQuality::Interactive);
        assert!(queue.enqueue(
            PreviewKind::Selected,
            PreviewQuality::Exact,
            request("same.png")
        ));
        assert!(queue.complete(&first.id));
        let second = queue.take_next().unwrap();
        assert_eq!(second.id.quality, PreviewQuality::Exact);
    }

    #[test]
    fn scrolling_prunes_pending_offscreen_thumbnails() {
        let mut queue = RequestQueue::default();
        for source in ["first.png", "second.png", "third.png"] {
            queue.enqueue(
                PreviewKind::Thumbnail,
                PreviewQuality::Interactive,
                request(source),
            );
        }
        let active = queue.take_next().unwrap();
        queue.visible(&[PathBuf::from("third.png")]);
        assert!(active.cancel.is_cancelled());
        assert_eq!(queue.queued.len(), 1);
        assert_eq!(queue.queued[0].id.source, PathBuf::from("third.png"));
    }

    #[test]
    fn thumbnail_states_include_failures_and_evict_to_a_fixed_limit() {
        let mut cache = BoundedCache::new(3);
        for index in 0..1000 {
            cache.insert(
                PathBuf::from(format!("{index}.png")),
                Err::<(), _>("unsupported"),
            );
            assert!(cache.entries.len() <= 3);
            assert!(cache.order.len() <= 3);
        }
        cache.touch(&PathBuf::from("997.png"));
        let evicted = cache.insert(PathBuf::from("latest.png"), Ok(()));
        assert!(evicted.unwrap().is_err());
        assert!(cache.get(&PathBuf::from("997.png")).is_some());
        assert!(cache.get(&PathBuf::from("998.png")).is_none());
        assert_eq!(cache.drain().count(), 3);
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn display_pixels_swap_red_and_blue_without_changing_alpha() {
        assert_eq!(
            bgra_pixels(2, 1, &[11, 22, 33, 44, 55, 66, 77, 88]).unwrap(),
            vec![33, 22, 11, 44, 77, 66, 55, 88]
        );
        assert!(bgra_pixels(0, 1, &[]).is_err());
        assert!(bgra_pixels(2, 2, &[0; 4]).is_err());
    }

    #[test]
    fn thumbnails_are_an_independent_strip_workflow_with_explicit_display_color() {
        for (managed, color) in [
            (true, ColorPolicy::ConvertSrgb),
            (false, ColorPolicy::Unmanaged),
        ] {
            let workflow = thumbnail_workflow(managed);
            assert_eq!(workflow.nodes.len(), 3);
            assert!(matches!(workflow.nodes[0].kind, NodeKind::Source));
            assert!(matches!(
                workflow.nodes[1].kind,
                NodeKind::Operation {
                    operation: imag2_app::Operation::Resize {
                        width: super::THUMBNAIL_EDGE,
                        height: super::THUMBNAIL_EDGE,
                        fit: imag2_app::Fit::Inside,
                        upscale: false,
                    }
                }
            ));
            assert_eq!(workflow.nodes[2].inputs, ["thumbnail_size"]);
            let NodeKind::Export { export } = &workflow.nodes[2].kind else {
                panic!("thumbnail export")
            };
            assert_eq!(export.metadata, MetadataPolicy::Strip);
            assert_eq!(export.color, color);
            imag2_engine::compile_workflow(&workflow).unwrap();
        }
    }
}
