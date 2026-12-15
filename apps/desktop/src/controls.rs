//! Reusable GPUI controls for the desktop's typed form descriptors.
use super::*;
use crate::forms::FieldSpec;
use gpui_kit::component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};
use imag2_app::vips::Arg;
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
pub struct PickerItem {
    pub value: String,
    pub title: SharedString,
}
impl PickerItem {
    pub fn new(value: impl Into<String>, title: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            title: title.into(),
        }
    }
}
impl SelectItem for PickerItem {
    type Value = String;
    fn title(&self) -> SharedString {
        self.title.clone()
    }
    fn value(&self) -> &String {
        &self.value
    }
    fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        self.title.to_lowercase().contains(&query) || self.value.to_lowercase().contains(&query)
    }
}
pub type PickerState = SelectState<SearchableVec<PickerItem>>;
pub type PickerEvent = SelectEvent<SearchableVec<PickerItem>>;
pub fn picker(
    items: Vec<PickerItem>,
    selected: &str,
    searchable: bool,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) -> Entity<PickerState> {
    let index = items
        .iter()
        .position(|item| item.value == selected)
        .map(IndexPath::new);
    cx.new(|cx| {
        SelectState::new(SearchableVec::new(items), index, window, cx).searchable(searchable)
    })
}
pub fn selected(picker: &Entity<PickerState>, cx: &gpui_kit::App) -> String {
    picker
        .read(cx)
        .selected_value()
        .cloned()
        .unwrap_or_default()
}
pub fn select_control(
    state: &Entity<PickerState>,
    title: &'static str,
    enabled: bool,
) -> impl IntoElement {
    Select::new(state)
        .accessibility_label(title)
        .placeholder(title)
        .search_placeholder("搜索名称…")
        .disabled(!enabled)
        .w_full()
}

pub enum FieldControl {
    Text(Entity<InputState>),
    Choice(Entity<PickerState>),
}
pub struct FormField {
    pub spec: FieldSpec,
    pub control: FieldControl,
}
pub struct FormEditor {
    pub fields: Vec<FormField>,
    advanced: Rc<Cell<bool>>,
    _subscriptions: Vec<Subscription>,
}
impl FormEditor {
    pub fn new(
        specs: Vec<FieldSpec>,
        values: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Self {
        assert_eq!(
            specs.len(),
            values.len(),
            "typed form descriptor/value mismatch"
        );
        let mut subscriptions = Vec::new();
        let expanded = specs
            .iter()
            .zip(&values)
            .any(|(spec, value)| spec.advanced && !value.is_empty());
        let fields = specs
            .iter()
            .zip(values)
            .map(|(&spec, value)| {
                let items = field_choices(&spec, &value);
                let control = if items.is_empty() {
                    let input = text_input(&value, spec.hint, window, cx);
                    subscriptions.push(cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.edited(cx);
                        }
                    }));
                    FieldControl::Text(input)
                } else {
                    let searchable = items.len() > 8;
                    let select = picker(items, &value, searchable, window, cx);
                    subscriptions.push(
                        cx.subscribe(&select, |this, _, _: &PickerEvent, cx| this.edited(cx)),
                    );
                    FieldControl::Choice(select)
                };
                FormField { spec, control }
            })
            .collect();
        Self {
            fields,
            advanced: Rc::new(Cell::new(expanded)),
            _subscriptions: subscriptions,
        }
    }
    pub fn values(&self, cx: &gpui_kit::App) -> Vec<String> {
        self.fields
            .iter()
            .map(|field| match &field.control {
                FieldControl::Text(input) => input.read(cx).value().to_string(),
                FieldControl::Choice(select) => selected(select, cx),
            })
            .collect()
    }
    pub fn render(
        &self,
        enabled: bool,
        id: impl Into<ElementId>,
        cx: &mut Context<Desktop>,
    ) -> Div {
        let count = self
            .fields
            .iter()
            .filter(|field| field.spec.advanced)
            .count();
        let advanced = self.advanced.clone();
        let open = advanced.get();
        div()
            .v_flex()
            .w_full()
            .flex_shrink_0()
            .gap_3()
            .when(self.fields.is_empty(), |view| {
                view.child(note("无需设置参数。", MUTED))
            })
            .when(
                self.fields
                    .iter()
                    .any(|field| field.spec.arg.is_some_and(|arg| !arg.required)),
                |view| view.child(note("可选项留空使用默认值。", MUTED)),
            )
            .when(count < self.fields.len(), |form| {
                form.child(self.group(false, enabled))
            })
            .when(count > 0, |form| {
                form.child(button(
                    id,
                    format!("{} 高级参数 · {count} 项", if open { "▾" } else { "▸" }),
                    true,
                    false,
                    cx.listener(move |_, _, _, cx| {
                        advanced.set(!advanced.get());
                        cx.notify();
                    }),
                ))
            })
            .when(open, |form| form.child(self.group(true, enabled)))
    }
    fn group(&self, advanced: bool, enabled: bool) -> Div {
        div().h_flex().items_start().flex_wrap().gap_3().children(
            self.fields
                .iter()
                .filter(|field| field.spec.advanced == advanced)
                .map(|field| {
                    let title = field
                        .spec
                        .arg
                        .map_or(field.spec.label, |arg| arg.label.as_str());
                    let control = match &field.control {
                        FieldControl::Text(input) => Input::new(input)
                            .disabled(!enabled)
                            .aria_label(title)
                            .w_full()
                            .into_any_element(),
                        FieldControl::Choice(select) => {
                            select_control(select, title, enabled).into_any_element()
                        }
                    };
                    div()
                        .v_flex()
                        .gap_1()
                        .flex_1()
                        .min_w(px(if field.spec.arg.is_some() { 210. } else { 160. }))
                        .max_w(px(if field.spec.arg.is_some() { 440. } else { 300. }))
                        .child(match field.spec.arg {
                            Some(arg) => {
                                note(field_label(arg), if arg.required { ACCENT } else { TEXT })
                            }
                            None => label(field.spec.label),
                        })
                        .child(control)
                        .when_some(field.spec.arg, |view, arg| {
                            let help = field_help(arg);
                            view.when(!help.is_empty(), |view| view.child(note(help, MUTED)))
                        })
                        .when(
                            field.spec.arg.is_none() && !field.spec.hint.is_empty(),
                            |field_view| field_view.child(note(field.spec.hint, MUTED)),
                        )
                }),
        )
    }
}

