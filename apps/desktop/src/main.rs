//! Native GPUI Kit workstation. Encoding and filesystem work stay in imag2-app.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod controls;
mod document;
mod document_graph;
#[cfg(test)]
mod form_tests;
mod forms;
mod library;
mod preview;
mod queue;
#[cfg(test)]
mod retry_tests;
mod settings;
#[cfg(test)]
mod tests;
mod vips_ui;
use controls::{
    FormEditor, PickerEvent, PickerItem, PickerState, picker, select_control, selected,
};
use forms::{OperationCategory, OperationKind, OutputFormat, encoder_values, operation_values};
use gpui_kit::component::select::SearchableVec;
use preview::{
    PreviewController, PreviewKind, PreviewQuality, SELECTED_EDGE, THUMBNAIL_EDGE,
    thumbnail_workflow,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::{Duration, Instant},
};

use gpui_kit::base::StyledExt;
use gpui_kit::component::{
    Theme, ThemeMode, TitleBar,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{InteractiveElement, StatefulInteractiveElement, *};
use imag2_app::{
    AdapterConfig, AppService, Axis, BackendPreference, BatchEvent, BatchPlan, BatchReport,
    BatchRequest, CancellationToken, CollisionPolicy, ColorPolicy, ComponentStatus, EncoderConfig,
    ExportSpec, Fit, ImportReport, MetadataPolicy, Node, NodeKind, Operation, Quantization,
    SCHEMA_VERSION, SchedulerConfig, Workflow,
    dependencies::{DependencyReport, InstallOptions},
    import_paths, native_path,
    preview::PreviewRequest,
};
use imag2_engine::JobState;

static APP_ICON: std::sync::LazyLock<std::sync::Arc<Image>> = std::sync::LazyLock::new(|| {
    std::sync::Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../../flux-operator.svg").to_vec(),
    ))
});

const BG: u32 = 0x10151e;
const PANEL: u32 = 0x171e29;
const SURFACE: u32 = 0x202b3b;
const BORDER: u32 = 0x2c394b;
const TEXT: u32 = 0xe2e9f2;
const MUTED: u32 = 0x93a3b8;
const ACCENT: u32 = 0x83c5ee;
const GREEN: u32 = 0x91d5ad;
const RED: u32 = 0xf498a6;
const AMBER: u32 = 0xe8c58b;
const MAX_LOG: usize = 160;
const COLOR_OPTIONS: [(ColorPolicy, &str, &str); 4] = [
    (
        ColorPolicy::Unmanaged,
        "unmanaged",
        "不做色彩转换（移除 ICC）",
    ),
    (
        ColorPolicy::PreserveIcc,
        "preserve_icc",
        "保留 ICC 配置文件",
    ),
    (
        ColorPolicy::TagSrgb,
        "tag_srgb",
        "标记为 sRGB（嵌入标准 ICC）",
    ),
    (ColorPolicy::ConvertSrgb, "convert_srgb", "转换为 sRGB"),
];

fn color_key(policy: ColorPolicy) -> &'static str {
    match policy {
        ColorPolicy::Unmanaged => "unmanaged",
        ColorPolicy::PreserveIcc => "preserve_icc",
        ColorPolicy::TagSrgb => "tag_srgb",
        ColorPolicy::ConvertSrgb => "convert_srgb",
    }
}

fn color_policy(key: &str) -> std::result::Result<ColorPolicy, String> {
    COLOR_OPTIONS
        .iter()
        .find(|(_, value, _)| *value == key)
        .map(|(policy, _, _)| *policy)
        .ok_or_else(|| format!("未知色彩策略：{key}"))
}

const METADATA_OPTIONS: [(MetadataPolicy, &str, &str); 3] = [
    (MetadataPolicy::Strip, "strip", "Strip · 移除普通元数据"),
    (
        MetadataPolicy::Preserve,
        "preserve",
        "Preserve · 保留普通元数据",
    ),
    (
        MetadataPolicy::RemoveGps,
        "remove_gps",
        "RemoveGps · 移除 EXIF GPS",
    ),
];

fn metadata_key(policy: MetadataPolicy) -> &'static str {
    match policy {
        MetadataPolicy::Strip => "strip",
        MetadataPolicy::Preserve => "preserve",
        MetadataPolicy::RemoveGps => "remove_gps",
    }
}

fn metadata_policy(key: &str) -> std::result::Result<MetadataPolicy, String> {
    METADATA_OPTIONS
        .iter()
        .find(|(_, value, _)| *value == key)
        .map(|(policy, _, _)| *policy)
        .ok_or_else(|| format!("不支持的元数据策略：{key}；请选择 Strip / Preserve / RemoveGps。"))
}

fn output_policies(
    format: OutputFormat,
    pixel_metadata: MetadataPolicy,
    pixel_color: ColorPolicy,
) -> (MetadataPolicy, ColorPolicy) {
    if format.reconstruction() {
        (MetadataPolicy::Preserve, ColorPolicy::PreserveIcc)
    } else {
        (pixel_metadata, pixel_color)
    }
}

fn requires_metadata_strip(format: OutputFormat) -> bool {
    format == OutputFormat::Jxl
}

fn dng_source(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
}

fn show_dng_source(tab: Tab, format: OutputFormat, path: &std::path::Path) -> bool {
    dng_source(path) && (tab == Tab::Input || format.reconstruction())
}

fn selected_preview_quality(
    tab: Tab,
    format: OutputFormat,
    path: &std::path::Path,
    quality: PreviewQuality,
) -> Option<PreviewQuality> {
    if show_dng_source(tab, format, path) {
        Some(PreviewQuality::Interactive)
    } else {
        (!format.reconstruction()).then_some(quality)
    }
}

fn output_metadata_options(format: OutputFormat) -> Vec<PickerItem> {
    METADATA_OPTIONS
        .into_iter()
        .filter(|(policy, _, _)| {
            if format.reconstruction() {
                *policy == MetadataPolicy::Preserve
            } else {
                !requires_metadata_strip(format) || *policy == MetadataPolicy::Strip
            }
        })
        .map(|(_, value, title)| PickerItem::new(value, title))
        .collect()
}

fn validate_output_policies(
    format: OutputFormat,
    metadata: MetadataPolicy,
) -> std::result::Result<(), String> {
    if requires_metadata_strip(format) && metadata != MetadataPolicy::Strip {
        return Err(format!(
            "{} 当前仅支持 Strip 元数据，请选择 Strip 后再执行。",
            format.label()
        ));
    }
    Ok(())
}

fn nvidia_uses_ffmpeg() -> bool {
    !cfg!(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc"
    )) || std::env::var_os("IMAG2_FFMPEG").is_some()
}

fn validate_quantization(
    encoder: &EncoderConfig,
    backend: BackendPreference,
    ffmpeg: bool,
) -> std::result::Result<(), String> {
    if ffmpeg
        && matches!(backend, BackendPreference::Auto | BackendPreference::Nvidia)
        && matches!(
            encoder,
            EncoderConfig::Avif {
                quantization: Quantization::Iq | Quantization::IqPlus,
                ..
            } | EncoderConfig::Heic {
                quantization: Quantization::Iq | Quantization::IqPlus,
                ..
            }
        )
    {
        return Err("NVIDIA 的 FFmpeg 兼容模式不支持 IQ 和 IQ+。请选择标准量化、切换到 Intel，或在支持原生 NVIDIA 的平台取消设置 IMAG2_FFMPEG 后重启。".into());
    }
    Ok(())
}

fn validate_hardware_output(
    format: OutputFormat,
    backend: BackendPreference,
) -> std::result::Result<(), String> {
    if matches!(format, OutputFormat::Avif | OutputFormat::Heic)
        && !matches!(
            backend,
            BackendPreference::Auto | BackendPreference::Nvidia | BackendPreference::Intel
        )
    {
        return Err(format!(
            "{} 请选择自动、NVIDIA 或 Intel 后端。",
            format.label()
        ));
    }
    Ok(())
}

fn editable_output(export: &ExportSpec) -> std::result::Result<OutputFormat, String> {
    if export.backend == BackendPreference::Raster {
        return Err("此工作流指定了已移除的 Rust raster。请将 JSON 中的 backend 改为 vips 或 auto，导出前检查预览。".into());
    }
    let format = OutputFormat::from_encoder(&export.encoder)?;
    if matches!(format, OutputFormat::Vips(_)) {
        vips_ui::validate_policy(format, export.metadata, export.color, export.backend)?;
    }
    validate_output_policies(format, export.metadata)?;
    validate_hardware_output(format, export.backend)?;
    validate_quantization(&export.encoder, export.backend, nvidia_uses_ffmpeg())?;
    if output_policies(format, export.metadata, export.color) != (export.metadata, export.color) {
        return Err(format!(
            "{} 须使用 Preserve 元数据与 PreserveIcc 色彩策略。",
            format.label()
        ));
    }
    if format.reconstruction() && export.backend != BackendPreference::Auto {
        return Err(format!("{} 必须使用自动后端选择。", format.label()));
    }
    Ok(format)
}

const HELP: &str = "imag2-desktop [OPTIONS] [FILE_OR_DIRECTORY ...]\n\n  --output-dir PATH     Common destination (default: beside each input)\n  --preset PATH         Load a workflow JSON before importing paths\n  --no-recursive        Import only the top level of directories\n  --vips-library PATH   Explicit libvips DLL path\n  --jxl-library PATH    Explicit libjxl DLL path\n  --jpegli-library PATH Explicit jpegli bridge DLL path\n  --backend-threads N   Backend threads fixed at startup (1-64; default: 4)\n  --                    Treat remaining arguments as paths\n  -h, --help            Print this help without opening a window\n\nOpen About to check runtime libraries. Use imag2 doctor --gpu for full diagnostics.\n";

#[derive(Default)]
struct Startup {
    paths: Vec<PathBuf>,
    output: Option<PathBuf>,
    preset: Option<PathBuf>,
    no_recursive: bool,
    adapters: AdapterConfig,
    /// True when --backend-threads was given: an explicit flag beats the saved value.
    threads_explicit: bool,
    settings: settings::Loaded,
}

fn parse_args() -> std::result::Result<Option<Startup>, String> {
    parse_args_from(std::env::args_os().skip(1))
}

fn parse_args_from(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> std::result::Result<Option<Startup>, String> {
    let mut options = Startup::default();
    let mut args = args.into_iter();
    while let Some(argument) = args.next() {
        let flag = argument.to_string_lossy();
        match flag.as_ref() {
            "--help" | "-h" => return Ok(None),
            "--" => {
                options.paths.extend(args.map(native_path));
                break;
            }
            "--backend-threads" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--backend-threads requires an integer".to_string())?;
                options.adapters.backend_threads = value
                    .to_string_lossy()
                    .parse::<usize>()
                    .ok()
                    .filter(|value| (1..=64).contains(value))
                    .ok_or_else(|| {
                        "--backend-threads must be an integer from 1 to 64".to_string()
                    })?;
                options.threads_explicit = true;
            }
            "--no-recursive" => options.no_recursive = true,
            "--output-dir" | "--preset" | "--vips-library" | "--jxl-library"
            | "--jpegli-library" => {
                let value = args
                    .next()
                    .ok_or_else(|| format!("{flag} requires a path"))?;
                let path = native_path(value);
                match flag.as_ref() {
                    "--output-dir" => options.output = Some(path),
                    "--preset" => options.preset = Some(path),
                    "--vips-library" => options.adapters.vips_library = Some(path),
                    "--jxl-library" => options.adapters.jxl_library = Some(path),
                    _ => options.adapters.jpegli_library = Some(path),
                }
            }
            _ if flag.starts_with('-') => return Err(format!("unknown option {flag}; use --help")),
            _ => options.paths.push(native_path(argument)),
        }
    }
    Ok(Some(options))
}

fn main() {
    let mut options = match parse_args() {
        Ok(Some(options)) => options,
        Ok(None) => {
            print!("{HELP}");
            return;
        }
        Err(error) => {
            eprintln!("imag2: {error}");
            std::process::exit(2);
        }
    };
    // Settings live beside the executable. An explicit --backend-threads flag
    // still wins over the remembered value.
    options.settings = settings::load_default();
    if !options.threads_explicit {
        options.adapters.backend_threads = options.settings.settings.backend_threads;
    }
    let app = gpui_kit::application().with_assets(gpui_kit::assets::Assets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options_window = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1380.), px(920.)),
                cx,
            ))),
            window_min_size: Some(size(px(1100.), px(720.))),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options_window, cx, move |window, cx| {
            window.set_window_title("imag2 · Image Workstation");
            cx.new(|cx| Desktop::new(options, window, cx))
        })
        .expect("failed to open imag2 desktop window");
        cx.activate(true);
    });
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Input,
    Actions,
    Output,
    Status,
    Settings,
    About,
}
impl Tab {
    const ALL: [Self; 6] = [
        Self::Input,
        Self::Actions,
        Self::Output,
        Self::Status,
        Self::Settings,
        Self::About,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Input => "输入",
            Self::Actions => "动作",
            Self::Output => "输出",
            Self::Status => "状态",
            Self::Settings => "设置",
            Self::About => "关于",
        }
    }
    fn next(self) -> Option<Self> {
        match self {
            Self::Input => Some(Self::Actions),
            Self::Actions => Some(Self::Output),
            Self::Output => Some(Self::Status),
            _ => None,
        }
    }
    fn previous(self) -> Option<Self> {
        match self {
            Self::Actions => Some(Self::Input),
            Self::Output => Some(Self::Actions),
            Self::Status => Some(Self::Output),
            _ => None,
        }
    }
    fn can_advance(self, input_count: usize) -> bool {
        self.next().is_some() && (self != Self::Input || input_count > 0)
    }
    fn after_submit(self, phase: Phase) -> Self {
        if matches!(phase, Phase::Planning | Phase::Running | Phase::Failed) {
            Self::Status
        } else {
            self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputPreviewState {
    Ready,
    Failed,
    Pending,
}
impl InputPreviewState {
    fn from_outcome<T, E>(outcome: Option<&std::result::Result<T, E>>) -> Self {
        match outcome {
            Some(Ok(_)) => Self::Ready,
            Some(Err(_)) => Self::Failed,
            None => Self::Pending,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum InputFilter {
    #[default]
    All,
    Ready,
    Failed,
    Pending,
}
impl InputFilter {
    const ALL: [Self; 4] = [Self::All, Self::Ready, Self::Failed, Self::Pending];

    fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Ready => "ready",
            Self::Failed => "failed",
            Self::Pending => "pending",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Ready => "预览就绪",
            Self::Failed => "预览失败",
            Self::Pending => "待处理",
        }
    }
    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|filter| filter.key() == key)
    }
    fn matches(self, state: InputPreviewState) -> bool {
        match self {
            Self::All => true,
            Self::Ready => state == InputPreviewState::Ready,
            Self::Failed => state == InputPreviewState::Failed,
            Self::Pending => state == InputPreviewState::Pending,
        }
    }
}

/// A frame's filtered rows always map back to the original input indices.
struct InputListView {
    indices: Vec<usize>,
}
impl InputListView {
    fn new(states: impl IntoIterator<Item = InputPreviewState>, filter: InputFilter) -> Self {
        Self {
            indices: states
                .into_iter()
                .enumerate()
                .filter_map(|(index, state)| filter.matches(state).then_some(index))
                .collect(),
        }
    }
    fn input_index(&self, row: usize) -> Option<usize> {
        self.indices.get(row).copied()
    }
    fn row_index(&self, input: usize) -> Option<usize> {
        self.indices.iter().position(|&index| index == input)
    }
    fn input_indices(&self, range: std::ops::Range<usize>) -> Vec<usize> {
        self.indices
            .iter()
            .skip(range.start)
            .take(range.end.saturating_sub(range.start))
            .copied()
            .collect()
    }
}

fn merge_input_paths(
    inputs: Vec<PathBuf>,
    selected: Option<usize>,
    imported: Vec<PathBuf>,
) -> (Vec<PathBuf>, Option<usize>) {
    let selected_path = selected.and_then(|index| inputs.get(index)).cloned();
    let mut files: BTreeSet<_> = inputs.into_iter().collect();
    files.extend(imported);
    let inputs: Vec<_> = files.into_iter().collect();
    let selected = selected_path
        .and_then(|path| inputs.iter().position(|input| *input == path))
        .or_else(|| (!inputs.is_empty()).then_some(0));
    (inputs, selected)
}

fn remove_input_path(inputs: &mut Vec<PathBuf>, selected: Option<usize>) -> Option<usize> {
    let index = selected.filter(|&index| index < inputs.len())?;
    inputs.remove(index);
    (!inputs.is_empty()).then(|| index.min(inputs.len() - 1))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Idle,
    Importing,
    Planning,
    Running,
    Loading,
    Saving,
    Failed,
}
impl Phase {
    fn label(self) -> &'static str {
        match self {
            Self::Starting => "正在探测组件",
            Self::Idle => "就绪",
            Self::Importing => "正在导入",
            Self::Planning => "正在预检",
            Self::Running => "正在处理",
            Self::Loading => "正在加载预设",
            Self::Saving => "正在保存",
            Self::Failed => "后台服务不可用",
        }
    }
}

