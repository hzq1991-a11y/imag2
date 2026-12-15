//! Catalog browsers and branch-scoped libvips controls.
use super::*;
use imag2_app::vips::{self, Spec};

pub(super) const ALL: &str = "all";
const COMMON: &str = "common";
const HARDWARE: &str = "hardware";
const ARCHIVE: &str = "archive";
pub(super) const AUTO: &str = "auto";
const REQUIREMENTS: &str = "libvips 扩展请选自动或 libvips 后端。单帧 JPEG、PNG、WebP、普通 TIFF 可独立选择元数据与 ICC，具体文件和动作在预检时核对。其他原生输出请选择 Strip 和 Unmanaged。";

pub(super) fn validate_policy(
    format: OutputFormat,
    metadata: MetadataPolicy,
    color: ColorPolicy,
    backend: BackendPreference,
) -> std::result::Result<(), String> {
    if !matches!(backend, BackendPreference::Auto | BackendPreference::Vips)
        || (matches!(format, OutputFormat::Vips(name) if !vips::policy_saver(name))
            && (metadata != MetadataPolicy::Strip || color != ColorPolicy::Unmanaged))
    {
        return Err(REQUIREMENTS.into());
    }
    Ok(())
}

fn catalog(kind: &str) -> impl Iterator<Item = &'static Spec> + '_ {
    vips::catalog().iter().filter(move |spec| spec.kind == kind)
}

pub(super) fn categories(kind: &str) -> Vec<PickerItem> {
    let mut items = Vec::new();
    let mut total = usize::from(kind == "load"); // Automatic detection is in the full list.
    let mut group = |key: &str, title: String, count: usize| {
        if count > 0 {
            total += count;
            items.push(PickerItem::new(key, format!("{title} · {count}")));
        }
    };
    match kind {
        "action" => {
            for category in OperationCategory::ALL {
                group(
                    category.key(),
                    format!("常用 · {}", category.label()),
                    action_items(category).len(),
                );
            }
        }
        "save" => {
            for (key, label) in [
                (COMMON, "常用像素编码"),
                (HARDWARE, "GPU 硬件编码"),
                (ARCHIVE, "字节重构与 DNG"),
            ] {
                group(
                    key,
                    label.into(),
                    OutputFormat::ALL
                        .into_iter()
                        .filter(|&f| output_group(f) == key)
                        .count(),
                );
            }
        }
        "load" => {}
        _ => return vec![],
    }
    let mut groups = BTreeMap::new();
    for spec in catalog(kind) {
        *groups.entry(spec.category.as_str()).or_insert(0) += 1;
    }
    for (category, count) in groups {
        group(category, format!("libvips · {category}"), count);
    }
    items.insert(0, PickerItem::new(ALL, format!("全部分类 · {total}")));
    items
}

pub(super) fn actions(category: &str) -> Vec<PickerItem> {
    let mut items: Vec<_> = OperationCategory::ALL
        .into_iter()
        .filter(|c| category == ALL || c.key() == category)
        .flat_map(action_items)
        .collect();
    items.extend(
        catalog("action")
            .filter(|spec| category == ALL || spec.category == category)
            .map(|spec| {
                PickerItem::new(
                    format!("vips:{}", spec.name),
                    format!("{} · {}", spec.label, spec.name),
                )
            }),
    );
    items
}

pub(super) fn action(key: &str) -> Option<OperationKind> {
    if let Some(name) = key.strip_prefix("vips:") {
        return vips::find(name)
            .filter(|s| s.kind == "action")
            .map(|s| OperationKind::Vips(&s.name));
    }
    OperationKind::ALL
        .into_iter()
        .find(|kind| kind.key() == key)
}

pub(super) fn loaders(category: &str) -> Vec<PickerItem> {
    let mut items = Vec::new();
    if category == ALL {
        items.push(PickerItem::new(AUTO, "自动识别 · 适合混合格式"));
    }
    items.extend(
        catalog("load")
            .filter(|spec| category == ALL || spec.category == category)
            .map(|spec| PickerItem::new(&spec.name, format!("{} · {}", spec.label, spec.name))),
    );
    items
}

pub(super) fn output_group(format: OutputFormat) -> &'static str {
    match format {
        OutputFormat::Vips(name) => &vips::find(name).unwrap().category,
        OutputFormat::Avif | OutputFormat::Heic => HARDWARE,
        format if format.reconstruction() => ARCHIVE,
        _ => COMMON,
    }
}

pub(super) fn formats(category: &str) -> Vec<PickerItem> {
    OutputFormat::ALL
        .into_iter()
        .filter(|&format| category == ALL || output_group(format) == category)
        .map(|format| {
            PickerItem::new(
                format.key(),
                format!("{} · .{}", format.label(), format.extension()),
            )
        })
        .chain(
            catalog("save")
                .filter(|spec| category == ALL || spec.category == category)
                .map(|spec| {
                    PickerItem::new(
                        &spec.name,
                        format!("{} · .{} · libvips", spec.label, spec.extension),
                    )
                }),
        )
        .collect()
}

