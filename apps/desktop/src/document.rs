//! Workflow document identity, guarded replacement, and file commands.
use super::*;
use gpui_kit::component::tooltip::Tooltip;
use imag2_app::workflows::{WorkflowFile, WorkflowFileStore};

/// Keep the recovery slot and its store's bookkeeping out of user documents
/// and the normal recent-file list. Both operations run on the service thread.
pub(super) struct DraftStore {
    store: WorkflowFileStore,
    path: PathBuf,
}

impl DraftStore {
    pub fn new(documents: &WorkflowFileStore) -> Self {
        let directory = documents.recent_path().with_file_name("drafts");
        Self {
            store: WorkflowFileStore::new(directory.join("recent.json")),
            path: directory.join("untitled.json"),
        }
    }

    pub fn load(&self) -> std::result::Result<Option<WorkflowFile>, String> {
        match std::fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
            Ok(_) => self
                .store
                .open(&self.path)
                .map(Some)
                .map_err(|e| e.to_string()),
        }
    }

    pub fn save(
        &self,
        workflow: &Workflow,
        revision: Option<&str>,
    ) -> std::result::Result<WorkflowFile, String> {
        self.store
            .save(&self.path, workflow, revision)
            .map_err(|e| e.to_string())
    }
}

enum ClosePlan {
    Close,
    SaveDraft(Workflow),
    Confirm,
    Invalid(String),
}

fn can_leave_document(
    phase: Phase,
    deps_busy: bool,
    library_busy: bool,
    dialog_pending: bool,
) -> bool {
    !dialog_pending
        && !deps_busy
        && !library_busy
        && !matches!(phase, Phase::Loading | Phase::Saving | Phase::Running)
}

#[derive(Clone)]
pub(super) enum DocumentAction {
    OpenDialog,
    OpenPath(PathBuf),
    Library(String),
    Close,
}
#[derive(Default)]
pub(super) struct Document {
    pub original: Option<Workflow>,
    pub baseline: Option<Vec<u8>>,
    pub file: Option<(PathBuf, String)>,
    // Obtained only from a successfully restored or committed draft. Absence
    // means create-new, even when another instance has since written a draft.
    draft_revision: Option<String>,
    pub recent: Vec<PathBuf>,
    pub pending: Option<DocumentAction>,
}
/// Compare executable document semantics, independent of operation IDs and sharing.
pub(super) fn workflow_baseline(workflow: &Workflow) -> Option<Vec<u8>> {
    let compiled = imag2_engine::compile_workflow(workflow).ok()?;
    serde_json::to_vec(&compiled).ok()
}

impl Document {
    fn close_plan(&self, workflow: std::result::Result<Workflow, String>) -> ClosePlan {
        let workflow = match workflow {
            Ok(workflow) => workflow,
            Err(error) => return ClosePlan::Invalid(error),
        };
        let Some(bytes) = workflow_baseline(&workflow) else {
            return ClosePlan::Invalid("请检查工作流参数。".into());
        };
        if self.baseline.as_ref() == Some(&bytes) {
            ClosePlan::Close
        } else if self.file.is_some() {
            ClosePlan::Confirm
        } else {
            ClosePlan::SaveDraft(workflow)
        }
    }

    pub fn dirty(&self, workflow: std::result::Result<Workflow, String>) -> bool {
        !matches!(self.close_plan(workflow), ClosePlan::Close)
    }