struct OperationEditor {
    kind: OperationKind,
    form: FormEditor,
    expanded: bool,
}
impl OperationEditor {
    fn new(
        kind: OperationKind,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Self {
        Self {
            kind,
            form: FormEditor::new(kind.fields(), operation_values(&operation), window, cx),
            expanded: true,
        }
    }
    fn read(&self, cx: &gpui_kit::App) -> std::result::Result<Operation, String> {
        self.kind.read(&self.form.values(cx))
    }
}

#[derive(Clone)]
struct ActionDrag {
    index: usize,
    title: String,
}
impl Render for ActionDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_4()
            .py_2()
            .rounded_md()
            .bg(rgb(SURFACE))
            .text_color(rgb(ACCENT))
            .child(format!("移动：{}", self.title))
    }
}
fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from == to || from >= items.len() || to >= items.len() {
        return false;
    }
    let item = items.remove(from);
    items.insert(to, item);
    true
}
fn action_items(category: OperationCategory) -> Vec<PickerItem> {
    OperationKind::ALL
        .into_iter()
        .filter(|kind| kind.category() == category)
        .map(|kind| {
            PickerItem::new(
                kind.key(),
                format!("{} · {}", kind.label(), kind.default_operation().label()),
            )
        })
        .collect()
}

#[derive(Clone)]
struct QueueRow {
    id: usize,
    source: PathBuf,
    output: PathBuf,
    branch: String,
    backend: String,
    state: JobState,
    detail: String,
}
struct PlanView {
    rows: Vec<QueueRow>,
    memory_budget_mb: u64,
    workers: usize,
}
impl PlanView {
    fn new(plan: &BatchPlan) -> Self {
        Self {
            rows: plan
                .jobs
                .iter()
                .map(|job| QueueRow {
                    id: job.job_id,
                    source: job.source.clone(),
                    output: job.output.clone(),
                    branch: job.branch.clone(),
                    backend: job.backend_id.clone().unwrap_or_else(|| "—".into()),
                    state: job.state,
                    detail: job
                        .preflight_error
                        .as_ref()
                        .map(|error| format!("{}: {}", error.code, error.message))
                        .or_else(|| job.skip_reason.clone())
                        .unwrap_or_else(|| {
                            format!(
                                "预估内存 {:.1} MiB",
                                job.estimated_memory_bytes as f64 / 1_048_576.
                            )
                        }),
                })
                .collect(),
            memory_budget_mb: plan.scheduler.memory_budget_mb,
            workers: plan.scheduler.file_workers,
        }
    }
}

enum Command {
    Import {
        paths: Vec<PathBuf>,
        recursive: bool,
        max_files: usize,
    },
    Plan(BatchRequest, bool),
    Run {
        request: BatchRequest,
        beside_sources: bool,
        cancel: CancellationToken,
    },
    Retry {
        job_id: usize,
        cancel: CancellationToken,
    },
    Dependencies {
        install: bool,
        options: InstallOptions,
    },
    Load(PathBuf),
    LoadDraft,
    SaveDraft {
        workflow: Workflow,
        revision: Option<String>,
    },
    Save {
        path: PathBuf,
        workflow: Workflow,
        revision: Option<String>,
    },
    SaveReport {
        path: PathBuf,
        report: BatchReport,
    },
}
fn import_command(paths: Vec<PathBuf>, recursive: bool, max_files: usize) -> Command {
    Command::Import {
        paths,
        recursive,
        max_files,
    }
}
enum WorkerEvent {
    Ready {
        components: Vec<ComponentStatus>,
        preview_app: AppService,
    },
    Imported(std::result::Result<ImportReport, String>),
    Planned(std::result::Result<PlanView, String>),
    RetryPlanned(PlanView),
    Progress(BatchEvent),
    Finished(BatchReport),
    Loaded(std::result::Result<imag2_app::workflows::WorkflowFile, String>),
    DraftLoaded(std::result::Result<Option<imag2_app::workflows::WorkflowFile>, String>),
    DraftSaved(std::result::Result<imag2_app::workflows::WorkflowFile, String>),
    DocumentSaved(std::result::Result<imag2_app::workflows::WorkflowFile, String>),
    Recent(Vec<PathBuf>, Option<String>),
    Saved(std::result::Result<PathBuf, String>),
    DependencyProgress(String),
    Dependencies(DependencyReport, bool),
    Failed(String),
    Fatal(String),
}

fn worker(config: AdapterConfig, commands: Receiver<Command>, events: Sender<WorkerEvent>) {
    let dependency_config = config.clone();
    let service = AppService::new(config);
    if events
        .send(WorkerEvent::Ready {
            components: service.components().to_vec(),
            preview_app: service.clone(),
        })
        .is_err()
    {
        return;
    }
    let documents = imag2_app::workflows::WorkflowFileStore::from_app_data()
        .map_err(|error| format!("{}: {error}", error.kind()));
    if let Ok(store) = &documents {
        let (recent, diagnostic) = store.recent_with_diagnostic();
        let _ = events.send(WorkerEvent::Recent(recent, diagnostic));
    }
    let mut retry_context: Option<(BatchPlan, BatchReport)> = None;
    let plan_request = |request: &BatchRequest, beside_sources| {
        if beside_sources {
            service.plan_beside_sources(request)
        } else {
            service.plan(request)
        }
    };
    while let Ok(command) = commands.recv() {
        let event = match command {
            Command::Import {
                paths,
                recursive,
                max_files,
            } => WorkerEvent::Imported(
                import_paths(&paths, recursive, max_files)
                    .map_err(|error| format!("{}: {}", error.kind(), error)),
            ),
            Command::Dependencies { install, options } => WorkerEvent::Dependencies(
                imag2_app::dependencies::manage_with_options(
                    &dependency_config,
                    install,
                    &options,
                    |line| {
                        let _ = events.send(WorkerEvent::DependencyProgress(line.to_owned()));
                    },
                ),
                install,
            ),
            Command::Plan(request, beside_sources) => {
                retry_context = None;
                WorkerEvent::Planned(
                    plan_request(&request, beside_sources)
                        .map(|plan| PlanView::new(&plan))
                        .map_err(|error| format!("{}: {}", error.kind(), error)),
                )
            }
            Command::Run {
                request,
                beside_sources,
                cancel,
            } => {
                retry_context = None;
                match plan_request(&request, beside_sources) {
                    Ok(plan) => {
                        if events
                            .send(WorkerEvent::Planned(Ok(PlanView::new(&plan))))
                            .is_err()
                        {
                            cancel.cancel();
                            return;
                        }
                        let original = plan.clone();
                        let progress = events.clone();
                        let report = service.execute_plan(plan, &cancel, move |event| {
                            let _ = progress.send(WorkerEvent::Progress(event));
                        });
                        retry_context = Some((original, report.clone()));
                        WorkerEvent::Finished(report)
                    }
                    Err(error) => WorkerEvent::Failed(format!("{}: {}", error.kind(), error)),
                }
            }
            Command::Retry { job_id, cancel } => {
                let planned = retry_context
                    .as_ref()
                    .ok_or_else(|| "没有可重试的原批次。".to_string())
                    .and_then(|(original, previous)| {
                        service
                            .plan_job_retry(original, previous, job_id)
                            .map_err(|error| format!("{}: {error}", error.kind()))
                    });
                match planned {
                    Ok(plan) => {
                        if events
                            .send(WorkerEvent::RetryPlanned(PlanView::new(&plan)))
                            .is_err()
                        {
                            cancel.cancel();
                            return;
                        }
                        let progress = events.clone();
                        let report = service.execute_plan(plan, &cancel, move |event| {
                            let _ = progress.send(WorkerEvent::Progress(event));
                        });
                        if let Some((_, previous)) = &mut retry_context {
                            for retried in &report.jobs {
                                if let Some(job) = previous
                                    .jobs
                                    .iter_mut()
                                    .find(|job| job.job_id == retried.job_id)
                                {
                                    *job = retried.clone();
                                }
                            }
                        }
                        WorkerEvent::Finished(report)
                    }
                    Err(error) => WorkerEvent::Failed(error),
                }
            }
            Command::Load(path) => {
                WorkerEvent::Loaded(documents.as_ref().map_err(Clone::clone).and_then(|store| {
                    store
                        .open(&path)
                        .map_err(|error| format!("{}: {error}", error.kind()))
                }))
            }
            Command::LoadDraft => WorkerEvent::DraftLoaded(
                documents
                    .as_ref()
                    .map_err(Clone::clone)
                    .and_then(|store| document::DraftStore::new(store).load()),
            ),
            Command::SaveDraft { workflow, revision } => {
                WorkerEvent::DraftSaved(documents.as_ref().map_err(Clone::clone).and_then(
                    |store| document::DraftStore::new(store).save(&workflow, revision.as_deref()),
                ))
            }
            Command::Save {
                path,
                workflow,
                revision,
            } => WorkerEvent::DocumentSaved(documents.as_ref().map_err(Clone::clone).and_then(
                |store| {
                    store
                        .save(&path, &workflow, revision.as_deref())
                        .map_err(|error| format!("{}: {error}", error.kind()))
                },
            )),
            Command::SaveReport { path, report } => WorkerEvent::Saved(
                imag2_app::save_json_new(&path, &report)
                    .map(|()| path)
                    .map_err(|error| format!("{}: {}", error.kind(), error)),
            ),
        };
        let refresh_recent = matches!(
            event,
            WorkerEvent::Loaded(Ok(_)) | WorkerEvent::DocumentSaved(Ok(_))
        );
        if events.send(event).is_err() {
            return;
        }
        if refresh_recent && let Ok(store) = &documents {
            let (recent, diagnostic) = store.recent_with_diagnostic();
            let _ = events.send(WorkerEvent::Recent(recent, diagnostic));
        }
    }
}

struct Desktop {
    commands: Sender<Command>,
    events: Receiver<WorkerEvent>,
    phase: Phase,
    tab: Tab,
    backend_threads: usize,
    max_pixels: Entity<InputState>,
    max_input: Entity<InputState>,
    max_files: Entity<InputState>,
    dialog_pending: bool,
    service_ready: bool,
    components: Vec<ComponentStatus>,
    dependencies: Option<DependencyReport>,
    deps_busy: bool,
    deps_silent: bool,
    deps_proxy: Entity<InputState>,
    deps_offline: bool,
    saved_settings: settings::SavedSettings,
    settings_path: Option<PathBuf>,
    settings_notice: String,
    inputs: Vec<PathBuf>,
    selected_input: Option<usize>,
    input_filter: InputFilter,
    input_filter_picker: Entity<PickerState>,
    input_scroll: UniformListScrollHandle,
    thumbnail_indices: Vec<usize>,
    previews: Option<PreviewController>,
    preview_due: Instant,
    preview_problem: Option<String>,
    preview_quality: PreviewQuality,
    recursive: bool,
    startup_paths: Vec<PathBuf>,
    startup_preset: Option<PathBuf>,
    library: library::LibraryUi,
    document: document::Document,
    branch_picker: Entity<PickerState>,
    loader_category: Entity<PickerState>,
    loader_picker: Entity<PickerState>,
    loader: Option<OperationEditor>,
    operations: Vec<OperationEditor>,
    action_category: Entity<PickerState>,
    action_picker: Entity<PickerState>,
    format: OutputFormat,
    format_category: Entity<PickerState>,
    format_picker: Entity<PickerState>,
    output_forms: BTreeMap<OutputFormat, FormEditor>,
    backend_picker: Entity<PickerState>,
    metadata_picker: Entity<PickerState>,
    pixel_metadata: MetadataPolicy,
    color_picker: Entity<PickerState>,
    pixel_color: ColorPolicy,
    collision_picker: Entity<PickerState>,
    beside_sources: bool,
    output: Entity<InputState>,
    naming: Entity<InputState>,
    workers: Entity<InputState>,
    memory: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    workflow_name: String,
    source_id: String,
    export_id: String,
    backend: BackendPreference,
    collision: CollisionPolicy,
    cancel: Option<CancellationToken>,
    cancel_requested: bool,
    queue: Vec<QueueRow>,
    queue_index: BTreeMap<usize, usize>,
    selected_job: Option<usize>,
    report: Option<BatchReport>,
    reports: Vec<BatchReport>,
    report_index: usize,
    show_report: bool,
    retry_active: bool,
    completed: usize,
    status: String,
    error: Option<String>,
    log: VecDeque<String>,
    plan_current: bool,
}

impl Drop for Desktop {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }
}