/// Browsing a category does not change the workflow. No selection means the
/// active format/decoder belongs to another group, until a choice is confirmed.
pub(super) fn filter_picker(
    picker: &Entity<PickerState>,
    items: Vec<PickerItem>,
    active: &str,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) {
    picker.update(cx, |state, cx| {
        state.set_items(SearchableVec::new(items), window, cx);
        state.set_selected_value(&active.to_owned(), window, cx);
    });
    cx.notify();
}

pub(super) fn output(key: &str) -> Option<OutputFormat> {
    OutputFormat::ALL
        .into_iter()
        .find(|format| format.key() == key)
        .or_else(|| {
            vips::find(key)
                .filter(|s| s.kind == "save")
                .map(|s| OutputFormat::Vips(&s.name))
        })
}

pub(super) fn is_loader(op: &Operation) -> bool {
    matches!(op, Operation::Vips {name, ..} if vips::find(name).is_some_and(|spec| spec.kind == "load"))
}

pub(super) fn split_loader(
    mut operations: Vec<Operation>,
) -> std::result::Result<(Option<Operation>, Vec<Operation>), String> {
    let loader = operations
        .first()
        .is_some_and(is_loader)
        .then(|| operations.remove(0));
    if operations.iter().any(is_loader) {
        return Err("每个分支仅允许一个解码器，且必须位于动作链首位。".into());
    }
    Ok((loader, operations))
}

impl Desktop {
    pub(super) fn loader_key(&self) -> &'static str {
        self.loader
            .as_ref()
            .map_or(AUTO, |editor| editor.kind.key())
    }

    pub(super) fn sync_loader_picker(&self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.loader_key();
        let category = vips::find(key).map_or(ALL, |spec| spec.category.as_str());
        self.loader_category.update(cx, |state, cx| {
            state.set_selected_value(&category.to_owned(), window, cx)
        });
        filter_picker(&self.loader_picker, loaders(category), key, window, cx);
    }

    pub(super) fn uses_vips(&self) -> bool {
        self.loader.is_some()
            || matches!(self.format, OutputFormat::Vips(_))
            || self
                .operations
                .iter()
                .any(|op| matches!(op.kind, OperationKind::Vips(_)))
    }

    pub(super) fn choose_loader(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.idle() || self.loader_key() == key {
            return;
        }
        self.loader = if key == AUTO {
            None
        } else {
            let Some(spec) =
                vips::find(key).filter(|spec| spec.kind == "load" && !self.format.reconstruction())
            else {
                return;
            };
            Some(OperationEditor::new(
                OperationKind::Vips(&spec.name),
                OperationKind::Vips(&spec.name).default_operation(),
                window,
                cx,
            ))
        };
        self.error = None;
        self.edited(cx);
    }

    pub(super) fn loader_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = self.idle();
        let strict = self.format.reconstruction();
        div().v_flex().min_h_0().h_full().w(px(320.)).flex_shrink_0().overflow_y_scrollbar().bg(rgb(SURFACE)).p_3().gap_3().rounded_md()
            .child(note(format!("输入解码 · 分支 {}",self.export_id), ACCENT))
            .child(label("分类筛选"))
            .child(div().w_full().flex_shrink_0().child(select_control(&self.loader_category,"解码分类",idle && !strict)))
            .child(label("解码器 · 可搜索名称"))
            .child(div().w_full().flex_shrink_0().child(select_control(&self.loader_picker,"选择解码器…",idle && !strict)))
            .child(note(format!("当前使用 · {}", self.loader.as_ref().map_or("自动识别", |e| e.kind.label())), TEXT))
            .when(self.loader.is_some(), |panel|panel.child(button("auto-loader", "恢复自动识别",idle,strict,cx.listener(|this,_,window,cx|{
                this.choose_loader(AUTO,window,cx);
                this.sync_loader_picker(window,cx);
            }))))
            .when(strict, |panel| panel.child(note("字节重构、DNG 归档与恢复请使用自动识别。",AMBER)))
            .when(self.loader.is_none() && !strict, |panel| panel.child(note("混合格式建议自动识别。选择解码器后，本分支的所有文件都会使用它，参数随预设保存。",MUTED)))
            .when_some(self.loader.as_ref(), |panel, editor| panel
                .child(note(editor.kind.description(),MUTED))
                .child(note("此解码器用于整个分支。列表缩略图仍自动识别。",MUTED))
                .child(self.policy_hint())
                .child(editor.form.render(idle && !strict,"loader-options",cx))
                .when_some(editor.read(cx).err(), |panel, error|panel.child(note(error,RED))))
    }

    pub(super) fn loader_link(&self, cx: &mut Context<Self>) -> Div {
        let title = self
            .loader
            .as_ref()
            .map_or("自动识别", |editor| editor.kind.label());
        div()
            .h_flex()
            .gap_2()
            .items_center()
            .justify_between()
            .flex_wrap()
            .child(note(format!("输入解码 · {title}"), ACCENT))
            .child(button(
                "edit-loader",
                "在输入页修改",
                self.idle(),
                false,
                cx.listener(|this, _, _, cx| this.navigate(Tab::Input, cx)),
            ))
    }

    pub(super) fn policy_hint(&self) -> Div {
        let valid = validate_policy(
            self.format,
            self.pixel_metadata,
            self.pixel_color,
            self.backend,
        )
        .is_ok();
        note(REQUIREMENTS, if valid { MUTED } else { AMBER })
    }
}
