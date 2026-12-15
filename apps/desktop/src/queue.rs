//! Queue actions preserve each real attempt report rather than inventing aggregate timings.
use super::*;

pub(super) fn failed_job_id(rows: &[QueueRow], selected: Option<usize>) -> Option<usize> {
    selected
        .and_then(|index| rows.get(index))
        .filter(|row| row.state == JobState::Failed)
        .map(|row| row.id)
}

impl Desktop {
    pub(super) fn retry_selected(&mut self, cx: &mut Context<Self>) {
        if !self.idle() || self.reports.is_empty() {
            return;
        }
        let Some(job_id) = failed_job_id(&self.queue, self.selected_job) else {
            return;
        };
        self.error = None;
        self.retry_active = true;
        self.show_report = false;
        self.status = format!("正在按原始配置重试任务 {job_id}；其余任务保留。");
        let cancel = CancellationToken::default();
        self.cancel = Some(cancel.clone());
        self.cancel_requested = false;
        self.submit(Command::Retry { job_id, cancel }, Phase::Running, cx);
    }

    fn select_report(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.reports.is_empty() {
            return;
        }
        self.report_index = self
            .report_index
            .saturating_add_signed(delta)
            .min(self.reports.len() - 1);
        self.report = self.reports.get(self.report_index).cloned();
        cx.notify();
    }

    fn copy_report(&mut self, cx: &mut Context<Self>) {
        if let Some(report) = &self.report {
            match serde_json::to_string_pretty(report) {
                Ok(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    self.status = format!("已复制第 {} 次报告 JSON。", self.report_index + 1);
                }
                Err(error) => self.error = Some(format!("无法序列化报告：{error}")),
            }
            cx.notify();
        }
    }

    pub(super) fn queue_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected_job.and_then(|index| self.queue.get(index));
        let directory = selected
            .and_then(|row| row.output.parent())
            .map(std::path::Path::to_path_buf);
        let error_text = selected
            .filter(|row| row.state == JobState::Failed)
            .map(|row| {
                format!(
                    "任务 {} · {}\n输入：{}\n输出：{}\n{}",
                    row.id,
                    row.branch,
                    row.source.display(),
                    row.output.display(),
                    row.detail
                )
            });
        div().v_flex().gap_2()
            .child(div().h_flex().flex_wrap().gap_2()
                .child(button("retry-job", "重试选中失败项", self.idle() && !self.reports.is_empty() && failed_job_id(&self.queue,self.selected_job).is_some(), false,
                    cx.listener(|this,_,_,cx| this.retry_selected(cx))))
                .child(button("open-job-directory", "打开输出目录", directory.is_some(), false,
                    cx.listener(move |this,_,_,cx| {
                        if let Some(path) = &directory {
                            cx.open_with_system(path);
                            this.status = format!("已请求系统打开目录：{}",path.display());
                            cx.notify();
                        }
                    })))
                .child(button("copy-job-error", "复制失败原因", error_text.is_some(), false,
                    cx.listener(move |this,_,_,cx| {
                        if let Some(text) = &error_text {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            this.status = "已复制选中任务的失败原因。".into();
                            cx.notify();
                        }
                    }))))
            .child(note("重试使用原任务配置、输入序号和输出路径，并重新检查源文件；只允许失败项。修改设置后请开始新批次。", MUTED))
    }

    pub(super) fn report_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_report = self.report.is_some();
        div().v_flex().gap_2().child(
            div()
                .h_flex()
                .flex_wrap()
                .gap_2()
                .child(button(
                    "view-report",
                    if self.show_report {
                        "收起报告"
                    } else {
                        "查看报告 JSON"
                    },
                    has_report,
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.show_report = !this.show_report;
                        cx.notify();
                    }),
                ))
                .child(button(
                    "copy-report",
                    "复制报告 JSON",
                    has_report,
                    false,
                    cx.listener(|this, _, _, cx| this.copy_report(cx)),
                ))
                .child(button(
                    "previous-report",
                    "上一份",
                    self.report_index > 0,
                    false,
                    cx.listener(|this, _, _, cx| this.select_report(-1, cx)),
                ))
                .child(button(
                    "next-report",
                    "下一份",
                    self.report_index + 1 < self.reports.len(),
                    false,
                    cx.listener(|this, _, _, cx| this.select_report(1, cx)),
                ))
                .child(note(
                    if has_report {
                        format!(
                            "第 {} / {} 份 · 原批次和各次重试分别记录",
                            self.report_index + 1,
                            self.reports.len()
                        )
                    } else {
                        "完成批次后可查看报告".into()
                    },
                    MUTED,
                )),
        )
    }

    pub(super) fn report_view(&self) -> impl IntoElement {
        let text = self
            .report
            .as_ref()
            .map(|report| {
                let preview = serde_json::json!({
                    "preview_only": report.jobs.len() > 20,
                    "note": "窗口最多显示前 20 项；复制或保存可取得完整原始 BatchReport。",
                    "summary": report.summary,
                    "elapsed_ms": report.elapsed_ms,
                    "peak_memory_bytes": report.peak_memory_bytes,
                    "callback_panics": report.callback_panics,
                    "jobs": report.jobs.iter().take(20).collect::<Vec<_>>()
                });
                serde_json::to_string_pretty(&preview).unwrap_or_default()
            })
            .unwrap_or_default();
        div()
            .id("report-json-view")
            .h(px(240.))
            .w_full()
            .overflow_y_scrollbar()
            .p_3()
            .bg(rgb(BG))
            .text_xs()
            .child(text)
    }
}

#[cfg(test)]
mod tests {
    use super::{JobState, QueueRow, failed_job_id};
    #[test]
    fn retry_uses_stable_job_id_and_only_failed_rows() {
        let row = |id, state| QueueRow {
            id,
            source: "source.png".into(),
            output: "result.png".into(),
            branch: "out".into(),
            backend: "raster".into(),
            state,
            detail: String::new(),
        };
        let rows = vec![
            row(42, JobState::Succeeded),
            row(137, JobState::Failed),
            row(256, JobState::Cancelled),
            row(500, JobState::Skipped),
        ];
        assert_eq!(failed_job_id(&rows, Some(1)), Some(137));
        for selected in [None, Some(0), Some(2), Some(3), Some(4)] {
            assert_eq!(failed_job_id(&rows, selected), None);
        }
    }
}