impl Desktop {
    fn new(options: Startup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let beside_sources = options.output.is_none();
        let output_dir = options.output.unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(native_path)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("Pictures").join("imag2"))
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_default().join("output"))
        });
        let input_filter_picker = picker(
            InputFilter::ALL
                .into_iter()
                .map(|filter| PickerItem::new(filter.key(), filter.label()))
                .collect(),
            InputFilter::All.key(),
            false,
            window,
            cx,
        );
        let loader_category = picker(vips_ui::categories("load"), vips_ui::ALL, true, window, cx);
        let loader_picker = picker(
            vips_ui::loaders(vips_ui::ALL),
            vips_ui::AUTO,
            true,
            window,
            cx,
        );
        let action_category = picker(
            vips_ui::categories("action"),
            vips_ui::ALL,
            true,
            window,
            cx,
        );
        let action_picker = picker(vips_ui::actions(vips_ui::ALL), "resize", true, window, cx);
        let format_category = picker(vips_ui::categories("save"), vips_ui::ALL, true, window, cx);
        let format_picker = picker(
            vips_ui::formats(vips_ui::ALL),
            OutputFormat::Jpeg.key(),
            true,
            window,
            cx,
        );
        let output_forms = OutputFormat::ALL
            .into_iter()
            .map(|format| {
                (
                    format,
                    FormEditor::new(format.fields(), format.default_values(), window, cx),
                )
            })
            .collect();
        let backend_picker = picker(
            vec![
                PickerItem::new("auto", "自动选择"),
                PickerItem::new("vips", "libvips"),
                PickerItem::new("nvidia", "NVIDIA · AVIF / HEIC 编解码"),
                PickerItem::new("intel", "Intel oneVPL · AVIF / HEIC / JPEG 编解码"),
            ],
            "auto",
            false,
            window,
            cx,
        );
        let metadata_picker = picker(
            output_metadata_options(OutputFormat::Jpeg),
            metadata_key(MetadataPolicy::Strip),
            false,
            window,
            cx,
        );
        let color_picker = picker(
            COLOR_OPTIONS
                .into_iter()
                .map(|(_, value, title)| PickerItem::new(value, title))
                .collect(),
            color_key(ColorPolicy::Unmanaged),
            false,
            window,
            cx,
        );
        let collision_picker = picker(
            vec![
                PickerItem::new("number", "自动编号"),
                PickerItem::new("skip", "跳过已有文件"),
                PickerItem::new("error", "报错并停止规划"),
            ],
            "number",
            false,
            window,
            cx,
        );
        let output = text_input(
            &output_dir.to_string_lossy(),
            "选择或输入输出目录",
            window,
            cx,
        );
        let naming = text_input("{stem}_{branch}.{ext}", "文件命名模板", window, cx);
        // Restored from imag2-settings.json beside the executable; defaults on first run.
        let saved = options.settings.settings.clone();
        let workers = text_input(&saved.file_workers.to_string(), "1–64", window, cx);
        let memory = text_input(&saved.memory_budget_mb.to_string(), "MiB", window, cx);
        let max_pixels = text_input(&saved.max_pixels.to_string(), "Pixels", window, cx);
        let max_input = text_input(&saved.max_input_mb.to_string(), "MiB", window, cx);
        let max_files = text_input(&saved.max_files.to_string(), "Files", window, cx);
        let deps_proxy = text_input(
            &saved.deps_proxy,
            "留空跟随环境变量，off 直连，或 http://127.0.0.1:7890",
            window,
            cx,
        );
        let backend_threads = options.adapters.backend_threads;
        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &loader_category,
            window,
            |this, _, event: &PickerEvent, window, cx| {
                if let PickerEvent::Confirm(Some(category)) = event {
                    vips_ui::filter_picker(
                        &this.loader_picker,
                        vips_ui::loaders(category),
                        this.loader_key(),
                        window,
                        cx,
                    );
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &loader_picker,
            window,
            |this, _, event: &PickerEvent, window, cx| {
                if let PickerEvent::Confirm(Some(key)) = event {
                    this.choose_loader(key, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe(
            &input_filter_picker,
            |this, _, event: &PickerEvent, cx| {
                if let PickerEvent::Confirm(Some(value)) = event
                    && let Some(filter) = InputFilter::from_key(value)
                    && this.input_filter != filter
                {
                    this.input_filter = filter;
                    this.thumbnail_indices.clear();
                    this.input_scroll
                        .scroll_to_item_strict(0, ScrollStrategy::Top);
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &action_category,
            window,
            |this, _, event: &PickerEvent, window, cx| {
                if let PickerEvent::Confirm(Some(value)) = event {
                    let items = vips_ui::actions(value);
                    let active = selected(&this.action_picker, cx);
                    let next = items
                        .iter()
                        .find(|item| item.value == active)
                        .or_else(|| items.first())
                        .map(|item| item.value.clone())
                        .unwrap_or_default();
                    vips_ui::filter_picker(&this.action_picker, items, &next, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe(&action_picker, |_, _, _: &PickerEvent, cx| cx.notify()));
        subscriptions.push(cx.subscribe_in(
            &format_category,
            window,
            |this, _, event: &PickerEvent, window, cx| {
                if let PickerEvent::Confirm(Some(category)) = event {
                    vips_ui::filter_picker(
                        &this.format_picker,
                        vips_ui::formats(category),
                        this.format.key(),
                        window,
                        cx,
                    );
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &format_picker,
            window,
            |this, _, event: &PickerEvent, window, cx| {
                if let PickerEvent::Confirm(Some(value)) = event
                    && let Some(format) = vips_ui::output(value)
                {
                    this.choose_format(format, window, cx);
                }
            },
        ));
        subscriptions.push(
            cx.subscribe(&backend_picker, |this, _, event: &PickerEvent, cx| {
                if let PickerEvent::Confirm(Some(value)) = event {
                    this.backend = match value.as_str() {
                        "vips" => BackendPreference::Vips,
                        "nvidia" => BackendPreference::Nvidia,
                        "intel" => BackendPreference::Intel,
                        _ => BackendPreference::Auto,
                    };
                    this.edited(cx);
                }
            }),
        );
        subscriptions.push(
            cx.subscribe(&metadata_picker, |this, _, event: &PickerEvent, cx| {
                if let PickerEvent::Confirm(Some(value)) = event
                    && !this.format.reconstruction()
                {
                    match metadata_policy(value) {
                        Ok(policy) => {
                            this.pixel_metadata = policy;
                            this.edited(cx);
                        }
                        Err(error) => this.fail(error, cx),
                    }
                }
            }),
        );
        subscriptions.push(
            cx.subscribe(&color_picker, |this, _, event: &PickerEvent, cx| {
                if let PickerEvent::Confirm(Some(value)) = event
                    && !this.format.reconstruction()
                {
                    match color_policy(value) {
                        Ok(policy) => {
                            this.pixel_color = policy;
                            this.edited(cx);
                        }
                        Err(error) => this.fail(error, cx),
                    }
                }
            }),
        );
        subscriptions.push(
            cx.subscribe(&collision_picker, |this, _, event: &PickerEvent, cx| {
                if let PickerEvent::Confirm(Some(value)) = event {
                    this.collision = match value.as_str() {
                        "skip" => CollisionPolicy::Skip,
                        "error" => CollisionPolicy::Error,
                        _ => CollisionPolicy::Number,
                    };
                    this.edited(cx);
                }
            }),
        );
        // Keep the caret stable during editing and normalize pasted paths on commit.
        subscriptions.push(cx.subscribe_in(
            &output,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.edited(cx),
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let value = input.read(cx).value();
                    let path = native_path(value.as_str());
                    if path.as_os_str() != value.as_str() {
                        set_input(input, path.display().to_string(), window, cx);
                    }
                }
                _ => {}
            },
        ));
        subscriptions.push(cx.subscribe(&naming, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.edited(cx);
            }
        }));
        // Resource limits and download options are remembered as they are edited.
        for input in [
            &workers,
            &memory,
            &max_pixels,
            &max_input,
            &max_files,
            &deps_proxy,
        ] {
            subscriptions.push(cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.edited(cx);
                    this.persist_settings(cx);
                }
            }));
        }
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let fatal = event_tx.clone();
        let thread_result = std::thread::Builder::new()
            .name("imag2-service".into())
            .spawn(move || {
                if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    worker(options.adapters, command_rx, event_tx)
                })) {
                    let detail = payload
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_else(|| "unknown panic".into());
                    let _ = fatal.send(WorkerEvent::Fatal(format!("后台服务异常退出：{detail}")));
                }
            });
        let library = library::LibraryUi::new(window, cx);
        let branch_picker = picker(
            vec![PickerItem::new("output", "output")],
            "output",
            false,
            window,
            cx,
        );
        subscriptions.push(cx.subscribe_in(
            &branch_picker,
            window,
            |this, _, event: &PickerEvent, window, cx| {
                if let PickerEvent::Confirm(Some(branch)) = event {
                    this.switch_document_branch(branch.clone(), window, cx);
                }
            },
        ));
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, cx| this.should_close(cx))
                .unwrap_or(true)
        });
        let settings_path = options.settings.path;
        let settings_notice = options.settings.notice.unwrap_or_default();
        let mut view = Self {
            commands: command_tx,
            events: event_rx,
            phase: Phase::Starting,
            tab: Tab::default(),
            backend_threads,
            max_pixels,
            max_input,
            max_files,
            dialog_pending: false,
            service_ready: false,
            components: Vec::new(),
            dependencies: None,
            deps_busy: false,
            deps_silent: false,
            deps_proxy,
            deps_offline: saved.deps_offline,
            saved_settings: saved,
            settings_path,
            settings_notice: settings_notice.clone(),
            inputs: Vec::new(),
            selected_input: None,
            input_filter: InputFilter::default(),
            input_filter_picker,
            input_scroll: UniformListScrollHandle::new(),
            thumbnail_indices: Vec::new(),
            previews: None,
            preview_due: Instant::now(),
            preview_problem: None,
            preview_quality: PreviewQuality::Interactive,
            recursive: !options.no_recursive,
            startup_paths: options.paths,
            startup_preset: options.preset,
            library,
            document: document::Document::default(),
            branch_picker,
            loader_category,
            loader_picker,
            loader: None,
            operations: Vec::new(),
            action_category,
            action_picker,
            format: OutputFormat::Jpeg,
            format_category,
            format_picker,
            output_forms,
            backend_picker,
            metadata_picker,
            pixel_metadata: MetadataPolicy::Strip,
            color_picker,
            pixel_color: ColorPolicy::Unmanaged,
            collision_picker,
            beside_sources,
            output,
            naming,
            workers,
            memory,
            _subscriptions: subscriptions,
            workflow_name: "Desktop workflow".into(),
            source_id: "input".into(),
            export_id: "output".into(),
            backend: BackendPreference::Auto,
            collision: CollisionPolicy::Number,
            cancel: None,
            cancel_requested: false,
            queue: Vec::new(),
            queue_index: BTreeMap::new(),
            selected_job: None,
            report: None,
            reports: Vec::new(),
            report_index: 0,
            show_report: false,
            retry_active: false,
            completed: 0,
            status: if settings_notice.is_empty() {
                "正在后台探测原生库与编码能力…".into()
            } else {
                format!("{settings_notice} 正在后台探测原生库与编码能力…")
            },
            error: None,
            log: VecDeque::new(),
            plan_current: false,
        };
        view.document.baseline = view
            .workflow(cx)
            .ok()
            .and_then(|workflow| document::workflow_baseline(&workflow));
        if let Err(error) = thread_result {
            view.phase = Phase::Failed;
            view.error = Some(format!("无法启动后台线程：{error}"));
        }
        let handle = window.window_handle();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    if handle
                        .update(&mut cx, |_, window, cx| {
                            this.update(cx, |this, cx| this.drain_events(window, cx))
                                .ok();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        })
        .detach();
        view
    }

    fn idle(&self) -> bool {
        self.service_ready
            && !self.deps_busy
            && self.phase == Phase::Idle
            && !self.dialog_pending
            && !self.library.busy()
            && self.document.pending.is_none()
    }
    fn can_process(&self, cx: &gpui_kit::App) -> bool {
        self.idle() && self.request(cx).is_ok()
    }
    fn configuration_error(&self, cx: &gpui_kit::App) -> Option<String> {
        self.workflow(cx).err()
    }
    fn naming_preview(&self, cx: &gpui_kit::App) -> std::result::Result<String, String> {
        let stem = self
            .inputs
            .first()
            .and_then(|path| path.file_stem())
            .and_then(|stem| stem.to_str())
            .unwrap_or("示例图片");
        imag2_engine::render_name(
            self.naming.read(cx).value().as_ref(),
            stem,
            &self.export_id,
            1,
            self.format.extension(),
        )
        .map_err(|error| format!("命名模板：{error}"))
    }
    fn edited(&mut self, cx: &mut Context<Self>) {
        self.plan_current = false;
        self.invalidate_previews(true);
        cx.notify();
    }
    /// Snapshot the Settings tab into `imag2-settings.json` beside the
    /// executable. Intermediate edits that do not parse yet (an empty field
    /// while retyping) leave the last valid file untouched.
    fn persist_settings(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.settings_path.clone() else {
            return;
        };
        let parsed = (
            parse_number(&self.workers, "文件并发", 1, 64, cx),
            parse_number(&self.memory, "内存预算 (MiB)", 1, 1_048_576, cx),
            parse_number(&self.max_pixels, "像素上限", 1, u64::MAX, cx),
            parse_number(
                &self.max_input,
                "输入文件上限 (MiB)",
                1,
                u64::MAX / 1_048_576,
                cx,
            ),
            parse_number(
                &self.max_files,
                "输入文件数量上限",
                1,
                usize::MAX as u64,
                cx,
            ),
        );
        let (
            Ok(file_workers),
            Ok(memory_budget_mb),
            Ok(max_pixels),
            Ok(max_input_mb),
            Ok(max_files),
        ) = parsed
        else {
            return;
        };
        let next = settings::SavedSettings {
            file_workers: file_workers as usize,
            backend_threads: self.backend_threads,
            memory_budget_mb,
            max_pixels,
            max_input_mb,
            max_files: max_files as usize,
            deps_proxy: self.deps_proxy.read(cx).value().trim().to_string(),
            deps_offline: self.deps_offline,
        };
        if next == self.saved_settings {
            return;
        }
        if let Err(error) = next.scheduler().validate() {
            self.settings_notice = format!("设置未保存：{error}");
            cx.notify();
            return;
        }
        match settings::save_to(&path, &next) {
            Ok(()) => {
                self.saved_settings = next;
                self.settings_notice = format!("设置已保存到 {}", path.display());
            }
            Err(error) => {
                self.settings_notice = format!("设置未保存：{error}");
            }
        }
        cx.notify();
    }
    fn invalidate_previews(&mut self, thumbnails: bool) {
        if let Some(previews) = &mut self.previews {
            previews.invalidate(thumbnails);
            self.preview_problem = None;
        }
        let delay = if self.preview_quality == PreviewQuality::Interactive {
            100
        } else {
            200
        };
        self.preview_due = Instant::now() + Duration::from_millis(delay);
    }
    fn set_preview_quality(&mut self, quality: PreviewQuality, cx: &mut Context<Self>) {
        if self.preview_quality != quality {
            self.preview_quality = quality;
            self.invalidate_previews(false);
            self.preview_due = Instant::now();
            cx.notify();
        }
    }
    fn select_input(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.selected_input != Some(index) && index < self.inputs.len() {
            self.selected_input = Some(index);
            self.invalidate_previews(false);
            self.preview_due = Instant::now();
            cx.notify();
        }
    }
    fn input_list_view(&self) -> InputListView {
        InputListView::new(
            self.inputs.iter().map(|path| {
                InputPreviewState::from_outcome(
                    self.previews
                        .as_ref()
                        .and_then(|previews| previews.thumbnail(path)),
                )
            }),
            self.input_filter,
        )
    }
    fn managed_thumbnails(&self) -> bool {
        ["vips", "metadata-color"].into_iter().all(|id| {
            self.components
                .iter()
                .any(|component| component.id == id && component.available)
        })
    }
    fn poll_previews(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(previews) = &mut self.previews else {
            return false;
        };
        let mut changed = previews.poll(window, cx);
        if self.phase != Phase::Idle || self.dialog_pending {
            return changed;
        }
        if !matches!(self.tab, Tab::Input | Tab::Actions | Tab::Output) {
            previews.visible(&[]);
            return changed;
        }
        if Instant::now() < self.preview_due {
            return changed;
        }
        let visible = if self.tab == Tab::Input {
            self.thumbnail_indices
                .iter()
                .filter_map(|&index| self.inputs.get(index))
                .cloned()
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let scheduler = self.scheduler(cx);
        let selected_source = self
            .selected_input
            .and_then(|index| self.inputs.get(index))
            .and_then(|path| {
                selected_preview_quality(self.tab, self.format, path, self.preview_quality)
                    .map(|quality| (path, quality))
            });
        let request = selected_source.map(|(source, quality)| {
            let embedded = show_dng_source(self.tab, self.format, source);
            let (workflow, branch) = if embedded {
                preview::dng_source_workflow()
            } else {
                (self.workflow(cx)?, self.export_id.clone())
            };
            Ok::<_, String>((
                quality,
                PreviewRequest {
                    source: source.clone(),
                    workflow,
                    branch,
                    maximum_edge: if embedded {
                        preview::DNG_SELECTED_EDGE
                    } else {
                        SELECTED_EDGE
                    },
                    scheduler: scheduler.clone()?,
                },
            ))
        });
        let problem = request
            .as_ref()
            .and_then(|request| request.as_ref().err())
            .cloned();
        if self.preview_problem != problem {
            self.preview_problem = problem;
            changed = true;
        }
        let managed = self.managed_thumbnails();
        let previews = self.previews.as_mut().expect("preview controller exists");
        previews.visible(&visible);
        if let Some(Ok((quality, request))) = request {
            previews.request(PreviewKind::Selected, quality, request);
        }
        if let Ok(scheduler) = scheduler {
            for source in visible {
                let (workflow, branch) = if dng_source(&source) {
                    preview::dng_source_workflow()
                } else {
                    let convert = managed && !imag2_app::vips::needs_native_loader(&source);
                    (thumbnail_workflow(convert), "thumbnail".into())
                };
                previews.request(
                    PreviewKind::Thumbnail,
                    PreviewQuality::Interactive,
                    PreviewRequest {
                        source,
                        workflow,
                        branch,
                        maximum_edge: THUMBNAIL_EDGE,
                        scheduler: scheduler.clone(),
                    },
                );
            }
        }
        changed | previews.dispatch()
    }
    fn log(&mut self, text: impl Into<String>) {
        if self.log.len() == MAX_LOG {
            self.log.pop_front();
        }
        self.log.push_back(text.into());
    }
    fn fail(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.log(format!("错误 · {message}"));
        self.error = Some(message);
        cx.notify();
    }
    fn navigate(&mut self, tab: Tab, cx: &mut Context<Self>) {
        // Source and workflow views can both have Interactive quality.
        if self
            .selected_input
            .and_then(|i| self.inputs.get(i))
            .is_some_and(|path| {
                show_dng_source(self.tab, self.format, path)
                    != show_dng_source(tab, self.format, path)
            })
        {
            self.invalidate_previews(false);
        }
        self.tab = tab;
        if matches!(tab, Tab::About | Tab::Settings) && self.dependencies.is_none() && self.idle() {
            // About announces the check; Settings refreshes quietly so opening
            // the tab never replaces the current status line.
            self.request_dependencies(false, tab == Tab::About, cx);
        }
        cx.notify();
    }
    fn cancel_batch(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Running
            && !self.cancel_requested
            && let Some(cancel) = &self.cancel
        {
            cancel.cancel();
            self.cancel_requested = true;
            self.status = "已请求取消，正在等待在途任务安全结束…".into();
            self.navigate(Tab::Status, cx);
        }
    }
    fn submit(&mut self, command: Command, phase: Phase, cx: &mut Context<Self>) {
        if let Some(previews) = &mut self.previews {
            previews.pause();
        }
        if let Err(error) = self.commands.send(command) {
            self.service_ready = false;
            self.phase = Phase::Failed;
            self.fail(format!("后台服务已断开：{error}"), cx);
            return;
        }
        self.phase = phase;
        let next = self.tab.after_submit(phase);
        if next != self.tab
            && self
                .selected_input
                .and_then(|i| self.inputs.get(i))
                .is_some_and(|path| dng_source(path))
        {
            self.invalidate_previews(false);
        }
        self.tab = next;
        cx.notify();
    }
    fn request_dependencies(&mut self, install: bool, announce: bool, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        let proxy = self.deps_proxy.read(cx).value();
        let options = InstallOptions {
            proxy: (!proxy.trim().is_empty()).then(|| proxy.trim().to_owned()),
            offline: self.deps_offline,
            with_ffmpeg: false,
        };
        self.deps_busy = true;
        self.deps_silent = !announce && !install;
        self.dependencies = None;
        if let Err(error) = self
            .commands
            .send(Command::Dependencies { install, options })
        {
            self.deps_busy = false;
            self.deps_silent = false;
            self.fail(format!("后台服务已断开：{error}"), cx);
            return;
        }
        if announce || install {
            self.status = if install && self.deps_offline {
                "正在检查本地归档并离线安装…"
            } else if install {
                "正在下载并校验运行库（完成后需重启应用）…"
            } else {
                "正在检测运行库…"
            }
            .into();
        }
        cx.notify();
    }
    fn import(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let max_files =
            match parse_number(&self.max_files, "导入文件上限", 1, usize::MAX as u64, cx) {
                Ok(value) => value as usize,
                Err(error) => {
                    self.fail(error, cx);
                    return;
                }
            };
        self.error = None;
        self.status = "正在扫描与去重输入文件…".into();
        self.submit(
            import_command(paths, self.recursive, max_files),
            Phase::Importing,
            cx,
        );
    }
    fn startup_import(&mut self, cx: &mut Context<Self>) {
        let paths = std::mem::take(&mut self.startup_paths);
        if !paths.is_empty() {
            self.import(paths, cx);
        }
    }

    fn drain_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        for _ in 0..256 {
            let event = match self.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.phase != Phase::Failed {
                        self.service_ready = false;
                        self.phase = Phase::Failed;
                        self.error = Some("后台线程已退出；请重新打开应用。".into());
                        changed = true;
                    }
                    break;
                }
            };
            changed = true;
            match event {
                WorkerEvent::Ready {
                    components,
                    preview_app,
                } => {
                    self.components = components;
                    match PreviewController::new(preview_app) {
                        Ok((previews, notifications)) => {
                            self.previews = Some(previews);
                            let handle = window.window_handle();
                            cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                                let mut cx = cx.clone();
                                async move {
                                    while notifications.recv().await.is_ok() {
                                        if handle
                                            .update(&mut cx, |_, window, cx| {
                                                this.update(cx, |this, cx| {
                                                    if this.poll_previews(window, cx) {
                                                        cx.notify();
                                                    }
                                                })
                                                .ok();
                                            })
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                            })
                            .detach();
                        }
                        Err(error) => self.preview_problem = Some(error),
                    }
                    self.service_ready = true;
                    self.phase = Phase::Idle;
                    self.status = "添加输入文件，配置操作与输出，然后预检或开始。".into();
                    if let Some(path) = self.startup_preset.take() {
                        self.submit(Command::Load(path), Phase::Loading, cx);
                    } else {
                        self.submit(Command::LoadDraft, Phase::Loading, cx);
                    }
                }
                WorkerEvent::Imported(result) => {
                    self.phase = Phase::Idle;
                    match result {
                        Ok(report) => {
                            let previous = self.inputs.len();
                            (self.inputs, self.selected_input) = merge_input_paths(
                                std::mem::take(&mut self.inputs),
                                self.selected_input,
                                report.files,
                            );
                            self.thumbnail_indices.clear();
                            self.status = format!(
                                "导入 {} 个新文件 · 共 {} 个 · 跳过 {} 项",
                                self.inputs.len().saturating_sub(previous),
                                self.inputs.len(),
                                report.skipped.len()
                            );
                            self.log(self.status.clone());
                            for reason in report.skipped.iter().take(20) {
                                self.log(format!("导入跳过 · {reason}"));
                            }
                            if report.skipped.len() > 20 {
                                self.log(format!(
                                    "另有 {} 项导入跳过。",
                                    report.skipped.len() - 20
                                ));
                            }
                            self.plan_current = false;
                            self.invalidate_previews(false);
                        }
                        Err(error) => self.fail(format!("导入失败：{error}"), cx),
                    }
                }
                WorkerEvent::Planned(result) => {
                    if self.phase == Phase::Planning {
                        self.phase = Phase::Idle;
                    }
                    match result {
                        Ok(plan) => {
                            self.queue = plan.rows;
                            self.queue_index = self
                                .queue
                                .iter()
                                .enumerate()
                                .map(|(index, row)| (row.id, index))
                                .collect();
                            self.selected_job = if self.queue.is_empty() { None } else { Some(0) };
                            self.completed =
                                self.queue.iter().filter(|row| terminal(&row.state)).count();
                            let failed = self
                                .queue
                                .iter()
                                .filter(|row| row.state == JobState::Failed)
                                .count();
                            let skipped = self
                                .queue
                                .iter()
                                .filter(|row| row.state == JobState::Skipped)
                                .count();
                            self.status = format!(
                                "预检完成 · 可执行 {} / 拒绝 {} / 跳过 {} · {} 并发 · {} MiB",
                                self.queue.len().saturating_sub(failed + skipped),
                                failed,
                                skipped,
                                plan.workers,
                                plan.memory_budget_mb
                            );
                            if failed > 0 {
                                self.error = Some(format!(
                                    "预检拒绝 {failed} 个任务；选择队列行查看原因。开始后只执行可用任务。"
                                ));
                            }
                            self.log(self.status.clone());
                            self.plan_current = true;
                        }
                        Err(error) => {
                            self.plan_current = false;
                            self.fail(format!("预检失败：{error}"), cx);
                        }
                    }
                }
                WorkerEvent::RetryPlanned(plan) => {
                    for row in plan.rows {
                        if let Some(&index) = self.queue_index.get(&row.id) {
                            self.queue[index] = row;
                        }
                    }
                    self.completed = self.queue.iter().filter(|row| terminal(&row.state)).count();
                    self.status = "单项重试已重新预检，正在执行原任务。".into();
                }
                WorkerEvent::Progress(event) => self.progress(event),
                WorkerEvent::Finished(report) => {
                    self.phase = Phase::Idle;
                    self.cancel = None;
                    self.cancel_requested = false;
                    for job in &report.jobs {
                        if let Some(&index) = self.queue_index.get(&job.job_id) {
                            let row = &mut self.queue[index];
                            row.state = job.state;
                            row.backend = job.backend.clone().unwrap_or_else(|| "—".into());
                            if let Some(error) = &job.error {
                                row.detail = format!("{}: {}", error.code, error.message);
                            } else if let Some(verification) = &job.verification {
                                row.detail = format!("验证：{}", verification.method);
                            }
                        }
                    }
                    let summary = &report.summary;
                    self.completed = self.queue.iter().filter(|row| terminal(&row.state)).count();
                    self.status = format!(
                        "{}结束 · 本次成功 {} / 失败 {} / 跳过 {} / 取消 {} · {:.2} 秒 · 峰值 {:.1} MiB",
                        if self.retry_active {
                            "单项重试"
                        } else {
                            "批次"
                        },
                        summary.succeeded,
                        summary.failed,
                        summary.skipped,
                        summary.cancelled,
                        report.elapsed_ms as f64 / 1000.,
                        report.peak_memory_bytes as f64 / 1_048_576.
                    );
                    self.error = (summary.failed > 0).then(|| {
                        format!(
                            "{} 个任务失败。选择任务查看错误或重试；可保存本次 JSON 报告。",
                            summary.failed
                        )
                    });
                    self.log(self.status.clone());
                    self.reports.push(report.clone());
                    self.report_index = self.reports.len() - 1;
                    self.report = Some(report);
                    self.retry_active = false;
                }
                WorkerEvent::Loaded(result) => {
                    self.phase = Phase::Idle;
                    match result {
                        Ok(file) => self.loaded_document(file, window, cx),
                        Err(error) => self.fail(format!("打开工作流失败：{error}"), cx),
                    }
                    self.startup_import(cx);
                }
                WorkerEvent::DraftLoaded(result) => {
                    self.phase = Phase::Idle;
                    match result {
                        Ok(Some(file)) => self.loaded_draft(file, window, cx),
                        Ok(None) => {}
                        Err(error) => self.fail(format!("未能读取工作流草稿：{error}"), cx),
                    }
                    self.startup_import(cx);
                }
                WorkerEvent::DraftSaved(result) => {
                    self.phase = Phase::Idle;
                    self.saved_draft(result, window, cx);
                }
                WorkerEvent::DocumentSaved(result) => {
                    self.phase = Phase::Idle;
                    match result {
                        Ok(file) => self.saved_document(file, window, cx),
                        Err(error) => self.fail(format!("保存工作流失败：{error}"), cx),
                    }
                }
                WorkerEvent::Recent(paths, diagnostic) => {
                    self.document.recent = paths;
                    if let Some(diagnostic) = diagnostic {
                        self.log(diagnostic);
                    }
                }
                WorkerEvent::Saved(result) => {
                    self.phase = Phase::Idle;
                    match result {
                        Ok(path) => {
                            self.status = format!("已保存：{}", path.display());
                            self.log(self.status.clone());
                        }
                        Err(error) => {
                            self.fail(format!("保存失败（不会覆盖现有文件）：{error}"), cx)
                        }
                    }
                }
                WorkerEvent::Failed(error) => {
                    self.phase = Phase::Idle;
                    self.cancel = None;
                    self.cancel_requested = false;
                    self.retry_active = false;
                    self.fail(format!("批次未执行：{error}"), cx);
                }
                WorkerEvent::DependencyProgress(line) => self.status = line,
                WorkerEvent::Dependencies(report, install) => {
                    self.deps_busy = false;
                    let silent = std::mem::take(&mut self.deps_silent);
                    let missing = !report.ok();
                    if !silent {
                        self.status = if report.message.is_some() {
                            "依赖处理有提示，请查看“关于”页的详细结果。".into()
                        } else if missing {
                            "运行库不完整：可在“关于”页下载缺失运行库，或解压完整测试包。".into()
                        } else if install {
                            "运行库已就绪。如有新安装的组件，请重启应用。".into()
                        } else {
                            "运行库检测完成。".into()
                        };
                    }
                    self.dependencies = Some(report);
                }
                WorkerEvent::Fatal(error) => {
                    self.deps_busy = false;
                    self.deps_silent = false;
                    self.phase = Phase::Failed;
                    self.service_ready = false;
                    self.cancel = None;
                    self.fail(error, cx);
                }
            }
        }
        changed |= self.poll_library(window, cx);
        changed |= self.poll_previews(window, cx);
        if changed {
            cx.notify();
        }
    }

    fn progress(&mut self, event: BatchEvent) {
        match event {
            BatchEvent::BatchStarted {
                jobs,
                workers,
                memory_budget_bytes,
            } => {
                self.status = format!(
                    "处理中 · {jobs} 个任务 · {workers} 个并发 · {} MiB",
                    memory_budget_bytes / 1_048_576
                );
                self.log(self.status.clone());
            }
            BatchEvent::JobStateChanged {
                job_id,
                source,
                output,
                branch,
                state,
                backend,
                error,
            } => {
                if let Some(&index) = self.queue_index.get(&job_id) {
                    let row = &mut self.queue[index];
                    if !terminal(&row.state) && terminal(&state) {
                        self.completed += 1;
                    }
                    row.state = state;
                    if let Some(backend) = backend {
                        row.backend = backend;
                    }
                    if let Some(error) = &error {
                        row.detail = format!("{}: {}", error.code, error.message);
                    }
                } else {
                    let index = self.queue.len();
                    self.queue_index.insert(job_id, index);
                    self.queue.push(QueueRow {
                        id: job_id,
                        source,
                        output,
                        branch,
                        state,
                        backend: backend.unwrap_or_else(|| "—".into()),
                        detail: error
                            .as_ref()
                            .map(|e| format!("{}: {}", e.code, e.message))
                            .unwrap_or_default(),
                    });
                    if terminal(&state) {
                        self.completed += 1;
                    }
                }
                if let Some(error) = error {
                    self.log(format!("任务 {job_id} · {}: {}", error.code, error.message));
                }
            }
            BatchEvent::BatchFinished { .. } => { /* The full report is the completion authority. */
            }
        }
    }

    fn workflow(&self, cx: &gpui_kit::App) -> std::result::Result<Workflow, String> {
        let edited = self.branch_workflow(cx)?;
        match &self.document.original {
            Some(original) => document_graph::merge_branch(original, &self.export_id, &edited),
            None => Ok(edited),
        }
    }
    fn output_encoder(&self, cx: &gpui_kit::App) -> std::result::Result<EncoderConfig, String> {
        let encoder = self
            .format
            .read(&self.output_forms[&self.format].values(cx))?;
        validate_quantization(&encoder, self.backend, nvidia_uses_ffmpeg())?;
        Ok(encoder)
    }
    fn branch_workflow(&self, cx: &gpui_kit::App) -> std::result::Result<Workflow, String> {
        if self.format.reconstruction() && self.loader.is_some() {
            return Err("请在「输入」页将解码器改为自动识别，或切换到像素编码格式。".into());
        }
        if self.format.reconstruction() && !self.operations.is_empty() {
            return Err(format!(
                "{} 禁止像素操作。请在「动作」页清空操作，或切换到像素编码格式。",
                self.format.label()
            ));
        }
        let (metadata, color) = output_policies(self.format, self.pixel_metadata, self.pixel_color);
        if self.uses_vips() {
            vips_ui::validate_policy(self.format, metadata, color, self.backend)?;
        }
        validate_output_policies(self.format, metadata)?;
        validate_hardware_output(self.format, self.backend)?;
        let encoder = self.output_encoder(cx)?;
        self.naming_preview(cx)?;
        let mut nodes = vec![Node {
            id: self.source_id.clone(),
            inputs: Vec::new(),
            kind: NodeKind::Source,
        }];
        let mut previous = self.source_id.clone();
        for (index, editor) in self.loader.iter().chain(&self.operations).enumerate() {
            let mut id = format!("action_{}", index + 1);
            while id == self.source_id || id == self.export_id {
                id.push('_');
            }
            nodes.push(Node {
                id: id.clone(),
                inputs: vec![previous],
                kind: NodeKind::Operation {
                    operation: editor.read(cx)?,
                },
            });
            previous = id;
        }
        let strict = self.format.reconstruction();
        nodes.push(Node {
            id: self.export_id.clone(),
            inputs: vec![previous],
            kind: NodeKind::Export {
                export: ExportSpec {
                    encoder,
                    metadata,
                    color,
                    backend: if strict {
                        BackendPreference::Auto
                    } else {
                        self.backend
                    },
                    naming: self.naming.read(cx).value().to_string(),
                },
            },
        });
        Ok(Workflow {
            schema_version: SCHEMA_VERSION,
            name: self.workflow_name.clone(),
            nodes,
        })
    }

    fn scheduler(&self, cx: &gpui_kit::App) -> std::result::Result<SchedulerConfig, String> {
        let scheduler = SchedulerConfig {
            file_workers: parse_number(&self.workers, "文件并发", 1, 64, cx)? as usize,
            backend_threads: self.backend_threads,
            memory_budget_mb: parse_number(&self.memory, "内存预算 (MiB)", 1, 1_048_576, cx)?,
            max_pixels: parse_number(&self.max_pixels, "像素上限", 1, u64::MAX, cx)?,
            max_input_bytes: parse_number(
                &self.max_input,
                "输入文件上限 (MiB)",
                1,
                u64::MAX / 1_048_576,
                cx,
            )? * 1_048_576,
            max_files: parse_number(
                &self.max_files,
                "输入文件数量上限",
                1,
                usize::MAX as u64,
                cx,
            )? as usize,
        };
        scheduler
            .validate()
            .map_err(|error| format!("{}: {}", error.kind(), error))?;
        Ok(scheduler)
    }

    fn request(&self, cx: &gpui_kit::App) -> std::result::Result<BatchRequest, String> {
        if self.inputs.is_empty() {
            return Err("请先添加输入文件或目录。".into());
        }
        let destination = self.output.read(cx).value();
        if !self.beside_sources && destination.trim().is_empty() {
            return Err("输出目录不能为空。".into());
        }
        Ok(BatchRequest {
            workflow: self.workflow(cx)?,
            inputs: self.inputs.clone(),
            output_dir: native_path(destination.as_str()),
            collision: self.collision,
            scheduler: self.scheduler(cx)?,
        })
    }

    fn process(&mut self, run: bool, cx: &mut Context<Self>) {
        if !self.can_process(cx) {
            return;
        }
        let request = match self.request(cx) {
            Ok(request) => request,
            Err(error) => {
                self.fail(error, cx);
                return;
            }
        };
        self.error = None;
        self.report = None;
        self.reports.clear();
        self.show_report = false;
        self.retry_active = false;
        self.queue.clear();
        self.queue_index.clear();
        self.selected_job = None;
        self.completed = 0;
        self.plan_current = false;
        if run {
            let cancel = CancellationToken::default();
            self.cancel = Some(cancel.clone());
            self.cancel_requested = false;
            self.status = "正在后台预检；通过后开始处理。".into();
            self.submit(
                Command::Run {
                    request,
                    beside_sources: self.beside_sources,
                    cancel,
                },
                Phase::Running,
                cx,
            );
        } else {
            self.status = "正在检查工作流、后端能力、内存与输出冲突…".into();
            self.submit(
                Command::Plan(request, self.beside_sources),
                Phase::Planning,
                cx,
            );
        }
    }

    fn add_operation(&mut self, kind: OperationKind, window: &mut Window, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        if self.format.reconstruction() {
            self.fail("当前格式禁止添加像素操作。请先切换为像素编码。", cx);
            return;
        }
        self.operations.push(OperationEditor::new(
            kind,
            kind.default_operation(),
            window,
            cx,
        ));
        self.error = None;
        self.edited(cx);
    }
    fn refresh_metadata_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = output_metadata_options(self.format);
        let selected = metadata_key(self.pixel_metadata).to_string();
        self.metadata_picker.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(items), window, cx);
            state.set_selected_value(&selected, window, cx);
        });
    }
    fn choose_format(&mut self, format: OutputFormat, window: &mut Window, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        self.format = format;
        self.output_forms.entry(format).or_insert_with(|| {
            FormEditor::new(format.fields(), format.default_values(), window, cx)
        });
        self.refresh_metadata_options(window, cx);
        if format.reconstruction() && !self.operations.is_empty() {
            self.fail(
                format!(
                    "{} 禁止像素操作。请先在「动作」页清空操作。",
                    format.label()
                ),
                cx,
            );
        } else {
            self.error = None;
        }
        self.edited(cx);
    }

    fn apply_workflow(
        &mut self,
        workflow: Workflow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::result::Result<(), String> {
        let branch = imag2_engine::compile_workflow(&workflow)
            .map_err(|error| error.to_string())?
            .branches[0]
            .id
            .clone();
        self.apply_document_branch(workflow, &branch, window, cx)
    }
    fn apply_document_branch(
        &mut self,
        workflow: Workflow,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::result::Result<(), String> {
        let compiled =
            imag2_engine::compile_workflow(&workflow).map_err(|error| error.to_string())?;
        for branch in &compiled.branches {
            editable_output(&branch.export)?;
            document_graph::branch_chain(&workflow, &branch.id)?;
        }
        let chain = document_graph::branch_chain(&workflow, branch)?;
        let (operations, export) = editable_chain(&chain)?;
        let format = editable_output(&export)?;
        let values = encoder_values(&export.encoder)?;
        let (loader, operations) = vips_ui::split_loader(operations)?;
        let mut editor = |operation: Operation| {
            Ok::<_, String>(OperationEditor::new(
                OperationKind::of(&operation)?,
                operation,
                window,
                cx,
            ))
        };
        let loader = loader.map(&mut editor).transpose()?;
        self.operations = operations
            .into_iter()
            .map(editor)
            .collect::<std::result::Result<_, _>>()?;
        self.loader = loader;
        self.sync_loader_picker(window, cx);
        self.format = format;
        self.source_id = workflow
            .nodes
            .iter()
            .find(|node| matches!(node.kind, NodeKind::Source))
            .expect("validated source")
            .id
            .clone();
        self.export_id = branch.to_string();
        self.branch_picker.update(cx, |state, cx| {
            state.set_items(
                SearchableVec::new(
                    compiled
                        .branches
                        .iter()
                        .map(|branch| PickerItem::new(&branch.id, branch.id.clone()))
                        .collect::<Vec<_>>(),
                ),
                window,
                cx,
            );
            state.set_selected_value(&branch.to_string(), window, cx);
        });
        self.document.original = Some(workflow.clone());
        self.workflow_name = workflow.name;
        self.backend = export.backend;
        self.output_forms
            .insert(format, FormEditor::new(format.fields(), values, window, cx));
        let category = vips_ui::output_group(format);
        self.format_category.update(cx, |state, cx| {
            state.set_selected_value(&category.to_string(), window, cx)
        });
        vips_ui::filter_picker(
            &self.format_picker,
            vips_ui::formats(category),
            format.key(),
            window,
            cx,
        );
        let backend_key = match export.backend {
            BackendPreference::Vips => "vips",
            BackendPreference::Nvidia => "nvidia",
            BackendPreference::Intel => "intel",
            _ => "auto",
        };
        self.backend_picker.update(cx, |state, cx| {
            state.set_selected_value(&backend_key.to_string(), window, cx)
        });
        if !format.reconstruction() {
            self.pixel_metadata = export.metadata;
            self.pixel_color = export.color;
            self.color_picker.update(cx, |state, cx| {
                state.set_selected_value(&color_key(export.color).to_string(), window, cx)
            });
        }
        self.refresh_metadata_options(window, cx);
        set_input(&self.naming, export.naming, window, cx);
        self.plan_current = false;
        self.invalidate_previews(true);
        Ok(())
    }

    fn pick_inputs(&mut self, directories: bool, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        self.dialog_pending = true;
        cx.notify();
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple: true,
            prompt: Some(
                if directories {
                    "添加图片目录"
                } else {
                    "添加图片文件（含 DNG、AVIF、HEIC、HEIF）"
                }
                .into(),
            ),
        });
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = prompt.await;
                let _ = this.update(&mut cx, |this, cx| {
                    this.dialog_pending = false;
                    match result {
                        Ok(Ok(Some(paths))) => this.import(paths, cx),
                        Ok(Ok(None)) => cx.notify(),
                        Ok(Err(error)) => this.fail(format!("无法选择路径：{error}"), cx),
                        Err(error) => this.fail(format!("文件对话框已断开：{error}"), cx),
                    }
                });
            }
        })
        .detach();
    }

    fn pick_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        self.dialog_pending = true;
        cx.notify();
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择输出目录".into()),
        });
        let handle = window.window_handle();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = prompt.await;
                let _ = handle.update(&mut cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.dialog_pending = false;
                        match result {
                            Ok(Ok(Some(paths))) => {
                                if let Some(path) = paths.first() {
                                    set_input(
                                        &this.output,
                                        native_path(path).display().to_string(),
                                        window,
                                        cx,
                                    );
                                    this.edited(cx);
                                }
                            }
                            Ok(Ok(None)) => cx.notify(),
                            Ok(Err(error)) => this.fail(format!("无法选择目录：{error}"), cx),
                            Err(error) => this.fail(format!("目录对话框已断开：{error}"), cx),
                        }
                    });
                });
            }
        })
        .detach();
    }

    fn load_preset(&mut self, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        self.dialog_pending = true;
        cx.notify();
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("加载 imag2 工作流 JSON".into()),
        });
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = prompt.await;
                let _ = this.update(&mut cx, |this, cx| {
                    this.dialog_pending = false;
                    match result {
                        Ok(Ok(Some(paths))) => {
                            if let Some(path) = paths.into_iter().next() {
                                this.error = None;
                                this.submit(Command::Load(path), Phase::Loading, cx);
                            }
                        }
                        Ok(Ok(None)) => cx.notify(),
                        Ok(Err(error)) => this.fail(format!("无法选择预设：{error}"), cx),
                        Err(error) => this.fail(format!("预设对话框已断开：{error}"), cx),
                    }
                });
            }
        })
        .detach();
    }

    fn save(&mut self, report: bool, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        let workflow = if report {
            None
        } else {
            match self.workflow(cx) {
                Ok(workflow) => Some(workflow),
                Err(error) => {
                    self.fail(error, cx);
                    return;
                }
            }
        };
        let report_value = if report { self.report.clone() } else { None };
        if report && report_value.is_none() {
            return;
        }
        let directory = self
            .inputs
            .first()
            .filter(|_| self.beside_sources)
            .and_then(|path| path.parent())
            .map(PathBuf::from)
            .unwrap_or_else(|| native_path(self.output.read(cx).value().as_str()));
        let suggested = if report {
            "imag2-report.json"
        } else {
            "imag2-workflow.json"
        };
        let prompt = cx.prompt_for_new_path(&directory, Some(suggested));
        self.dialog_pending = true;
        cx.notify();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = prompt.await;
                let _ = this.update(&mut cx, |this, cx| {
                    this.dialog_pending = false;
                    match result {
                        Ok(Ok(Some(path))) => {
                            this.error = None;
                            let path = native_path(path);
                            if let Some(workflow) = workflow {
                                this.submit(
                                    Command::Save {
                                        path,
                                        workflow,
                                        revision: None,
                                    },
                                    Phase::Saving,
                                    cx,
                                );
                            } else if let Some(report) = report_value {
                                this.submit(
                                    Command::SaveReport { path, report },
                                    Phase::Saving,
                                    cx,
                                );
                            }
                        }
                        Ok(Ok(None)) => cx.notify(),
                        Ok(Err(error)) => this.fail(format!("无法选择保存位置：{error}"), cx),
                        Err(error) => this.fail(format!("保存对话框已断开：{error}"), cx),
                    }
                });
            }
        })
        .detach();
    }
}