    fn record_draft(&mut self, file: WorkflowFile) {
        self.draft_revision = Some(file.revision);
        self.baseline = workflow_baseline(&file.workflow);
    }
}
impl Desktop {
    pub(super) fn document_dirty(&self, cx: &gpui_kit::App) -> bool {
        self.document.dirty(self.workflow(cx))
    }
    pub(super) fn should_close(&mut self, cx: &mut Context<Self>) -> bool {
        // A clean document can still have an in-flight batch. Exiting here
        // would bypass the worker's verification, commit or temporary cleanup.
        if !can_leave_document(
            self.phase,
            self.deps_busy,
            self.library.busy(),
            self.dialog_pending,
        ) {
            if self.phase == Phase::Running {
                self.status = if self.cancel_requested {
                    "正在取消，请等待清理完成后再关闭窗口。"
                } else {
                    "批处理仍在运行。请等待完成，或点击「取消」并等待清理后再关闭窗口。"
                }
                .into();
                self.navigate(Tab::Status, cx);
            } else if self.deps_busy {
                self.status = "正在处理运行库，请完成后再关闭窗口。".into();
                cx.notify();
            } else if self.library.busy() {
                self.status = "正在处理预设库，请完成后再关闭窗口。".into();
                cx.notify();
            }
            return false;
        }
        if self.document.pending.is_some() {
            cx.notify();
            return false;
        }
        match self.document.close_plan(self.workflow(cx)) {
            ClosePlan::Close => return true,
            ClosePlan::SaveDraft(workflow) if self.idle() => {
                self.status = "正在保存工作流草稿，完成后退出…".into();
                self.submit(
                    Command::SaveDraft {
                        workflow,
                        revision: self.document.draft_revision.clone(),
                    },
                    Phase::Saving,
                    cx,
                );
                if self.phase == Phase::Saving {
                    return false;
                }
            }
            ClosePlan::SaveDraft(_) if self.phase != Phase::Failed => {
                self.status = "请等待当前操作完成后再关闭窗口，以便保存草稿。".into();
                cx.notify();
                return false;
            }
            ClosePlan::Invalid(error) => self.fail(format!("工作流暂时无法保存：{error}"), cx),
            ClosePlan::Confirm | ClosePlan::SaveDraft(_) => {}
        }
        self.document.pending = Some(DocumentAction::Close);
        cx.notify();
        false
    }
    pub(super) fn loaded_draft(
        &mut self,
        file: WorkflowFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document_dirty(cx) {
            self.fail("已开始编辑，未覆盖当前工作流。原草稿仍保留在本机。", cx);
            return;
        }
        match self.apply_workflow(file.workflow, window, cx) {
            Ok(()) => {
                self.document.draft_revision = Some(file.revision);
                self.document.baseline = self.workflow(cx).ok().and_then(|w| workflow_baseline(&w));
                self.status = "已恢复上次的未命名工作流草稿。".into();
                self.log(self.status.clone());
            }
            Err(error) => self.fail(format!("无法恢复工作流草稿，已保留原草稿：{error}"), cx),
        }
    }
    pub(super) fn saved_draft(
        &mut self,
        result: std::result::Result<WorkflowFile, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(file) => {
                self.document.record_draft(file);
                if self.document_dirty(cx) {
                    self.status = "保存草稿期间工作流又有修改，请再次关闭窗口以保留新修改。".into();
                } else {
                    window.remove_window();
                }
            }
            Err(error) => {
                self.document.pending = Some(DocumentAction::Close);
                self.status = "未能保存草稿。可另存为工作流文件，或取消退出。".into();
                self.fail(format!("保存草稿失败：{error}"), cx);
            }
        }
    }
    pub(super) fn document_action(
        &mut self,
        action: DocumentAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.idle() {
            return;
        }
        if self.document_dirty(cx) {
            self.document.pending = Some(action);
            cx.notify();
        } else {
            self.perform_document_action(action, window, cx);
        }
    }
    fn perform_document_action(
        &mut self,
        action: DocumentAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            DocumentAction::OpenDialog => self.load_preset(cx),
            DocumentAction::OpenPath(path) => self.submit(Command::Load(path), Phase::Loading, cx),
            DocumentAction::Library(name) => self.load_library_document(name),
            DocumentAction::Close => window.remove_window(),
        }
    }
    pub(super) fn continue_document_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if can_leave_document(
            self.phase,
            self.deps_busy,
            self.library.busy(),
            self.dialog_pending,
        ) && let Some(action) = self.document.pending.take()
        {
            self.perform_document_action(action, window, cx);
        }
    }
    pub(super) fn loaded_document(
        &mut self,
        file: WorkflowFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = file.path.clone();
        match self.apply_workflow(file.workflow, window, cx) {
            Ok(()) => {
                self.document.file = Some((path.clone(), file.revision));
                self.document.baseline = self
                    .workflow(cx)
                    .ok()
                    .and_then(|workflow| workflow_baseline(&workflow));
                self.status = format!("已打开工作流：{}", path.display());
                self.error = file.diagnostic;
                self.log(self.status.clone());
            }
            Err(error) => self.fail(format!("工作流无法编辑，保留当前文档：{error}"), cx),
        }
    }
    pub(super) fn saved_document(
        &mut self,
        file: WorkflowFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.document.file = Some((file.path.clone(), file.revision));
        self.document.baseline = workflow_baseline(&file.workflow);
        self.status = format!("已保存工作流：{}", file.path.display());
        self.error = file.diagnostic;
        self.log(self.status.clone());
        if self.document.pending.is_some() && self.document_dirty(cx) {
            self.document.pending = None;
            self.fail("保存期间工作流又有修改，已取消后续操作。请重新保存。", cx);
        } else {
            self.continue_document_action(window, cx);
        }
    }
    pub(super) fn save_document(&mut self, save_as: bool, cx: &mut Context<Self>) {
        // Confirmation owns pending, so permit saving while its banner is open.
        if !self.service_ready
            || self.deps_busy
            || self.phase != Phase::Idle
            || self.dialog_pending
            || self.library.busy()
        {
            return;
        }
        if !save_as && let Some((path, revision)) = self.document.file.clone() {
            match self.workflow(cx) {
                Ok(workflow) => self.submit(
                    Command::Save {
                        path,
                        workflow,
                        revision: Some(revision),
                    },
                    Phase::Saving,
                    cx,
                ),
                Err(error) => self.fail(error, cx),
            }
        } else {
            // The existing dialog helper uses idle(); temporarily release the action.
            let pending = self.document.pending.take();
            self.save(false, cx);
            self.document.pending = pending;
        }
    }
    pub(super) fn switch_document_branch(
        &mut self,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.idle() || branch == self.export_id {
            return;
        }
        let result = self
            .workflow(cx)
            .and_then(|workflow| self.apply_document_branch(workflow, &branch, window, cx));
        if let Err(error) = result {
            self.fail(format!("请先修正当前分支，再切换：{error}"), cx);
            let id = self.export_id.clone();
            self.branch_picker
                .update(cx, |state, cx| state.set_selected_value(&id, window, cx));
        }
    }
    pub(super) fn document_controls(&self, cx: &mut Context<Self>) -> Div {
        let plan = self.document.close_plan(self.workflow(cx));
        let dirty = !matches!(plan, ClosePlan::Close);
        let path = self.document.file.as_ref().map(|(path, _)| path);
        let name = path
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名工作流".into());
        div()
            .h_flex()
            .items_center()
            .justify_end()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(
                note(name, MUTED)
                    .id("workflow-name")
                    .min_w_0()
                    .truncate()
                    .when_some(path, |name, path| {
                        let full_path = path.display().to_string();
                        name.tooltip(move |window, cx| {
                            Tooltip::new(full_path.clone()).build(window, cx)
                        })
                    }),
            )
            .when(dirty || path.is_some(), |controls| {
                controls.child(
                    note(
                        if matches!(plan, ClosePlan::Invalid(_)) {
                            "· 参数待修正"
                        } else if dirty && path.is_none() {
                            "· 关闭时保存草稿"
                        } else if dirty {
                            "· 未保存修改"
                        } else {
                            "· 已保存"
                        },
                        if dirty { AMBER } else { MUTED },
                    )
                    .flex_shrink_0()
                    .mr_1(),
                )
            })
            .child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .child(button(
                        "workflow-open",
                        "打开工作流…",
                        self.idle(),
                        false,
                        cx.listener(|this, _, window, cx| {
                            this.document_action(DocumentAction::OpenDialog, window, cx)
                        }),
                    ))
                    .child(button(
                        "workflow-save",
                        "保存",
                        self.idle(),
                        false,
                        cx.listener(|this, _, _, cx| this.save_document(false, cx)),
                    ))
                    .child(button(
                        "workflow-save-as",
                        "另存为…",
                        self.idle(),
                        false,
                        cx.listener(|this, _, _, cx| this.save_document(true, cx)),
                    )),
            )
    }
    pub(super) fn document_confirmation(&self, cx: &mut Context<Self>) -> Div {
        let closing = matches!(self.document.pending, Some(DocumentAction::Close));
        let named = self.document.file.is_some();
        let invalid = matches!(
            self.document.close_plan(self.workflow(cx)),
            ClosePlan::Invalid(_)
        );
        let can_select = can_leave_document(
            self.phase,
            self.deps_busy,
            self.library.busy(),
            self.dialog_pending,
        );
        let can_save = can_select
            && self.service_ready
            && self.phase == Phase::Idle
            && !self.library.busy()
            && !invalid;
        div()
            .h_flex()
            .items_center()
            .justify_end()
            .flex_shrink_0()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(rgb(BORDER))
            .gap_2()
            .child(note(
                match (closing, invalid, named) {
                    (_, true, _) => "工作流参数无效，请取消并修正后保存。",
                    _ if self.phase == Phase::Failed => "后台服务不可用，工作流尚未保存。",
                    (true, false, true) => "退出前保存工作流修改吗？",
                    (true, false, false) => "草稿未保存，退出前可另存为文件。",
                    _ => "当前工作流有未保存修改。",
                },
                AMBER,
            ))
            .child(button(
                "document-save-continue",
                match (closing, named) {
                    (true, true) => "保存并退出",
                    (true, false) => "另存为并退出…",
                    _ => "保存后继续",
                },
                can_save,
                true,
                cx.listener(|this, _, _, cx| this.save_document(false, cx)),
            ))
            .when(closing && named, |row| {
                row.child(button(
                    "document-save-as-close",
                    "另存为并退出…",
                    can_save,
                    false,
                    cx.listener(|this, _, _, cx| this.save_document(true, cx)),
                ))
            })
            .child(button(
                "document-discard",
                if closing {
                    "放弃修改并退出"
                } else {
                    "放弃修改并继续"
                },
                can_select,
                false,
                cx.listener(|this, _, window, cx| this.continue_document_action(window, cx)),
            ))
            .child(button(
                "document-cancel",
                if closing { "取消退出" } else { "取消" },
                can_select,
                false,
                cx.listener(|this, _, _, cx| {
                    this.document.pending = None;
                    cx.notify();
                }),
            ))
    }
    pub(super) fn recent_panel(&self, cx: &mut Context<Self>) -> Div {
        div()
            .v_flex()
            .gap_2()
            .child(label("最近工作流"))
            .when(self.document.recent.is_empty(), |p| {
                p.child(note("尚无最近文件。", MUTED))
            })
            .children(
                self.document
                    .recent
                    .iter()
                    .enumerate()
                    .map(|(index, path)| {
                        let path = path.clone();
                        button(
                            ("recent-workflow", index),
                            path.display().to_string(),
                            self.idle(),
                            false,
                            cx.listener(move |this, _, window, cx| {
                                this.document_action(
                                    DocumentAction::OpenPath(path.clone()),
                                    window,
                                    cx,
                                )
                            }),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{ClosePlan, Document, DraftStore, WorkflowFileStore, workflow_baseline};
    use crate::document_graph::{branch_chain, merge_branch};
    use imag2_app::{NodeKind, Operation, Workflow};
    use std::{fs, path::PathBuf};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "imag2-draft-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            // Only the unique directory created by this test is removed.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn document(workflow: &Workflow) -> Document {
        Document {
            baseline: workflow_baseline(workflow),
            ..Default::default()
        }
    }

    fn branches() -> Workflow {
        let mut workflow = Workflow::example();
        let mut second = workflow
            .nodes
            .iter()
            .find(|node| matches!(node.kind, NodeKind::Export { .. }))
            .unwrap()
            .clone();
        second.id = "second_output".into();
        workflow.nodes.push(second);
        workflow
    }

    fn first_branch(workflow: &Workflow) -> String {
        imag2_engine::compile_workflow(workflow).unwrap().branches[0]
            .id
            .clone()
    }

    fn set_first_operation(workflow: &mut Workflow, operation: Operation) {
        workflow
            .nodes
            .iter_mut()
            .find(|node| matches!(node.kind, NodeKind::Operation { .. }))
            .unwrap()
            .kind = NodeKind::Operation { operation };
    }

    #[test]
    fn close_and_discard_are_blocked_while_writes_or_batch_cleanup_are_in_flight() {
        use super::{Phase, can_leave_document};
        for phase in [Phase::Running, Phase::Saving, Phase::Loading] {
            assert!(!can_leave_document(phase, false, false, false));
        }
        assert!(!can_leave_document(Phase::Idle, true, false, false));
        assert!(!can_leave_document(Phase::Idle, false, false, true));
        for phase in [Phase::Idle, Phase::Failed] {
            assert!(!can_leave_document(phase, false, true, false));
            assert!(can_leave_document(phase, false, false, false));
        }
    }

    #[test]
    fn only_valid_edited_untitled_workflows_auto_save_on_close() {
        let workflow = Workflow::example();
        let mut doc = document(&workflow);
        assert!(matches!(
            doc.close_plan(Ok(workflow.clone())),
            ClosePlan::Close
        ));
        let mut edited = workflow.clone();
        edited.name.push('!');
        assert!(matches!(
            doc.close_plan(Ok(edited.clone())),
            ClosePlan::SaveDraft(_)
        ));
        let mut invalid = workflow.clone();
        invalid.nodes.clear();
        assert!(matches!(doc.close_plan(Ok(invalid)), ClosePlan::Invalid(_)));
        assert!(matches!(
            doc.close_plan(Err("invalid input".into())),
            ClosePlan::Invalid(_)
        ));
        doc.file = Some(("saved.json".into(), "revision".into()));
        assert!(matches!(doc.close_plan(Ok(workflow)), ClosePlan::Close));
        assert!(matches!(doc.close_plan(Ok(edited)), ClosePlan::Confirm));
    }

    #[test]
    fn draft_round_trip_preserves_all_branches_without_becoming_a_recent_file() {
        let scratch = Scratch::new();
        let documents = WorkflowFileStore::new(scratch.0.join("recent.json"));
        let drafts = DraftStore::new(&documents);
        assert!(drafts.load().unwrap().is_none());
        let workflow = branches();
        let mut doc = document(&Workflow::example());
        let ClosePlan::SaveDraft(snapshot) = doc.close_plan(Ok(workflow.clone())) else {
            panic!("expected an unnamed workflow draft");
        };
        doc.record_draft(drafts.save(&snapshot, None).unwrap());
        assert!(doc.file.is_none());
        assert!(!doc.dirty(Ok(workflow.clone())));
        let mut later = workflow.clone();
        later.name.push('!');
        assert!(
            doc.dirty(Ok(later.clone())),
            "edits made during save must keep the window open"
        );
        let restored = DraftStore::new(&documents).load().unwrap().unwrap();
        assert_eq!(
            workflow_baseline(&restored.workflow),
            workflow_baseline(&workflow)
        );
        assert_eq!(Some(restored.revision), doc.draft_revision);
        drafts.save(&later, doc.draft_revision.as_deref()).unwrap();
        assert_eq!(drafts.load().unwrap().unwrap().workflow.name, later.name);
        assert!(!documents.recent_path().exists());
    }

    #[test]
    fn draft_conflicts_corruption_and_write_failures_do_not_overwrite_previous_data() {
        let scratch = Scratch::new();
        let documents = WorkflowFileStore::new(scratch.0.join("recent.json"));
        let drafts = DraftStore::new(&documents);
        let workflow = Workflow::example();
        let original = drafts.save(&workflow, None).unwrap();
        let mut newer = workflow.clone();
        newer.name = "other session".into();
        drafts.save(&newer, Some(&original.revision)).unwrap();
        assert!(drafts.save(&workflow, Some(&original.revision)).is_err());
        assert!(drafts.save(&workflow, None).is_err());
        assert_eq!(drafts.load().unwrap().unwrap().workflow.name, newer.name);
        fs::write(&drafts.path, b"broken draft").unwrap();
        assert!(drafts.load().is_err());
        assert!(drafts.save(&workflow, None).is_err());
        assert_eq!(fs::read(&drafts.path).unwrap(), b"broken draft");
        let blocked = DraftStore::new(&WorkflowFileStore::new(drafts.path.join("recent.json")));
        assert!(blocked.save(&workflow, None).is_err());
        assert_eq!(fs::read(&drafts.path).unwrap(), b"broken draft");
    }

    #[test]
    fn dirty_tracks_document_semantics_and_invalid_drafts() {
        let workflow = Workflow::example();
        let document = document(&workflow);
        assert!(!document.dirty(Ok(workflow.clone())));
        let mut changed = workflow.clone();
        changed.name.push('!');
        assert!(document.dirty(Ok(changed)));
        assert!(document.dirty(Err("invalid numeric draft".into())));
        let mut invalid = workflow.clone();
        invalid.nodes.push(invalid.nodes[0].clone());
        assert!(workflow_baseline(&invalid).is_none());
        assert!(document.dirty(Ok(invalid)));
        assert!(!document.dirty(Ok(workflow)));
    }

    #[test]
    fn switching_branches_keeps_clean_dirty_and_saved_baselines_stable() {
        let original = branches();
        let mut document = document(&original);
        let selected = first_branch(&original);
        let mut current = original.clone();
        for branch in [&selected, "second_output", &selected] {
            let chain = branch_chain(&current, branch).unwrap();
            current = merge_branch(&current, branch, &chain).unwrap();
            assert!(!document.dirty(Ok(current.clone())));
        }

        let mut edited = branch_chain(&current, &selected).unwrap();
        set_first_operation(&mut edited, Operation::Brightness { value: 17 });
        current = merge_branch(&current, &selected, &edited).unwrap();
        for branch in ["second_output", &selected] {
            let chain = branch_chain(&current, branch).unwrap();
            current = merge_branch(&current, branch, &chain).unwrap();
            assert!(document.dirty(Ok(current.clone())));
        }
        document.baseline = workflow_baseline(&current);
        for branch in ["second_output", &selected] {
            let chain = branch_chain(&current, branch).unwrap();
            current = merge_branch(&current, branch, &chain).unwrap();
            assert!(!document.dirty(Ok(current.clone())));
        }
    }

    #[test]
    fn restoring_parameters_after_switching_is_clean_despite_new_ids_and_topology() {
        let original = branches();
        let document = document(&original);
        let selected = first_branch(&original);
        let original_chain = branch_chain(&original, &selected).unwrap();
        let mut edited = original_chain.clone();
        set_first_operation(&mut edited, Operation::Brightness { value: 17 });
        let changed = merge_branch(&original, &selected, &edited).unwrap();
        assert!(document.dirty(Ok(changed.clone())));
        let other = branch_chain(&changed, "second_output").unwrap();
        let switched = merge_branch(&changed, "second_output", &other).unwrap();
        let restored = merge_branch(&switched, &selected, &original_chain).unwrap();
        assert_ne!(
            serde_json::to_value(&restored).unwrap(),
            serde_json::to_value(&original).unwrap()
        );
        assert_eq!(workflow_baseline(&restored), workflow_baseline(&original));
        assert!(!document.dirty(Ok(restored)));
    }

    #[test]
    fn semantic_baseline_preserves_source_branch_order_operations_and_export_settings() {
        let original = branches();
        let document = document(&original);
        let mut changed = original.clone();
        let source = original
            .nodes
            .iter()
            .find(|node| matches!(node.kind, NodeKind::Source))
            .unwrap()
            .id
            .clone();
        for node in &mut changed.nodes {
            if node.id == source {
                node.id = "renamed_source".into();
            }
            for input in &mut node.inputs {
                if *input == source {
                    *input = "renamed_source".into();
                }
            }
        }
        assert!(document.dirty(Ok(changed)));
        let mut changed = original.clone();
        let exports: Vec<_> = changed
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                matches!(node.kind, NodeKind::Export { .. }).then_some(index)
            })
            .collect();
        changed.nodes.swap(exports[0], exports[1]);
        assert!(document.dirty(Ok(changed)));
        let mut changed = original.clone();
        let NodeKind::Export { export } = &mut changed.nodes[exports[0]].kind else {
            unreachable!()
        };
        export.naming = "changed_{stem}.{ext}".into();
        assert!(document.dirty(Ok(changed)));
        let mut changed = original.clone();
        changed.nodes[exports[0]].id.push_str("_renamed");
        assert!(document.dirty(Ok(changed)));
    }
}
