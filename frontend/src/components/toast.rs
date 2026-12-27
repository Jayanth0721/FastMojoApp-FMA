//! Toast notification context and viewport component.

use dioxus::prelude::*;

use crate::components::icons::{Icon, IconKind};

#[derive(Clone, Copy, PartialEq)]
pub enum ToastLevel {
    Success,
    Error,
    Info,
}

#[derive(Clone, PartialEq)]
pub struct ToastMessage {
    pub id: u64,
    pub level: ToastLevel,
    pub text: String,
}

const MAX_DIAG_LOGS: usize = 200;

#[derive(Clone, Copy)]
pub struct ToastState {
    items: Signal<Vec<ToastMessage>>,
    logs: Signal<Vec<ToastMessage>>,
    next_id: Signal<u64>,
}

impl ToastState {
    pub fn push(&mut self, level: ToastLevel, text: impl Into<String>) {
        let id = *self.next_id.read();
        self.next_id.set(id + 1);
        let msg = ToastMessage {
            id,
            level,
            text: text.into(),
        };
        let mut log_list = self.logs.write();
        log_list.push(msg.clone());
        if log_list.len() > MAX_DIAG_LOGS {
            let drain_count = log_list.len() - MAX_DIAG_LOGS;
            log_list.drain(0..drain_count);
        }
        drop(log_list);
        let mut list = self.items.write();
        list.push(msg);
        if list.len() > 4 {
            let drain_count = list.len() - 4;
            list.drain(0..drain_count);
        }
    }

    pub fn logs_snapshot(&self) -> Vec<ToastMessage> {
        self.logs.read().clone()
    }

    pub fn clear_logs(&mut self) {
        self.logs.write().clear();
    }

    pub fn success(&mut self, text: impl Into<String>) {
        self.push(ToastLevel::Success, text);
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.push(ToastLevel::Error, text);
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.push(ToastLevel::Info, text);
    }

    pub fn dismiss(&mut self, id: u64) {
        self.items.write().retain(|item| item.id != id);
    }
}

pub fn provide_toast_state() {
    let items = use_signal(Vec::<ToastMessage>::new);
    let logs = use_signal(Vec::<ToastMessage>::new);
    let next_id = use_signal(|| 1u64);
    use_context_provider(|| ToastState { items, logs, next_id });
}

pub fn use_toast() -> ToastState {
    use_context::<ToastState>()
}

#[component]
pub fn ToastViewport() -> Element {
    let mut toast = use_toast();
    let items = toast.items.read().clone();
    let count = items.len();

    use_effect(move || {
        let cur = toast.items.read().len();
        if cur > 0 {
            spawn(async move {
                let _ = document::eval("if (window.__fastmojo_motion) window.__fastmojo_motion.popNewToasts();");
            });
        }
    });

    if count == 0 {
        return rsx! {};
    }

    rsx! {
        div { class: "toast-viewport", role: "status", aria_live: "polite",
            for item in items {
                div {
                    key: "{item.id}",
                    class: match item.level {
                        ToastLevel::Success => "toast-item toast-success",
                        ToastLevel::Error => "toast-item toast-error",
                        ToastLevel::Info => "toast-item toast-info",
                    },
                    span { class: "toast-icon",
                        match item.level {
                            ToastLevel::Success => rsx! { Icon { kind: IconKind::Check, size: 16 } },
                            ToastLevel::Error | ToastLevel::Info => rsx! { Icon { kind: IconKind::Alert, size: 16 } },
                        }
                    }
                    span { class: "toast-text", "{item.text}" }
                    button {
                        class: "toast-close",
                        aria_label: "Dismiss notification",
                        onclick: move |_| toast.dismiss(item.id),
                        Icon { kind: IconKind::Close, size: 14 }
                    }
                }
            }
        }
    }
}
