//! Extracted modal dialogs for the File Manager page.

use dioxus::prelude::*;

use crate::components::fs_pane::{BatchState, UiState};
use crate::components::icons::{Icon, IconKind};

#[component]
pub(super) fn FilesBatchRenameModal(
    batch: BatchState,
    mut ui: Signal<UiState>,
    append_template: Callback<&'static str>,
    preview_now: Callback<()>,
    apply_batch: Callback<()>,
) -> Element {
    let chip_name = "{name}";
    let chip_n = "{n}";
    let chip_n3 = "{n:03}";
    let chip_date = "{date}";
    let chip_ext = "{ext}";
    let pattern_hint = "e.g. IMG_{n:03}_{date}";
    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| {
                let busy = ui.peek().batch.as_ref().map(|b| b.busy).unwrap_or(false);
                if !busy {
                    ui.write().batch = None;
                }
            },
            div {
                class: "modal-dialog fs-modal fs-batch-modal",
                onclick: move |e| e.stop_propagation(),
                onkeydown: move |e: KeyboardEvent| {
                    e.stop_propagation();
                    if e.key() == Key::Escape {
                        let busy = ui
                            .peek()
                            .batch
                            .as_ref()
                            .map(|b| b.busy)
                            .unwrap_or(false);
                        if !busy {
                            ui.write().batch = None;
                        }
                    }
                },
                div { class: "modal-header",
                    h3 { "Batch Rename" }
                    span { class: "fs-batch-count", "{batch.paths.len()} item(s)" }
                    button {
                        class: "icon-button sm",
                        r#type: "button",
                        disabled: batch.busy,
                        onclick: move |_| ui.write().batch = None,
                        Icon { kind: IconKind::Close, size: 16 }
                    }
                }
                div { class: "modal-body fs-batch-body",
                    div { class: "fs-batch-form",
                        div { class: "fs-batch-field fs-batch-field-wide",
                            label { "Pattern" }
                            input {
                                class: "input",
                                r#type: "text",
                                spellcheck: "false",
                                autocomplete: "off",
                                placeholder: "{pattern_hint}",
                                value: "{batch.pattern}",
                                oninput: move |e| {
                                    let val = e.value();
                                    if let Some(b) = ui.write().batch.as_mut() {
                                        b.pattern = val;
                                    }
                                    preview_now.call(());
                                },
                            }
                            div { class: "fs-batch-chips",
                                button {
                                    class: "fs-chip",
                                    r#type: "button",
                                    title: "Original file name without extension",
                                    onclick: move |_| append_template.call("{name}"),
                                    "{chip_name}"
                                }
                                button {
                                    class: "fs-chip",
                                    r#type: "button",
                                    title: "Sequential number",
                                    onclick: move |_| append_template.call("{n}"),
                                    "{chip_n}"
                                }
                                button {
                                    class: "fs-chip",
                                    r#type: "button",
                                    title: "Zero-padded sequential number (3 digits)",
                                    onclick: move |_| append_template.call("{n:03}"),
                                    "{chip_n3}"
                                }
                                button {
                                    class: "fs-chip",
                                    r#type: "button",
                                    title: "Date (YYYY-MM-DD)",
                                    onclick: move |_| append_template.call("{date}"),
                                    "{chip_date}"
                                }
                                button {
                                    class: "fs-chip",
                                    r#type: "button",
                                    title: "File extension (without dot)",
                                    onclick: move |_| append_template.call("{ext}"),
                                    "{chip_ext}"
                                }
                            }
                        }
                        div { class: "fs-batch-field",
                            label { "Find" }
                            input {
                                class: "input",
                                r#type: "text",
                                spellcheck: "false",
                                autocomplete: "off",
                                placeholder: "Text or regex to find",
                                value: "{batch.find}",
                                oninput: move |e| {
                                    let val = e.value();
                                    if let Some(b) = ui.write().batch.as_mut() {
                                        b.find = val;
                                    }
                                    preview_now.call(());
                                },
                            }
                        }
                        div { class: "fs-batch-field",
                            label { "Replace with" }
                            input {
                                class: "input",
                                r#type: "text",
                                spellcheck: "false",
                                autocomplete: "off",
                                placeholder: "Replacement",
                                value: "{batch.replace}",
                                oninput: move |e| {
                                    let val = e.value();
                                    if let Some(b) = ui.write().batch.as_mut() {
                                        b.replace = val;
                                    }
                                    preview_now.call(());
                                },
                            }
                        }
                        div { class: "fs-batch-field",
                            label { "Case" }
                            select {
                                class: "input",
                                value: "{batch.case}",
                                onchange: move |e| {
                                    let val = e.value();
                                    if let Some(b) = ui.write().batch.as_mut() {
                                        b.case = val;
                                    }
                                    preview_now.call(());
                                },
                                option { value: "none", "No change" }
                                option { value: "lower", "lowercase" }
                                option { value: "upper", "UPPERCASE" }
                                option { value: "title", "Title Case" }
                            }
                        }
                        div { class: "fs-batch-field fs-batch-inline",
                            label { class: "fs-batch-check",
                                input {
                                    r#type: "checkbox",
                                    checked: batch.use_regex,
                                    onchange: move |e| {
                                        let val = e.checked();
                                        if let Some(b) = ui.write().batch.as_mut() {
                                            b.use_regex = val;
                                        }
                                        preview_now.call(());
                                    },
                                }
                                span { "Use regular expression" }
                            }
                        }
                        div { class: "fs-batch-field fs-batch-num",
                            label { "Start" }
                            input {
                                class: "input",
                                r#type: "number",
                                value: "{batch.start}",
                                oninput: move |e| {
                                    let val = e.value().parse::<i64>().unwrap_or(1);
                                    if let Some(b) = ui.write().batch.as_mut() {
                                        b.start = val;
                                    }
                                    preview_now.call(());
                                },
                            }
                        }
                        div { class: "fs-batch-field fs-batch-num",
                            label { "Step" }
                            input {
                                class: "input",
                                r#type: "number",
                                value: "{batch.step}",
                                oninput: move |e| {
                                    let val = e.value().parse::<i64>().unwrap_or(1);
                                    if let Some(b) = ui.write().batch.as_mut() {
                                        b.step = val;
                                    }
                                    preview_now.call(());
                                },
                            }
                        }
                        div { class: "fs-batch-field",
                            label { "Date (YYYY-MM-DD, blank = today)" }
                            input {
                                class: "input",
                                r#type: "date",
                                value: "{batch.date}",
                                oninput: move |e| {
                                    let val = e.value();
                                    if let Some(b) = ui.write().batch.as_mut() {
                                        b.date = val;
                                    }
                                    preview_now.call(());
                                },
                            }
                        }
                    }
                    div { class: "fs-batch-status",
                        if batch.previewing {
                            span { class: "fs-batch-previewing", "Updating preview…" }
                        } else if let Some(err) = batch.preview_error.clone() {
                            span { class: "fs-batch-err", "{err}" }
                        } else if let Some(preview) = batch.preview.clone() {
                            span { class: "fs-batch-summary",
                                "{preview.changed_count} will be renamed · {preview.error_count} error(s)"
                            }
                        } else {
                            span { class: "fs-batch-previewing", "Preview will appear here…" }
                        }
                    }
                    if let Some(preview) = batch.preview.clone() {
                        div { class: "fs-batch-preview",
                            for item in preview.items.iter().take(250) {
                                {
                                    let row_cls = if item.error.is_some() {
                                        "fs-batch-row err"
                                    } else if item.changed {
                                        "fs-batch-row changed"
                                    } else {
                                        "fs-batch-row"
                                    };
                                    rsx! {
                                        div { key: "{item.path}", class: "{row_cls}",
                                            span { class: "fs-batch-old", title: "{item.old_name}", "{item.old_name}" }
                                            span { class: "fs-batch-arrow", "→" }
                                            span { class: "fs-batch-new", title: "{item.new_name}", "{item.new_name}" }
                                            if let Some(err) = item.error.clone() {
                                                span { class: "fs-batch-err", "{err}" }
                                            }
                                        }
                                    }
                                }
                            }
                            if preview.items.len() > 250 {
                                div { class: "fs-batch-more",
                                    "… and {preview.items.len() - 250} more item(s)"
                                }
                            }
                        }
                    }
                    if let Some(err) = batch.error.clone() {
                        div { class: "fs-modal-error", "{err}" }
                    }
                }
                div { class: "modal-footer",
                    button {
                        class: "btn-secondary",
                        r#type: "button",
                        disabled: batch.busy,
                        onclick: move |_| ui.write().batch = None,
                        "Cancel"
                    }
                    button {
                        class: "btn-primary",
                        r#type: "button",
                        disabled: batch.busy || batch.previewing || !batch.preview.as_ref().map(|p| p.can_apply).unwrap_or(false),
                        onclick: move |_| apply_batch.call(()),
                        if batch.busy { "Renaming…" } else { "Apply Rename" }
                    }
                }
            }
        }
    }
}