/// The editor represents one explicit chain. Reject a branching preset instead of
/// silently discarding branches, policies or parameters during a save/run.
fn editable_chain(
    workflow: &Workflow,
) -> std::result::Result<(Vec<Operation>, ExportSpec), String> {
    let exports: Vec<_> = workflow
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Export { .. }))
        .collect();
    if exports.len() != 1 {
        return Err("桌面编辑器需要一个输出分支；多分支预设请通过 CLI 使用。".into());
    }
    let mut current = exports[0];
    let export = match &current.kind {
        NodeKind::Export { export } => export.clone(),
        _ => unreachable!(),
    };
    let mut seen = BTreeSet::new();
    let mut operations = Vec::new();
    loop {
        if !seen.insert(current.id.clone()) {
            return Err("预设包含循环。".into());
        }
        match &current.kind {
            NodeKind::Source => {
                if !current.inputs.is_empty() {
                    return Err("源节点不应有输入。".into());
                }
                break;
            }
            NodeKind::Operation { operation } => operations.push(operation.clone()),
            NodeKind::Export { .. } if current.id != exports[0].id => {
                return Err("输出节点不能作为图像操作输入。".into());
            }
            NodeKind::Export { .. } => {}
        }
        if current.inputs.len() != 1 {
            return Err("每个操作与输出必须恰有一个输入。".into());
        }
        current = workflow
            .nodes
            .iter()
            .find(|node| node.id == current.inputs[0])
            .ok_or_else(|| "预设引用了缺失节点。".to_string())?;
    }
    if seen.len() != workflow.nodes.len() {
        return Err("预设含无法在此编辑器显示的分支或孤立节点。".into());
    }
    operations.reverse();
    if export.encoder.is_reconstruction() && !operations.is_empty() {
        return Err("当前输出预设禁止像素操作。".into());
    }
    Ok((operations, export))
}