pub(super) fn field_choices(spec: &FieldSpec, value: &str) -> Vec<PickerItem> {
    let Some(arg) = spec.arg else {
        return spec
            .choices
            .iter()
            .map(|choice| PickerItem::new(choice.value, choice.label))
            .collect();
    };
    let mut items = match arg.ty.as_str() {
        "bool" => vec![
            PickerItem::new("true", "开启"),
            PickerItem::new("false", "关闭"),
        ],
        "string" if arg.name == "separator" => vec![
            PickerItem::new(",", "逗号 ,"),
            PickerItem::new(";", "分号 ;"),
            PickerItem::new("\t", "制表符"),
            PickerItem::new(" ", "空格"),
            PickerItem::new("|", "竖线 |"),
        ],
        "enum" | "interpolate" | "string" | "int" if !arg.choices.is_empty() => arg
            .choices
            .iter()
            .map(|v| PickerItem::new(v, choice_label(v)))
            .collect(),
        _ => return vec![],
    };
    if !arg.required {
        let title = if arg.default.is_empty() {
            "默认".into()
        } else {
            let value = items
                .iter()
                .find(|item| item.value == arg.default)
                .map_or(arg.default.as_str(), |item| item.title.as_ref());
            format!("默认 · {value}")
        };
        items.insert(0, PickerItem::new("", title));
    }
    // Never lose a loaded value just because the dropdown does not list its spelling.
    if !value.is_empty() && !items.iter().any(|item| item.value == value) {
        items.push(PickerItem::new(value, value.to_string()));
    }
    items
}

fn choice_label(value: &str) -> String {
    let label = match value {
        "nearest" => "最近邻",
        "bilinear" => "双线性",
        "bicubic" => "双三次",
        "linear" => "线性",
        "cubic" => "三次",
        "auto" => "自动",
        "none" => "无",
        "off" => "关闭",
        "on" => "开启",
        "horizontal" => "水平",
        "vertical" => "垂直",
        "error" => "错误",
        "warning" => "警告",
        "truncated" => "文件截断",
        "centre" => "居中",
        "low" => "低",
        "high" => "高",
        "black" => "黑色",
        "white" => "白色",
        _ => return value.to_owned(),
    };
    format!("{label} · {value}")
}

fn field_label(arg: &Arg) -> String {
    let label = if arg.label == arg.name {
        arg.name.clone()
    } else {
        format!("{} · {}", arg.label, arg.name)
    };
    if arg.required {
        format!("{label} · 必填")
    } else {
        label
    }
}

pub(super) fn field_help(arg: &Arg) -> String {
    let ty = match arg.ty.as_str() {
        "image" => "$in 当前图 / $source 原图 / 矩阵 1,2;3,4",
        "images" => "用 | 分隔图像，如 $in|$source 或 1,2;3,4|$in",
        "ints" => "整数数组，用逗号分隔",
        "doubles" => "数值数组，用逗号分隔",
        "flags" => "多个选项用 | 分隔",
        "int" | "uint64" => "整数",
        "double" => "数值",
        "string" => "文本",
        _ => "",
    };
    let hint = match arg.name.as_str() {
        "effort" => "数值越大，编码通常越慢",
        "page" if arg.label == "起始页" => "从 0 开始计数",
        "background" => "例如白色为 255,255,255",
        "separator" => "选择各列之间的分隔符",
        _ if arg.label == arg.name || !arg.description.is_ascii() => arg.description.as_str(),
        _ => "",
    };
    let mut parts = vec![hint.to_string(), ty.to_string()];
    if let (Some(min), Some(max)) = (arg.min, arg.max) {
        let short = |n: f64| {
            if n.abs() > 1e10 {
                format!("{n:e}")
            } else {
                n.to_string()
            }
        };
        parts.push(format!("{} 至 {}", short(min), short(max)));
    }
    if !arg.required
        && !arg.default.is_empty()
        && !matches!(arg.ty.as_str(), "bool" | "enum" | "interpolate")
        && arg.choices.is_empty()
        && arg.name != "separator"
    {
        parts.push(format!("默认 {}", arg.default));
    }
    if arg.ty == "flags" {
        parts.push(arg.choices.join(" / "));
    }
    parts.retain(|part| !part.is_empty());
    parts.join(" · ")
}
