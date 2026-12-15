//! Application-data preset library. Disk access stays on its own bounded worker.
use super::*;
use imag2_app::{PresetEntry, PresetLibrary};

const MAX_LIBRARY_COMMANDS: usize = 1;

enum LibraryCommand {
    Refresh,
    Create { name: String, workflow: Workflow },
    Load(String),
    Rename { name: String, new_name: String },
    Delete(String),
    Import { name: String, path: PathBuf },
    Export { name: String, path: PathBuf },
}
struct LibraryOperation {
    selected: Option<String>,
    message: String,
    workflow: Option<Workflow>,
}
struct LibraryUpdate {
    root: PathBuf,
    entries: Vec<PresetEntry>,
    selected: Option<String>,
    message: String,
    workflow: Option<Workflow>,
    error: Option<String>,
}
type LibraryResult = std::result::Result<LibraryUpdate, String>;

pub(super) struct LibraryUi {
    commands: mpsc::SyncSender<LibraryCommand>,
    events: Receiver<LibraryResult>,
    entries: Vec<PresetEntry>,
    picker: Entity<PickerState>,
    name: Entity<InputState>,
    root: Option<PathBuf>,
    busy: bool,
    error: Option<String>,
    message: String,
    delete_pending: Option<String>,
    _subscriptions: Vec<Subscription>,
}
impl LibraryUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let (commands, command_rx) = mpsc::sync_channel(MAX_LIBRARY_COMMANDS);
        let (event_tx, events) = mpsc::sync_channel(2);
        let fatal = event_tx.clone();
        let started = std::thread::Builder::new()
            .name("imag2-presets".into())
            .spawn(move || {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    library_worker(command_rx, event_tx)
                }))
                .is_err()
                {
                    let _ = fatal.send(Err("预设库线程异常退出。".into()));
                }
            });
        let picker = picker(Vec::new(), "", true, window, cx);
        let name = text_input("", "预设名称", window, cx);
        let subscriptions = vec![cx.subscribe_in(
            &picker,
            window,
            |this, _, event: &PickerEvent, window, cx| {
                if let PickerEvent::Confirm(Some(name)) = event {
                    this.library.delete_pending = None;
                    set_input(&this.library.name, name.clone(), window, cx);
                    cx.notify();
                }
            },
        )];
        let error = started
            .err()
            .map(|error| format!("无法启动预设库：{error}"));
        Self {
            commands,
            events,
            entries: Vec::new(),
            picker,
            name,
            root: None,
            busy: error.is_none(),
            error,
            message: "正在读取应用预设库…".into(),
            delete_pending: None,
            _subscriptions: subscriptions,
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.busy
    }
    fn submit(&mut self, command: LibraryCommand) {
        match self.commands.try_send(command) {
            Ok(()) => {
                self.busy = true;
                self.error = None;
                self.delete_pending = None;
                self.message = "正在更新预设库…".into();
            }
            Err(error) => self.error = Some(format!("预设库不可用：{error}")),
        }
    }
    fn selected(&self, cx: &gpui_kit::App) -> Option<&PresetEntry> {
        let name = selected(&self.picker, cx);
        self.entries.iter().find(|entry| entry.name == name)
    }
}

fn library_worker(commands: Receiver<LibraryCommand>, events: mpsc::SyncSender<LibraryResult>) {
    let library = match PresetLibrary::from_app_data() {
        Ok(library) => library,
        Err(error) => {
            let _ = events.send(Err(format!("{}: {error}", error.kind())));
            return;
        }
    };
    if events
        .send(library_update(
            &library,
            None,
            "预设库已就绪。".into(),
            None,
        ))
        .is_err()
    {
        return;
    }
    while let Ok(command) = commands.recv() {
        if events.send(library_command(&library, command)).is_err() {
            return;
        }
    }
}