fn text_input(
    value: &str,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) -> Entity<InputState> {
    cx.new(|cx| {
        let mut input = InputState::new(window, cx).placeholder(placeholder);
        input.set_value(value.to_string(), window, cx);
        input
    })
}
fn set_input(
    input: &Entity<InputState>,
    value: String,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) {
    input.update(cx, |input, cx| input.set_value(value, window, cx));
}
fn parse_number(
    input: &Entity<InputState>,
    label: &str,
    min: u64,
    max: u64,
    cx: &gpui_kit::App,
) -> std::result::Result<u64, String> {
    let value = input.read(cx).value();
    parse_unsigned(value.as_ref(), label, min, max)
}
fn parse_unsigned(
    value: &str,
    label: &str,
    min: u64,
    max: u64,
) -> std::result::Result<u64, String> {
    let number = value
        .trim()
        .parse::<u64>()
        .map_err(|_| format!("{label} 必须是 {min}–{max} 之间的整数。"))?;
    if !(min..=max).contains(&number) {
        return Err(format!("{label} 必须是 {min}–{max} 之间的整数。"));
    }
    Ok(number)
}
fn terminal(state: &JobState) -> bool {
    matches!(
        state,
        JobState::Succeeded | JobState::Failed | JobState::Skipped | JobState::Cancelled
    )
}
fn state_label(state: &JobState) -> (&'static str, u32) {
    match state {
        JobState::Planned => ("待处理", MUTED),
        JobState::Running => ("处理中", ACCENT),
        JobState::Succeeded => ("成功", GREEN),
        JobState::Failed => ("失败", RED),
        JobState::Skipped => ("跳过", AMBER),
        JobState::Cancelled => ("已取消", AMBER),
    }
}
fn operation_detail(operation: &Operation) -> String {
    match operation {
        Operation::Resize {
            width,
            height,
            fit,
            upscale,
        } => format!(
            "{width} × {height} px · {} · {}",
            match fit {
                Fit::Inside => "保持比例",
                Fit::Exact => "精确尺寸",
                Fit::Cover => "填满后裁切",
            },
            if *upscale {
                "允许放大"
            } else {
                "不放大"
            }
        ),
        Operation::Crop {
            x,
            y,
            width,
            height,
        } => format!("起点 ({x}, {y}) · {width} × {height} px"),
        Operation::Rotate { degrees } => format!("顺时针 {degrees}°"),
        Operation::Flip { axis } => if *axis == Axis::Horizontal {
            "水平镜像"
        } else {
            "垂直翻转"
        }
        .into(),
        Operation::Brightness { value } => format!("亮度 {value:+}"),
        Operation::Contrast { value } => format!("对比度 {value:+}"),
        Operation::Gamma { value } => format!("Gamma {value}"),
        Operation::Grayscale => "转换为灰度".into(),
        Operation::Blur { sigma } => format!("Sigma {sigma}"),
        Operation::Sharpen { sigma, threshold } => format!("Sigma {sigma} · 阈值 {threshold}"),
        Operation::Vips { name, args } => {
            format!("libvips · {name} · 已设置 {} 项参数", args.len())
        }
    }
}
fn note(text: impl Into<SharedString>, color: u32) -> Div {
    div().text_xs().text_color(rgb(color)).child(text.into())
}
fn label(text: &'static str) -> Div {
    div().text_xs().text_color(rgb(MUTED)).child(text)
}
fn button(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    enabled: bool,
    primary: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(if enabled && primary { ACCENT } else { BORDER }))
        .bg(rgb(if enabled && primary {
            0x25435b
        } else {
            SURFACE
        }))
        .text_sm()
        .text_color(rgb(if enabled {
            if primary { ACCENT } else { TEXT }
        } else {
            0x556477
        }))
        .when(enabled, |element| {
            element
                .cursor_pointer()
                .hover(|style| style.bg(rgb(0x304055)))
        })
        .on_click(move |event, window, cx| {
            if enabled {
                handler(event, window, cx);
            }
        })
        .child(text.into())
}
fn panel_title(
    number: &'static str,
    title: &'static str,
    subtitle: impl Into<SharedString>,
) -> Div {
    div()
        .v_flex()
        .gap_1()
        .pb_3()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .h_flex()
                .gap_2()
                .items_center()
                .child(note(number, ACCENT))
                .child(div().text_lg().child(title)),
        )
        .child(note(subtitle, MUTED))
}