fn library_command(library: &PresetLibrary, command: LibraryCommand) -> LibraryResult {
    let operation = (|| -> imag2_app::Result<LibraryOperation> {
        let (selected, message, workflow) = match command {
            LibraryCommand::Refresh => (None, "已刷新预设库。".into(), None),
            LibraryCommand::Create { name, workflow } => {
                let entry = library.create(&name, &workflow)?;
                (Some(entry.name), "已将当前工作流新建为预设。".into(), None)
            }
            LibraryCommand::Load(name) => {
                let workflow = library.load(&name)?;
                (Some(name), "已加载库内预设。".into(), Some(workflow))
            }
            LibraryCommand::Rename { name, new_name } => {
                let entry = library.rename(&name, &new_name)?;
                (Some(entry.name), "已重命名预设。".into(), None)
            }
            LibraryCommand::Delete(name) => {
                library.delete(&name)?;
                (None, format!("已删除库内预设：{name}"), None)
            }
            LibraryCommand::Import { name, path } => {
                let entry = library.import(&name, &path)?;
                (Some(entry.name), "已导入预设，原文件保留。".into(), None)
            }
            LibraryCommand::Export { name, path } => {
                library.export(&name, &path)?;
                (Some(name), format!("已导出：{}", path.display()), None)
            }
        };
        Ok(LibraryOperation {
            selected,
            message,
            workflow,
        })
    })();
    // A rename may have committed the destination before source deletion fails.
    // Refresh independently so its new entry remains manageable on that error.
    merge_library_result(library.root().to_path_buf(), operation, library.list())
}

fn merge_library_result(
    root: PathBuf,
    operation: imag2_app::Result<LibraryOperation>,
    entries: imag2_app::Result<Vec<PresetEntry>>,
) -> LibraryResult {
    let (operation, error) = match operation {
        Ok(operation) => (operation, None),
        Err(error) => (
            LibraryOperation {
                selected: None,
                message: "预设库操作失败；已刷新库内条目。".into(),
                workflow: None,
            },
            Some(format!("{}: {error}", error.kind())),
        ),
    };
    match entries {
        Ok(entries) => Ok(LibraryUpdate {
            root,
            entries,
            selected: operation.selected,
            message: operation.message,
            workflow: operation.workflow,
            error,
        }),
        Err(refresh) => {
            let refresh = format!("{}: {refresh}", refresh.kind());
            Err(match error {
                Some(error) => format!("{error}\n刷新预设库也失败：{refresh}"),
                None => format!("{} 刷新预设库失败：{refresh}", operation.message),
            })
        }
    }
}

fn library_update(
    library: &PresetLibrary,
    selected: Option<String>,
    message: String,
    workflow: Option<Workflow>,
) -> LibraryResult {
    merge_library_result(
        library.root().to_path_buf(),
        Ok(LibraryOperation {
            selected,
            message,
            workflow,
        }),
        library.list(),
    )
}