impl Desktop {
    fn about_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dependency_rows = self
            .dependencies
            .iter()
            .flat_map(|report| {
                let summary = match &report.message {
                    Some(message) => format!("依赖检测：{message}"),
                    None if report.ok() => "依赖检测：必需运行库齐全。".to_owned(),
                    None => "依赖检测：缺少必需运行库。".to_owned(),
                };
                let mut rows = vec![note(
                    summary,
                    if report.ok() && report.message.is_none() {
                        GREEN
                    } else {
                        AMBER
                    },
                )];
                for item in &report.items {
                    let name = match item.name.as_str() {
                        "heif-verify" => "HEIC 读回验证（可选）",
                        _ if item.required => &item.name,
                        _ => continue,
                    };
                    rows.push(
                        div()
                            .v_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .py_2()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .child(note(
                                format!(
                                    "{name} {} · {}",
                                    item.version,
                                    if item.available {
                                        "可用"
                                    } else {
                                        "不可用"
                                    }
                                ),
                                if item.available { GREEN } else { AMBER },
                            ))
                            .child(note(item.detail.clone(), MUTED))
                            .when_some(item.path.as_ref(), |row, path| {
                                row.child(note(path.display().to_string(), MUTED))
                            }),
                    );
                }
                if let Some(directory) = &report.runtime_dir {
                    rows.push(note(
                        format!("用户运行库目录：{}", directory.display()),
                        MUTED,
                    ));
                }
                rows
            })
            .collect::<Vec<_>>();
        div().v_flex().flex_1().min_h_0().w_full().p_4().gap_3().bg(rgb(PANEL))
            .child(panel_title("06", "关于", "imag2 · 原生图片批处理工作站"))
            .child(note(format!("版本 {} · 源文件只读，输出不覆盖已有文件。", env!("CARGO_PKG_VERSION")), TEXT))
            .child(note("运行库管理 · 仅补装缺失的 libvips All 和 libjxl", ACCENT))
            .child(div().h_flex().gap_2().child(label("下载代理"))
                .child(div().flex_1().min_w_0().child(Input::new(&self.deps_proxy).disabled(!self.idle() || self.deps_offline).aria_label("下载代理").w_full()))
                .child(button("deps-offline", if self.deps_offline { "✓ 仅离线" } else { "仅离线" }, self.idle(), self.deps_offline,
                    cx.listener(|this, _, _, cx| { this.deps_offline = !this.deps_offline; this.persist_settings(cx); cx.notify(); }))))
            .child(div().h_flex().gap_2()
                .child(button(
                    "check-dependencies",
                    "检测运行库",
                    self.idle(),
                    false,
                    cx.listener(|this, _, _, cx| this.request_dependencies(false, true, cx)),
                ))
                .child(button(
                    "install-dependencies",
                    if self.deps_offline { "离线安装缺失项" } else { "下载并安装缺失项" },
                    self.idle(),
                    true,
                    cx.listener(|this, _, _, cx| this.request_dependencies(true, true, cx)),
                ))
                .when(self.deps_busy, |row| row.child(note("处理中…", AMBER))))
            .child(note("检测不联网。安装时优先使用本地归档，下载使用 HTTPS，所有归档均校验 SHA-256。安装后请重启应用。", MUTED))
            .child(div().flex_1().min_h_0().overflow_y_scrollbar().v_flex().gap_1()
                .children(dependency_rows)
                .when(self.dependencies.is_none() && !self.deps_busy, |panel| panel.child(note("请在任务结束后点击“检测运行库”。", MUTED)))
                .child(note("硬件编解码和 DNG 支持以任务预检为准。完整诊断可运行 imag2 doctor --gpu。", MUTED)))
    }

    fn input_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = self.idle();
        let selected = self.selected_input.and_then(|index| self.inputs.get(index));
        let view = self.input_list_view();
        let visible_count = view.indices.len();
        if visible_count == 0 {
            self.thumbnail_indices.clear();
        }
        let selected_hidden = self
            .selected_input
            .is_some_and(|index| view.row_index(index).is_none());
        div()
            .id("input-panel")
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if this.idle() {
                    this.import(paths.paths().to_vec(), cx);
                }
            }))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(rgb(SURFACE)))
            .v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .p_4()
            .gap_3()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(panel_title(
                "01",
                "输入",
                format!("{} 个源文件 · 源文件始终受保护", self.inputs.len()),
            ))
            .child(div().h_flex().items_stretch().gap_3().flex_1().min_h_0()
                .child(div().v_flex().gap_3().flex_1().min_w_0().min_h_0()
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(button(
                        "add-files",
                        "＋ 文件",
                        idle,
                        false,
                        cx.listener(|this, _, _, cx| this.pick_inputs(false, cx)),
                    ))
                    .child(button(
                        "add-folders",
                        "＋ 目录",
                        idle,
                        false,
                        cx.listener(|this, _, _, cx| this.pick_inputs(true, cx)),
                    )),
            )
            .child(button(
                "recursive",
                if self.recursive {
                    "☑ 包含子目录"
                } else {
                    "☐ 仅当前目录"
                },
                idle,
                false,
                cx.listener(|this, _, _, cx| {
                    this.recursive = !this.recursive;
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(label("缩略图状态"))
                    .child(select_control(
                        &self.input_filter_picker,
                        "缩略图状态筛选",
                        true,
                    ))
                    .child(note(
                        format!(
                            "显示 {visible_count} / {} 项 · {}",
                            self.inputs.len(),
                            self.input_filter.label()
                        ),
                        MUTED,
                    ))
                    .child(note(
                        "仅按当前缩略图缓存筛选；待处理含未生成或已淘汰项，导出能力以预检为准。",
                        MUTED,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(90.))
                    .w_full()
                    .when(visible_count == 0, |list| {
                        list.child(note(
                            if self.inputs.is_empty() {
                                "添加文件或目录，也可直接拖放到此处。"
                            } else {
                                "当前筛选无匹配项；切换“全部”可查看输入。"
                            },
                            MUTED,
                        ))
                    })
                    .when(visible_count > 0, |list| {
                        list.child(
                            uniform_list(
                                "input-list",
                                visible_count,
                                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                    // Keep this frame's mapping: preview results can change the filter
                                    // before the next timer tick. Never use filtered row numbers as inputs.
                                    this.thumbnail_indices = view.input_indices(range.clone());
                                    range
                                        .filter_map(|row| view.input_index(row))
                                        .map(|index| {
                                            let path = &this.inputs[index];
                                            let thumbnail = this
                                                .previews
                                                .as_ref()
                                                .and_then(|previews| previews.thumbnail(path));
                                            let image = match thumbnail {
                                                Some(Ok(preview)) => img(preview.image.clone())
                                                    .size(px(32.))
                                                    .object_fit(ObjectFit::Contain)
                                                    .into_any_element(),
                                                other => div()
                                                    .size(px(32.))
                                                    .h_flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .bg(rgb(BG))
                                                    .child(note(
                                                        if other.is_some() { "!" } else { "…" },
                                                        AMBER,
                                                    ))
                                                    .into_any_element(),
                                            };
                                            let detail = match thumbnail {
                                                Some(Ok(preview)) => format!(
                                                    "{:05} · 预览就绪 · {} × {} · {}",
                                                    index + 1,
                                                    preview.source_info.width,
                                                    preview.source_info.height,
                                                    preview.source_info.format
                                                ),
                                                Some(Err(_)) => {
                                                    format!("{:05} · 预览失败", index + 1)
                                                }
                                                None => format!(
                                                    "{:05} · 待处理 · {}",
                                                    index + 1,
                                                    path.extension()
                                                        .unwrap_or_default()
                                                        .to_string_lossy()
                                                ),
                                            };
                                            div()
                                                .id(("input-row", index))
                                                .h(px(42.))
                                                .px_2()
                                                .h_flex()
                                                .gap_2()
                                                .items_center()
                                                .rounded_md()
                                                .bg(rgb(if this.selected_input == Some(index) {
                                                    SURFACE
                                                } else {
                                                    PANEL
                                                }))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.select_input(index, cx)
                                                }))
                                                .child(div().flex_shrink_0().child(image))
                                                .child(
                                                    div()
                                                        .v_flex()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .child(
                                                            div()
                                                                .text_sm()
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .child(
                                                                    path.file_name()
                                                                        .unwrap_or_default()
                                                                        .to_string_lossy()
                                                                        .to_string(),
                                                                ),
                                                        )
                                                        .child(note(detail, MUTED)),
                                                )
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(&self.input_scroll)
                            .h_full()
                            .w_full(),
                        )
                    }),
            )
            .child(
                div()
                    .max_h(px(36.))
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(note(
                        selected
                            .map(|path| {
                                format!(
                                    "{}{}",
                                    if selected_hidden {
                                        "已选中（当前筛选隐藏）："
                                    } else {
                                        ""
                                    },
                                    path.display()
                                )
                            })
                            .unwrap_or_else(|| "也可在启动命令后传入文件或目录路径。".into()),
                        MUTED,
                    )),
            )
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(button(
                        "remove-input",
                        "移除选中",
                        idle && self.selected_input.is_some(),
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.selected_input =
                                remove_input_path(&mut this.inputs, this.selected_input);
                            this.thumbnail_indices.clear();
                            this.plan_current = false;
                            this.invalidate_previews(false);
                            cx.notify();
                        }),
                    ))
                    .child(button(
                        "clear-inputs",
                        "清空",
                        idle && !self.inputs.is_empty(),
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.inputs.clear();
                            this.selected_input = None;
                            this.thumbnail_indices.clear();
                            this.input_scroll
                                .scroll_to_item_strict(0, ScrollStrategy::Top);
                            this.edited(cx);
                        }),
                    )),
            ))
            .child(self.loader_panel(cx)))
    }

    fn preview_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected_input.and_then(|index| self.inputs.get(index));
        let panel = div()
            .id("workflow-preview")
            .v_flex()
            .w(px(350.))
            .flex_shrink_0()
            .min_h_0()
            .p_4()
            .gap_3()
            .overflow_y_scrollbar()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(BORDER));
        let embedded = selected.is_some_and(|path| show_dng_source(self.tab, self.format, path));
        if self.format.reconstruction() && !embedded {
            let message = if self.format == OutputFormat::DngCfaRestore {
                "请选择 imag2 生成的 CFA 归档 DNG，通过预检确认能否恢复。"
            } else if self.format.dng_archive() {
                "选择 DNG 输入以查看源图。请通过预检确认能否导出。"
            } else {
                "JPEG 字节重构不支持工作流预览。请通过预检确认源文件是否符合要求。"
            };
            return panel
                .child(div().text_lg().child("工作流预览"))
                .child(note(message, AMBER));
        }
        let enabled = self.idle() && selected.is_some();
        let outcome = self.previews.as_ref().and_then(PreviewController::selected);
        let problem = self
            .previews
            .as_ref()
            .and_then(|previews| previews.error.as_ref())
            .or(self.preview_problem.as_ref())
            .or_else(|| outcome.and_then(|outcome| outcome.as_ref().err()));
        let image = match (problem, outcome) {
            (Some(error), _) => div()
                .p_3()
                .child(note(error.clone(), AMBER))
                .into_any_element(),
            (_, Some(Ok(preview))) => img(preview.image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            _ => div()
                .p_3()
                .child(note(
                    if selected.is_none() {
                        "选择输入文件以预览工作流。"
                    } else if self.phase != Phase::Idle {
                        "后台任务期间暂停预览，完成后自动恢复。"
                    } else if embedded {
                        "正在生成 DNG 源图预览…"
                    } else if self.preview_quality == PreviewQuality::Interactive {
                        "正在解码并生成显示预览…"
                    } else {
                        "正在执行真实导出并校验，完成后显示精确预览…"
                    },
                    MUTED,
                ))
                .into_any_element(),
        };
        let mut details = Vec::new();
        if let Some(notice) = self.previews.as_ref().and_then(|p| p.cache_notice.as_ref()) {
            details.push(note(notice.clone(), AMBER));
        }
        if let Some(Ok(preview)) = outcome {
            let info = &preview.source_info;
            details.push(note(
                format!(
                    "源：{} × {} · {} · {} bit · {} 通道{}",
                    info.width,
                    info.height,
                    info.format,
                    info.bits_per_channel,
                    info.channels,
                    if info.has_alpha { " · Alpha" } else { "" }
                ),
                MUTED,
            ));
            details.push(note(
                format!(
                    "显示：{} × {} · {} {}",
                    preview.width, preview.height, preview.backend_id, preview.backend_version
                ),
                MUTED,
            ));
            details.push(note(
                format!(
                    "{} · {} · {} ms",
                    match preview.quality {
                        PreviewQuality::Interactive if preview.backend_id == "dng-dcrawload" =>
                            "RAW 快速显影",
                        PreviewQuality::Interactive
                            if preview.backend_id == "dng-embedded-jpeg" =>
                            "相机内嵌 JPEG",
                        PreviewQuality::Interactive if embedded => "DNG 源图",
                        PreviewQuality::Interactive => "快速显示预览（未模拟压缩）",
                        PreviewQuality::Exact => "精确预览（真实导出并通过校验）",
                    },
                    if preview.cache_hit {
                        "缓存命中"
                    } else {
                        "新生成"
                    },
                    preview.elapsed_ms
                ),
                ACCENT,
            ));
        }
        panel
            .child(div().h_flex().justify_between().items_center()
                .child(div().text_lg().child(if embedded { "DNG 源图预览" } else { "工作流预览" }))
                .child(button("refresh-preview", "刷新", enabled, false,
                    cx.listener(|this, _, _, cx| {
                        this.invalidate_previews(true);
                        if let Some(previews) = &mut this.previews {
                            previews.refresh();
                        }
                        this.preview_due = Instant::now();
                        cx.notify();
                    }))))
            .when(!embedded, |panel| panel.child(div().h_flex().gap_2()
                .child(button("preview-fast", "快速", enabled,
                    self.preview_quality == PreviewQuality::Interactive,
                    cx.listener(|this, _, _, cx| this.set_preview_quality(PreviewQuality::Interactive, cx))))
                .child(button("preview-exact", "精确导出", enabled,
                    self.preview_quality == PreviewQuality::Exact,
                    cx.listener(|this, _, _, cx| this.set_preview_quality(PreviewQuality::Exact, cx))))))
            .when(embedded, |panel| panel.child(note(match self.format {
                OutputFormat::DngCfaRestore => "这里只显示源图。即使无法预览，也可预检并尝试恢复。请查看状态页的恢复结果。",
                OutputFormat::DngCfaJxl => "这里只显示原片。请预检确认归档资格，外部软件可能无法打开归档。",
                _ => "优先显示相机 JPEG，缺少时快速显影 RAW。普通格式导出请用自动识别、移除元数据，在动作或输出页查看显影效果。",
            }, AMBER)))
            .child(note(selected.and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().to_string()).unwrap_or_else(|| "尚未选择输入".into()), TEXT))
            .child(div().h(px(280.)).flex_shrink_0().w_full().overflow_hidden().bg(rgb(BG)).child(image))
            .children(details)
            .when(!embedded, |panel| panel
            .child(note("大图按当前操作、输出格式、ICC 与元数据策略生成；不支持的组合会显示原因。", MUTED))
            .child(note(if self.managed_thumbnails() {
                "列表缩略图长边 96 像素，可能使用近似解码。请用精确导出检查细节和完整性。"
            } else {
                "列表缩略图：96 边缩放 · 直接显示 · Unmanaged；当前无 ICC 转换能力，颜色仅供参考。"
            }, MUTED))
            .child(note("显示图为 sRGB；精确导出预览使用 512 MiB 磁盘缓存，快速预览最多保留 32 MiB / 96 项。", MUTED)))
    }

    fn actions_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = self.idle();
        let pixel = idle && !self.format.reconstruction();
        let chosen = selected(&self.action_picker, cx);
        let chosen = vips_ui::action(&chosen);
        let rows = self
            .operations
            .iter()
            .enumerate()
            .map(|(index, editor)| {
                let validation = editor.read(cx);
                let invalid = validation.is_err();
                div()
                    .id(("action-card", index))
                    .v_flex()
                    .gap_3()
                    .p_3()
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(if invalid { RED } else { BORDER }))
                    .rounded_md()
                    .on_drop(cx.listener(move |this, drag: &ActionDrag, _, cx| {
                        if this.idle() && move_item(&mut this.operations, drag.index, index) {
                            this.edited(cx);
                        }
                    }))
                    .child(
                        div()
                            .h_flex()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .id(("action-handle", index))
                                    .h_flex()
                                    .gap_2()
                                    .items_center()
                                    .when(idle, |handle| {
                                        handle.cursor_grab().on_drag(
                                            ActionDrag {
                                                index,
                                                title: editor.kind.label().to_string(),
                                            },
                                            |drag, _, _, cx| {
                                                cx.stop_propagation();
                                                cx.new(|_| drag.clone())
                                            },
                                        )
                                    })
                                    .child(note("⠿", MUTED))
                                    .child(button(
                                        ("action-expand", index),
                                        format!(
                                            "{} {:02} · {}",
                                            if editor.expanded { "▾" } else { "▸" },
                                            index + 1,
                                            editor.kind.label()
                                        ),
                                        true,
                                        false,
                                        cx.listener(move |this, _, _, cx| {
                                            this.operations[index].expanded =
                                                !this.operations[index].expanded;
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(
                                div()
                                    .h_flex()
                                    .gap_1()
                                    .child(button(
                                        ("action-up", index),
                                        "↑",
                                        idle && index > 0,
                                        false,
                                        cx.listener(move |this, _, _, cx| {
                                            if move_item(&mut this.operations, index, index - 1) {
                                                this.edited(cx);
                                            }
                                        }),
                                    ))
                                    .child(button(
                                        ("action-down", index),
                                        "↓",
                                        idle && index + 1 < self.operations.len(),
                                        false,
                                        cx.listener(move |this, _, _, cx| {
                                            if move_item(&mut this.operations, index, index + 1) {
                                                this.edited(cx);
                                            }
                                        }),
                                    ))
                                    .child(button(
                                        ("action-remove", index),
                                        "移除",
                                        idle,
                                        false,
                                        cx.listener(move |this, _, _, cx| {
                                            this.operations.remove(index);
                                            this.error = None;
                                            this.edited(cx);
                                        }),
                                    )),
                            ),
                    )
                    .when(editor.expanded, |row| {
                        row.child(note(editor.kind.description(), MUTED))
                            .child(editor.form.render(pixel, ("action-options", index), cx))
                    })
                    .when(!editor.expanded, |row| {
                        row.child(note(
                            validation
                                .as_ref()
                                .map(operation_detail)
                                .unwrap_or_else(|_| "参数有误，请展开修改。".into()),
                            MUTED,
                        ))
                    })
                    .when_some(validation.err(), |row, error| row.child(note(error, RED)))
            })
            .collect::<Vec<_>>();
        div().v_flex().flex_1().min_w_0().min_h_0().p_4().gap_3().bg(rgb(BG))
            .child(panel_title("02", "动作", format!("{} 个操作 · 从上到下执行 · 拖动标题或用 ↑ / ↓ 排序", self.operations.len())))
            .when(self.format.reconstruction(), |panel| panel.child(note("当前输出禁止像素操作。请清空已有操作，或切换为像素编码后继续编辑。", AMBER)))
            .child(div().h_flex().items_stretch().flex_1().min_h_0().overflow_hidden().gap_4()
                .child(div().v_flex().w(px(280.)).h_full().min_h_0().overflow_y_scrollbar().flex_shrink_0().gap_3().p_3().rounded_md().bg(rgb(PANEL))
                    .child(note("添加处理动作", ACCENT))
                    .child(label("分类筛选"))
                    .child(select_control(&self.action_category, "动作分类", pixel))
                    .child(label("动作 · 支持中文名和命令名搜索"))
                    .child(select_control(&self.action_picker, "选择动作…", pixel))
                    .when_some(chosen, |catalog, kind| catalog.child(note(kind.description(), MUTED)))
                    .when(matches!(chosen, Some(OperationKind::Vips(_))), |catalog| catalog.child(self.policy_hint()))
                    .child(button("add-action", "＋ 添加到操作链", pixel && chosen.is_some(), true,
                        cx.listener(|this, _, window, cx| {
                            let key = selected(&this.action_picker, cx);
                            if let Some(kind) = vips_ui::action(&key) { this.add_operation(kind, window, cx); }
                        })))
                    .child(label("编辑分支（执行与保存包含全部分支）"))
                    .child(select_control(&self.branch_picker, "输出分支", idle))
                    .child(div().h(px(1.)).bg(rgb(BORDER)))
                    .child(self.library_panel(cx))
                    .child(self.recent_panel(cx))
                    .child(note(format!("{}\n预设保存动作与输出设置。", self.workflow_name), MUTED)))
                .child(div().v_flex().flex_1().min_w_0().min_h_0().gap_3()
                    .child(self.loader_link(cx))
                    .child(div().flex_1().min_h_0().overflow_y_scrollbar().v_flex().gap_3().children(rows)
                        .when(self.operations.is_empty(), |list| list.child(div().p_6().border_1().border_color(rgb(BORDER)).rounded_md()
                            .child(note("还没有处理动作。\n从左侧选择分类和动作，也可直接进入输出页转换格式。", MUTED)))))
                    .child(button("clear-actions", "清空操作", idle && !self.operations.is_empty(), false,
                        cx.listener(|this, _, _, cx| { this.operations.clear(); this.error = None; this.edited(cx); })))))
    }

    fn output_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = self.idle();
        let strict = self.format.reconstruction();
        let encoder_error = self.output_encoder(cx).err();
        let naming = self.naming_preview(cx);
        div()
            .v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .p_4()
            .gap_3()
            .bg(rgb(PANEL))
            .child(panel_title(
                "03",
                "输出",
                format!("分支 {} · 切换分类只筛选列表，选定格式才会生效。每种格式保留自己的参数。", self.export_id),
            ))
            .child(div().h_flex().gap_3().items_start().flex_shrink_0()
                .child(div().v_flex().gap_1().w(px(250.)).flex_shrink_0()
                    .child(label("输出分类"))
                    .child(select_control(&self.format_category, "输出分类", idle)))
                .child(div().v_flex().gap_1().flex_1().min_w_0()
                    .child(label("输出格式 · 可搜索名称、扩展名或命令名"))
                    .child(select_control(&self.format_picker, "选择输出格式…", idle))))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .h_flex()
                    .items_stretch()
                    .gap_3()
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .p_3()
                            .gap_3()
                            .rounded_md()
                            .bg(rgb(SURFACE))
                            .child(note(format!("当前输出 · {}（.{}）", self.format.label(), self.format.extension()), ACCENT))
                            .when(self.uses_vips(), |panel| panel.child(self.policy_hint()))
                            .child(note(
                                self.format.description(),
                                if strict { AMBER } else { MUTED },
                            ))
                            .child(self.output_forms[&self.format].render(idle,"output-options",cx))
                            .when_some(encoder_error, |panel, error| {
                                panel.child(note(error, RED))
                            })
                            .child(div().h(px(1.)).bg(rgb(BORDER)))
                            .child(label("元数据与色彩"))
                            .when(strict, |panel| {
                                panel.child(note("保留元数据 · 保留 ICC（固定策略）", TEXT))
                            })
                            .when(!strict, |panel| {
                                panel
                                    .child(label("元数据策略"))
                                    .child(select_control(&self.metadata_picker, "元数据策略", idle))
                                    .child(note("普通元数据与 ICC 分别处理。", MUTED))
                                    .when(matches!(self.format, OutputFormat::Avif | OutputFormat::Heic), |panel| {
                                        panel.child(note("硬编码仅支持符合限制的 EXIF、XMP 和 RGB ICC 配置文件。", MUTED))
                                    })
                                    .when(self.format == OutputFormat::Jxl, |panel| {
                                        panel.child(note("普通 JXL 当前仅支持 Strip；切换格式会保留原像素策略，如不兼容请重新选择 Strip。ICC 由独立色彩策略处理。", AMBER))
                                    })
                                    .when(self.pixel_metadata == MetadataPolicy::RemoveGps && self.format != OutputFormat::Jxl, |panel| {
                                        panel.child(note("RemoveGps 仅移除可安全编辑的 EXIF/TIFF GPS；含 XMP/IPTC/Photoshop、MakerNote 或未知指针的输入会在预检拒绝，不保证清除所有位置信息。", AMBER))
                                    })
                                    .child(label("色彩策略"))
                                    .child(select_control(&self.color_picker, "色彩策略", idle))
                                    .child(note(
                                        match self.pixel_color {
                                            ColorPolicy::Unmanaged => "保留像素数值，移除 ICC；不进行色彩转换。",
                                            ColorPolicy::PreserveIcc => "保留有效 ICC；无配置文件的输入保持无配置文件。",
                                            ColorPolicy::TagSrgb => "不转换像素或位深；为无 ICC 的 RGB 输入写入标准 sRGB 配置。DNG 工作流须保持 Strip 并先显式转换到 sRGB。",
                                            ColorPolicy::ConvertSrgb => "按输入 ICC 转换为 sRGB 并写入 sRGB 配置；需可用的 libvips 色彩管理。",
                                        },
                                        MUTED,
                                    ))
                            })
                            .child(label("处理后端"))
                            .when(!strict, |panel| {
                                panel.child(select_control(&self.backend_picker, "处理后端", idle))
                            })
                            .when(strict, |panel| {
                                panel.child(note(
                                    if self.format.dng_archive() {
                                        "DNG · 自动选择专用后端"
                                    } else {
                                        "libjxl · 自动选择字节重构后端"
                                    },
                                    ACCENT,
                                ))
                            })
                            .child(note("实际输入格式和组件能力在预检中逐图检查。", MUTED)),
                    )
                    .child(
                        div()
                            .v_flex()
                            .w(px(310.))
                            .flex_shrink_0()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .p_3()
                            .gap_3()
                            .rounded_md()
                            .bg(rgb(SURFACE))
                            .child(note("目标目录", ACCENT))
                            .child(div().h_flex().flex_wrap().gap_2().children([
                                (true, "与输入同目录"), (false, "自定义目录")
                            ].map(|(beside, title)| button(
                                if beside { "beside-source" } else { "custom-output" }, title, idle,
                                self.beside_sources == beside,
                                cx.listener(move |this, _, _, cx| {
                                    this.beside_sources = beside;
                                    this.plan_current = false;
                                    cx.notify();
                                }),
                            ))))
                            .when(self.beside_sources, |panel| panel.child(note("每张图片保存到各自所在的文件夹，原文件不会被覆盖。", MUTED)))
                            .when(!self.beside_sources, |panel| panel.child(
                                Input::new(&self.output)
                                    .disabled(!idle)
                                    .aria_label("自定义输出目录")
                                    .w_full(),
                            )
                            .child(button(
                                "pick-output",
                                "选择目录…",
                                idle,
                                false,
                                cx.listener(|this, _, window, cx| this.pick_output(window, cx)),
                            )))
                            .child(label("文件命名模板"))
                            .child(
                                Input::new(&self.naming)
                                    .disabled(!idle)
                                    .aria_label("文件命名模板")
                                    .w_full(),
                            )
                            .child(note(
                                "{stem} 原名 · {branch} 分支 · {ext} 格式 · {index} 序号",
                                MUTED,
                            ))
                            .child(note(
                                match naming {
                                    Ok(name) => format!("首张预览：{name}"),
                                    Err(error) => error,
                                },
                                if self.naming_preview(cx).is_ok() {
                                    ACCENT
                                } else {
                                    RED
                                },
                            ))
                            .child(note(
                                "预览与引擎共用命名规则；最终路径与自动编号以预检为准。",
                                MUTED,
                            ))
                            .child(label("已有同名输出"))
                            .child(select_control(&self.collision_picker, "同名文件处理", idle))
                            .child(note(
                                match self.collision {
                                    CollisionPolicy::Number => "添加数字后缀，保留已有文件。",
                                    CollisionPolicy::Skip => "跳过已有目标，继续处理其他图片。",
                                    CollisionPolicy::Error => {
                                        "任一输出重名则拒绝本次规划，请修改目录或模板。"
                                    }
                                },
                                MUTED,
                            )),
                    ),
            )
            .when_some(self.configuration_error(cx), |panel, error| {
                panel.child(note(format!("请先修正配置：{error}"), RED))
            })
            .child(note(
                "调度并发、内存和输入限制见「设置」。执行前会重新预检。",
                MUTED,
            ))
            .child(self.process_controls(cx))
    }

    fn process_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h_flex()
            .gap_2()
            .child(button(
                "plan",
                "预检",
                self.can_process(cx),
                false,
                cx.listener(|this, _, _, cx| this.process(false, cx)),
            ))
            .child(button(
                "run",
                "开始批处理",
                self.can_process(cx),
                true,
                cx.listener(|this, _, _, cx| this.process(true, cx)),
            ))
            .child(button(
                "cancel",
                if self.cancel_requested {
                    "取消中…"
                } else {
                    "取消"
                },
                self.phase == Phase::Running && !self.cancel_requested,
                false,
                cx.listener(|this, _, _, cx| this.cancel_batch(cx)),
            ))
    }

    fn settings_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = self.idle();
        // The dependency card reflects the last inventory instead of always
        // claiming that libraries are missing. Opening Settings triggers a
        // quiet check when none has run yet (see `navigate`).
        let (dependency_title, dependency_detail, dependency_color) = match &self.dependencies {
            None if self.deps_busy => (
                "依赖管理 · 正在检测运行库…".to_string(),
                "只读检测，不联网。".to_string(),
                ACCENT,
            ),
            None => (
                "依赖管理 · 尚未检测".to_string(),
                "进入本页会自动检测运行库；也可在「关于」页检测与安装。".to_string(),
                TEXT,
            ),
            Some(report) if report.ok() && report.message.is_none() => (
                "依赖管理 · 运行库齐全".to_string(),
                "libvips All、libjxl 与 jpegli 已就绪，无需补装。刚安装新组件时请重启应用；更换运行库或显式路径覆盖见「关于」页。".to_string(),
                GREEN,
            ),
            Some(report) if report.ok() => (
                "依赖管理 · 运行库齐全，有提示".to_string(),
                report.message.clone().unwrap_or_default(),
                AMBER,
            ),
            Some(report) => {
                let missing = report
                    .items
                    .iter()
                    .filter(|item| item.required && !item.available)
                    .map(|item| item.name.as_str())
                    .collect::<Vec<_>>();
                (
                    "依赖管理 · 缺少必需运行库".to_string(),
                    format!(
                        "缺少：{}。到「关于」页下载并安装缺失项，或解压完整测试包。",
                        missing.join("、")
                    ),
                    AMBER,
                )
            }
        };
        div().v_flex().flex_1().min_h_0().w_full().p_4().gap_3().bg(rgb(PANEL))
            .child(panel_title("05", "设置", "资源限制用于下一次导入与预检 · 修改后自动保存"))
            .child(note(format!("设置保存在程序同目录的 {}，重启后沿用；工作流预设仍只包含管线字段。", settings::FILE_NAME), MUTED))
            .when(!self.settings_notice.is_empty(), |panel| panel.child(note(self.settings_notice.clone(), ACCENT)))
            .child(div().flex_1().min_h_0().overflow_y_scrollbar().v_flex().gap_3()
                .child(div().h_flex().gap_3().items_center().p_3().rounded_md().bg(rgb(SURFACE)).flex_shrink_0()
                    .child(div().v_flex().gap_1().flex_1().min_w_0()
                        .child(note(dependency_title, dependency_color))
                        .child(note(dependency_detail, TEXT)))
                    .child(button("manage-dependencies", "检测与安装运行库 →", true, true,
                        cx.listener(|this, _, _, cx| this.navigate(Tab::About, cx)))))
                .child(label("文件并发 · 1–64"))
                .child(Input::new(&self.workers).disabled(!idle).aria_label("File workers").w_full())
                .child(label("调度内存预算 · MiB"))
                .child(Input::new(&self.memory).disabled(!idle).aria_label("Memory budget").w_full())
                .child(note("所有并发任务共用预算，按预计用量排队。单张 5K 图转无损 JXL 建议至少 2048 MiB。", MUTED))
                .child(label("单图像素上限 · 像素"))
                .child(Input::new(&self.max_pixels).disabled(!idle).aria_label("Maximum pixels").w_full())
                .child(label("单输入文件上限 · MiB"))
                .child(Input::new(&self.max_input).disabled(!idle).aria_label("Maximum input MiB").w_full())
                .child(label("输入文件数量上限"))
                .child(Input::new(&self.max_files).disabled(!idle).aria_label("Maximum files").w_full())
                .child(label("后端线程 · 启动时设置"))
                .child(note(format!("本进程使用 {} 个后端线程。libvips 加载后固定；重启时沿用已保存的值，或使用 --backend-threads N（1–64）覆盖。", self.backend_threads), TEXT))
.child(note("组件 DLL 路径也在启动时设置：--vips-library PATH / --jxl-library PATH / --jpegli-library PATH。实际能力见「关于」。", MUTED)))
    }

    fn navigation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let previous = self.tab.previous();
        let next = self.tab.next();
        let next_enabled = self.tab.can_advance(self.inputs.len());
        div()
            .h_flex()
            .justify_between()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(rgb(BORDER))
            .when_some(previous, |row, tab| {
                row.child(button(
                    "previous-page",
                    format!("← {}", tab.label()),
                    true,
                    false,
                    cx.listener(move |this, _, _, cx| this.navigate(tab, cx)),
                ))
            })
            .when_some(next, |row, tab| {
                row.child(button(
                    "next-page",
                    format!("下一步：{} →", tab.label()),
                    next_enabled,
                    true,
                    cx.listener(move |this, _, _, cx| this.navigate(tab, cx)),
                ))
            })
    }

    fn queue_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let percent = if self.queue.is_empty() {
            0
        } else {
            (self.completed * 100 / self.queue.len()).min(100)
        };
        let selected = self.selected_job.and_then(|index| self.queue.get(index));
        let detail = selected
            .map(|row| {
                format!(
                    "任务 {} · {} · {}\n输入：{}\n输出：{}\n{}",
                    row.id,
                    row.branch,
                    row.backend,
                    row.source.display(),
                    row.output.display(),
                    row.detail
                )
            })
            .unwrap_or_else(|| {
                self.log
                    .back()
                    .cloned()
                    .unwrap_or_else(|| "预检将显示实际输出路径与选中的后端。".into())
            });
        div()
            .v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_2()
            .p_4()
            .bg(rgb(0x121a25))
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(panel_title(
                "04",
                "状态",
                "预检、任务队列、错误详情与批次报告",
            ))
            .child(self.process_controls(cx))
            .when(self.queue.is_empty(), |panel| {
                panel.child(note(
                    "尚无任务。先在「输入」添加图片，在「输出」配置格式和目录，然后预检或开始。",
                    MUTED,
                ))
            })
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .h_flex()
                            .gap_3()
                            .items_center()
                            .child(div().text_sm().child("任务队列 / 报告"))
                            .child(note(
                                format!("{} / {} · {}%", self.completed, self.queue.len(), percent),
                                ACCENT,
                            ))
                            .child(note(
                                if self.plan_current {
                                    "计划已生成"
                                } else if self.queue.is_empty() {
                                    "等待任务"
                                } else {
                                    "设置已改变 · 执行时重新预检"
                                },
                                MUTED,
                            )),
                    )
                    .child(button(
                        "save-report",
                        "保存报告 JSON…",
                        self.idle() && self.report.is_some(),
                        false,
                        cx.listener(|this, _, _, cx| this.save(true, cx)),
                    )),
            )
            .child(self.queue_actions(cx))
            .child(self.report_controls(cx))
            .when(self.show_report, |panel| panel.child(self.report_view()))
            .child(
                div().h(px(3.)).w_full().bg(rgb(BORDER)).child(
                    div()
                        .h_full()
                        .w(relative(percent as f32 / 100.))
                        .bg(rgb(ACCENT)),
                ),
            )
            .child(
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_4()
                    .child(
                        div().v_flex().flex_1().h_full().min_h_0().min_w_0().child(
                            uniform_list(
                                "queue-list",
                                self.queue.len(),
                                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                    range
                                        .map(|index| {
                                            let row = &this.queue[index];
                                            let (state, color) = state_label(&row.state);
                                            div()
                                                .id(("job-row", index))
                                                .h(px(30.))
                                                .h_flex()
                                                .items_center()
                                                .gap_3()
                                                .px_2()
                                                .rounded_md()
                                                .bg(rgb(if this.selected_job == Some(index) {
                                                    SURFACE
                                                } else {
                                                    0x121a25
                                                }))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_job = Some(index);
                                                    cx.notify();
                                                }))
                                                .child(note(format!("{:04}", row.id), MUTED))
                                                .child(div().w(px(55.)).child(note(state, color)))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_xs()
                                                        .child(
                                                            row.source
                                                                .file_name()
                                                                .unwrap_or_default()
                                                                .to_string_lossy()
                                                                .to_string(),
                                                        ),
                                                )
                                                .child(note(row.backend.clone(), MUTED))
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .h_full()
                            .w_full(),
                        ),
                    )
                    .child(
                        div()
                            .w(px(440.))
                            .min_w_0()
                            .overflow_y_scrollbar()
                            .v_flex()
                            .gap_2()
                            .child(note(
                                detail,
                                selected
                                    .map(|row| {
                                        if matches!(row.state, JobState::Failed) {
                                            RED
                                        } else {
                                            MUTED
                                        }
                                    })
                                    .unwrap_or(MUTED),
                            ))
                            .when(!self.log.is_empty(), |panel| {
                                panel.child(note(
                                    format!("最近记录：{}", self.log.back().unwrap()),
                                    MUTED,
                                ))
                            }),
                    ),
            )
    }
}

impl Render for Desktop {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = Tab::ALL
            .into_iter()
            .enumerate()
            .map(|(index, tab)| {
                button(
                    ("top-tab", index),
                    tab.label(),
                    true,
                    self.tab == tab,
                    cx.listener(move |this, _, _, cx| this.navigate(tab, cx)),
                )
            })
            .collect::<Vec<_>>();
        let content = match self.tab {
            Tab::Input => self.input_panel(cx).into_any_element(),
            Tab::Actions => self.actions_panel(cx).into_any_element(),
            Tab::Output => self.output_panel(cx).into_any_element(),
            Tab::Status => self.queue_panel(cx).into_any_element(),
            Tab::Settings => self.settings_panel(cx).into_any_element(),
            Tab::About => self.about_panel(cx).into_any_element(),
        };
        div()
            .v_flex()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family("Segoe UI")
            .child(
                TitleBar::new()
                    .bg(rgb(PANEL))
                    .border_color(rgb(BORDER))
                    // Linux client-side controls bypass the platform close request.
                    .on_close_window(cx.listener(|this, _, window, cx| {
                        if this.should_close(cx) {
                            window.remove_window();
                        }
                    }))
                    .child(
                        div()
                            .h_flex()
                            .gap_3()
                            .items_center()
                            .child(img(APP_ICON.clone()).size(px(22.)))
                            .child(div().text_lg().child("imag2"))
                            .child(note("IMAGE WORKSTATION", ACCENT)),
                    )
                    .child(
                        note(
                            if self.dialog_pending {
                                "选择路径中…"
                            } else {
                                self.phase.label()
                            },
                            if self.phase == Phase::Idle && !self.dialog_pending {
                                GREEN
                            } else {
                                AMBER
                            },
                        )
                        .mr_4(),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap_4()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(div().h_flex().gap_2().flex_shrink_0().children(tabs))
                    .child(self.document_controls(cx)),
            )
            .when(self.document.pending.is_some(), |root| {
                root.child(self.document_confirmation(cx))
            })
            .child(
                div()
                    .h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .v_flex()
                            .h_full()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(content),
                    )
                    .when(
                        matches!(self.tab, Tab::Input | Tab::Actions | Tab::Output),
                        |body| body.child(self.preview_panel(cx)),
                    ),
            )
            .child(self.navigation(cx))
            .when(self.error.is_some(), |root| {
                root.child(
                    div()
                        .px_4()
                        .py_2()
                        .bg(rgb(0x39242f))
                        .child(note(self.error.clone().unwrap_or_default(), RED)),
                )
            })
            .child(
                div()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .child(note(
                        self.status.clone(),
                        if self.error.is_some() { AMBER } else { MUTED },
                    )),
            )
    }
}