impl Desktop {
    pub(super) fn load_library_document(&mut self, name: String) {
        self.library.submit(LibraryCommand::Load(name));
    }
    pub(super) fn poll_library(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let result = match self.library.events.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                if self.library.busy {
                    self.library.busy = false;
                    self.library.error = Some("预设库服务已退出。".into());
                    return true;
                }
                return false;
            }
        };
        self.library.busy = false;
        match result {
            Ok(update) => {
                let old = selected(&self.library.picker, cx);
                let name = update
                    .selected
                    .or_else(|| {
                        update
                            .entries
                            .iter()
                            .any(|entry| entry.name == old)
                            .then_some(old)
                    })
                    .or_else(|| update.entries.first().map(|entry| entry.name.clone()))
                    .unwrap_or_default();
                let items: Vec<PickerItem> = update
                    .entries
                    .iter()
                    .map(|entry| {
                        PickerItem::new(
                            &entry.name,
                            if entry.diagnostic.is_some() {
                                format!("{} · 无法加载", entry.name)
                            } else {
                                entry.name.clone()
                            },
                        )
                    })
                    .collect();
                self.library.picker.update(cx, |state, cx| {
                    state.set_items(SearchableVec::new(items), window, cx);
                    state.set_selected_value(&name, window, cx);
                });
                self.library.root = Some(update.root);
                self.library.entries = update.entries;
                self.library.message = update.message;
                self.library.error = update.error;
                if let Some(workflow) = update.workflow {
                    match self.apply_workflow(workflow, window, cx) {
                        Ok(()) => {
                            self.document.file = None;
                            self.document.baseline = self
                                .workflow(cx)
                                .ok()
                                .and_then(|workflow| document::workflow_baseline(&workflow));
                            self.status = format!("已加载预设：{}", self.workflow_name);
                            self.error = None;
                        }
                        Err(error) => self.library.error = Some(error),
                    }
                }
            }
            Err(error) => self.library.error = Some(error),
        }
        true
    }
    fn library_action(&mut self, action: &'static str, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        let entry = self.library.selected(cx).map(|entry| entry.name.clone());
        let name = self.library.name.read(cx).value().to_string();
        let command = match action {
            "refresh" => Some(LibraryCommand::Refresh),
            "create" => match self.workflow(cx) {
                Ok(workflow) => Some(LibraryCommand::Create { name, workflow }),
                Err(error) => {
                    self.library.error = Some(error);
                    None
                }
            },
            "load" => {
                if let Some(name) = entry {
                    if self.document_dirty(cx) {
                        self.document.pending = Some(document::DocumentAction::Library(name));
                        cx.notify();
                        return;
                    }
                    Some(LibraryCommand::Load(name))
                } else {
                    None
                }
            }
            "rename" => entry.map(|entry| LibraryCommand::Rename {
                name: entry,
                new_name: name,
            }),
            "delete" => entry.and_then(|name| {
                if self.library.delete_pending.as_ref() == Some(&name) {
                    Some(LibraryCommand::Delete(name))
                } else {
                    self.library.delete_pending = Some(name);
                    None
                }
            }),
            _ => None,
        };
        if let Some(command) = command {
            self.library.submit(command);
        }
        cx.notify();
    }
    fn library_file_dialog(&mut self, export: bool, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        let name = if export {
            let Some(entry) = self.library.selected(cx) else {
                return;
            };
            entry.name.clone()
        } else {
            self.library.name.read(cx).value().to_string()
        };
        self.dialog_pending = true;
        cx.notify();
        if export {
            let prompt = cx.prompt_for_new_path(
                &std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                Some(&format!("{name}.json")),
            );
            cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let mut cx = cx.clone();
                async move {
                    let result = prompt.await;
                    let _ = this.update(&mut cx, |this, cx| {
                        this.dialog_pending = false;
                        match result {
                            Ok(Ok(Some(path))) => {
                                this.library.submit(LibraryCommand::Export { name, path })
                            }
                            Ok(Ok(None)) => {}
                            Ok(Err(error)) => {
                                this.library.error = Some(format!("无法导出预设：{error}"))
                            }
                            Err(error) => {
                                this.library.error = Some(format!("预设对话框已断开：{error}"))
                            }
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
        } else {
            let prompt = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("导入工作流到应用预设库".into()),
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
                                    let name = if name.trim().is_empty() {
                                        path.file_stem()
                                            .and_then(|stem| stem.to_str())
                                            .unwrap_or("导入预设")
                                            .to_string()
                                    } else {
                                        name
                                    };
                                    this.library.submit(LibraryCommand::Import { name, path });
                                }
                            }
                            Ok(Ok(None)) => {}
                            Ok(Err(error)) => {
                                this.library.error = Some(format!("无法导入预设：{error}"))
                            }
                            Err(error) => {
                                this.library.error = Some(format!("预设对话框已断开：{error}"))
                            }
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }
    pub(super) fn library_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = self.idle();
        let entry = self.library.selected(cx);
        let has_entry = entry.is_some();
        let can_load = entry.is_some_and(|entry| entry.diagnostic.is_none());
        let error = self.library.error.clone().or_else(|| {
            entry
                .and_then(|entry| entry.diagnostic.as_ref())
                .map(|diagnostic| format!("{}: {}", diagnostic.kind, diagnostic.message))
        });
        div()
            .v_flex()
            .gap_2()
            .child(label("应用预设库"))
            .child(select_control(
                &self.library.picker,
                "库内预设",
                idle && !self.library.entries.is_empty(),
            ))
            .child(
                Input::new(&self.library.name)
                    .disabled(!idle)
                    .aria_label("新建或重命名的预设名称")
                    .w_full(),
            )
            .child(
                div()
                    .h_flex()
                    .gap_1()
                    .child(button(
                        "library-load",
                        "加载",
                        idle && can_load,
                        false,
                        cx.listener(|this, _, _, cx| this.library_action("load", cx)),
                    ))
                    .child(button(
                        "library-create",
                        "新建",
                        idle && self.configuration_error(cx).is_none(),
                        false,
                        cx.listener(|this, _, _, cx| this.library_action("create", cx)),
                    ))
                    .child(button(
                        "library-refresh",
                        "刷新",
                        idle,
                        false,
                        cx.listener(|this, _, _, cx| this.library_action("refresh", cx)),
                    )),
            )
            .child(
                div()
                    .h_flex()
                    .gap_1()
                    .child(button(
                        "library-rename",
                        "重命名",
                        idle && has_entry,
                        false,
                        cx.listener(|this, _, _, cx| this.library_action("rename", cx)),
                    ))
                    .child(button(
                        "library-delete",
                        if self.library.delete_pending.is_some() {
                            "确认删除"
                        } else {
                            "删除"
                        },
                        idle && has_entry,
                        false,
                        cx.listener(|this, _, _, cx| this.library_action("delete", cx)),
                    )),
            )
            .child(
                div()
                    .h_flex()
                    .gap_1()
                    .child(button(
                        "library-import",
                        "导入…",
                        idle,
                        false,
                        cx.listener(|this, _, _, cx| this.library_file_dialog(false, cx)),
                    ))
                    .child(button(
                        "library-export",
                        "导出…",
                        idle && can_load,
                        false,
                        cx.listener(|this, _, _, cx| this.library_file_dialog(true, cx)),
                    )),
            )
            .child(note(self.library.message.clone(), MUTED))
            .when_some(self.library.delete_pending.as_ref(), |panel, name| {
                panel.child(note(format!("再次点击确认删除库内预设「{name}」。"), AMBER))
            })
            .when_some(error, |panel, error| panel.child(note(error, RED)))
            .when_some(self.library.root.as_ref(), |panel, root| {
                panel.child(note(root.display().to_string(), MUTED))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{LibraryOperation, merge_library_result};
    use imag2_app::{Error, ErrorKind, PresetEntry, Workflow};
    use std::path::PathBuf;

    fn entry(name: &str) -> PresetEntry {
        PresetEntry {
            name: name.into(),
            path: PathBuf::from(format!("library/{name}.json")),
            workflow_name: Some("unchanged workflow".into()),
            diagnostic: None,
        }
    }

    #[test]
    fn rename_failure_keeps_refreshed_original_and_copy_with_the_original_error() {
        let message = "preset copied to library/new.json but could not remove library/old.json: access denied";
        let update = merge_library_result(
            PathBuf::from("library"),
            Err(Error::coded(ErrorKind::Io, message)),
            Ok(vec![entry("old"), entry("new")]),
        )
        .unwrap_or_else(|error| panic!("refresh should remain usable: {error}"));
        assert_eq!(
            update
                .entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["old", "new"]
        );
        assert_eq!(
            update.error.as_deref(),
            Some(format!("io: {message}").as_str())
        );
        assert!(update.message.contains("已刷新"));
        assert!(update.selected.is_none());
        assert!(
            update.workflow.is_none(),
            "an unsuccessful operation must not replace the editor"
        );
    }

    #[test]
    fn refresh_failure_does_not_hide_the_original_operation_error() {
        let result = merge_library_result(
            PathBuf::from("library"),
            Err(Error::coded(ErrorKind::Io, "rename source removal failed")),
            Err(Error::coded(
                ErrorKind::SourceUnreadable,
                "directory became unreadable",
            )),
        );
        let error = result.err().expect("both errors must be reported");
        assert!(error.starts_with("io: rename source removal failed"));
        assert!(error.contains("source_unreadable: directory became unreadable"));
    }

    #[test]
    fn successful_load_retains_its_workflow_branch_id_and_clears_the_operation_error() {
        let mut workflow = Workflow::example();
        workflow.nodes[2].id = "original_branch_42".into();
        let update = merge_library_result(
            PathBuf::from("library"),
            Ok(LibraryOperation {
                selected: Some("chosen".into()),
                message: "loaded".into(),
                workflow: Some(workflow),
            }),
            Ok(vec![entry("chosen")]),
        )
        .unwrap_or_else(|error| panic!("load should succeed: {error}"));
        assert_eq!(update.selected.as_deref(), Some("chosen"));
        assert!(update.error.is_none());
        let workflow = update
            .workflow
            .expect("successful load retains its document");
        assert_eq!(workflow.nodes[2].id, "original_branch_42");
        assert_eq!(
            imag2_engine::compile_workflow(&workflow).unwrap().branches[0].id,
            "original_branch_42"
        );
    }
}
