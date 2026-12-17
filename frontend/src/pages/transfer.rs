use dioxus::prelude::*;

use crate::api::types::TransferFileEntry;
use crate::api::use_api_client;
use crate::components::icons::{Icon, IconKind};

fn query_tk_param() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(search) = web_sys::window().and_then(|w| w.location().search().ok()) {
            let trimmed = search.trim_start_matches('?');
            for pair in trimmed.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if k == "tk" {
                        return v.to_string();
                    }
                }
            }
        }
    }
    String::new()
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

#[component]
pub fn TransferView(session_id: String) -> Element {
    let api = use_api_client();
    let mut authorized = use_signal(|| false);
    let mut token = use_signal(String::new);
    let mut pin_input = use_signal(String::new);
    let mut files = use_signal(Vec::<TransferFileEntry>::new);
    let mut expires_in = use_signal(|| 0_i64);
    let mut error_msg = use_signal(|| None::<String>);
    let mut status_msg = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);

    // Check info & auto-join via `?tk=` from QR scan
    {
        let api = api.clone();
        let sid = session_id.clone();
        use_effect(move || {
            let api = api.clone();
            let sid = sid.clone();
            let q_tk = query_tk_param();
            spawn(async move {
                match api.get_transfer_info(&sid, &q_tk).await {
                    Ok(info) => {
                        expires_in.set(info.expires_in_sec);
                        if info.stopped || info.expired {
                            error_msg.set(Some("This Wi-Fi transfer session has ended or expired.".to_string()));
                            return;
                        }
                        if info.authorized {
                            token.set(q_tk);
                            files.set(info.files);
                            authorized.set(true);
                            return;
                        }
                        if !q_tk.is_empty() {
                            if let Ok(joined) = api.join_transfer(&sid, "", &q_tk).await {
                                token.set(joined.session_token);
                                files.set(joined.files);
                                expires_in.set(joined.expires_in_sec);
                                authorized.set(true);
                            }
                        }
                    }
                    Err(e) => error_msg.set(Some(format!("Transfer session unavailable ({e})."))),
                }
            });
        });
    }

    // Keep file list refreshed every 3s while authorized
    {
        let api = api.clone();
        let sid = session_id.clone();
        use_effect(move || {
            if !authorized() {
                return;
            }
            let api = api.clone();
            let sid = sid.clone();
            spawn(async move {
                loop {
                    let _ = document::eval("new Promise(r => setTimeout(r, 3000))").await;
                    if !authorized() {
                        break;
                    }
                    let tk = token.peek().clone();
                    match api.list_transfer_files(&sid, &tk).await {
                        Ok(res) => {
                            files.set(res.files);
                            expires_in.set(res.expires_in_sec);
                        }
                        Err(_) => {
                            authorized.set(false);
                            error_msg.set(Some("Transfer session ended.".to_string()));
                            break;
                        }
                    }
                }
            });
        });
    }

    let api_join = api.clone();
    let sid_join = session_id.clone();
    let api_up = api.clone();
    let sid_up = session_id.clone();

    rsx! {
        div { class: "transfer-peer-page",
            div { class: "transfer-peer-card",
                div { class: "transfer-peer-head",
                    Icon { kind: IconKind::Share, size: 22 }
                    div {
                        h1 { "FastMojo Wi-Fi Transfer" }
                        span { class: "transfer-sub", "Session {session_id} • Direct LAN (0 GB internet)" }
                    }
                }

                if let Some(err) = error_msg.read().as_ref() {
                    div { class: "transfer-alert error", "{err}" }
                } else if !authorized() {
                    div { class: "transfer-pin-box",
                        p { "Enter the 6-digit PIN shown on the host screen (or rescan the QR code)." }
                        input {
                            class: "input transfer-pin-input",
                            r#type: "text",
                            inputmode: "numeric",
                            maxlength: "6",
                            placeholder: "000000",
                            value: "{pin_input}",
                            oninput: move |e| pin_input.set(e.value()),
                        }
                        button {
                            class: "button primary",
                            disabled: busy(),
                            onclick: move |_| {
                                let api = api_join.clone();
                                let sid = sid_join.clone();
                                let pin = pin_input.read().trim().to_string();
                                busy.set(true);
                                error_msg.set(None);
                                spawn(async move {
                                    match api.join_transfer(&sid, &pin, "").await {
                                        Ok(res) => {
                                            token.set(res.session_token);
                                            files.set(res.files);
                                            expires_in.set(res.expires_in_sec);
                                            authorized.set(true);
                                        }
                                        Err(e) => status_msg.set(Some(format!("Join failed: {e}"))),
                                    }
                                    busy.set(false);
                                });
                            },
                            if busy() { "Connecting…" } else { "Join Transfer" }
                        }
                    }
                } else {
                    div { class: "transfer-authed-body",
                        div { class: "transfer-status-strip",
                            span { "Connected over local Wi-Fi" }
                            span { "{expires_in() / 60}:{expires_in() % 60:02} left" }
                        }

                        label {
                            class: "button primary transfer-upload-btn",
                            r#for: "peer-transfer-upload",
                            Icon { kind: IconKind::Upload, size: 16 }
                            span { if busy() { "Sending…" } else { "Send Files to Host" } }
                        }
                        input {
                            id: "peer-transfer-upload",
                            class: "sr-only",
                            r#type: "file",
                            multiple: true,
                            disabled: busy(),
                            onchange: move |ev| {
                                let picked = ev.files();
                                if picked.is_empty() {
                                    return;
                                }
                                let api = api_up.clone();
                                let sid = sid_up.clone();
                                let tk = token.peek().clone();
                                busy.set(true);
                                status_msg.set(Some("Uploading over Wi-Fi…".to_string()));
                                spawn(async move {
                                    let mut payload = Vec::new();
                                    for f in picked {
                                        if let Ok(bytes) = f.read_bytes().await {
                                            payload.push((f.name(), bytes.to_vec()));
                                        }
                                    }
                                    match api.upload_transfer_files(&sid, &tk, payload).await {
                                        Ok(_) => {
                                            status_msg.set(Some("Sent successfully.".to_string()));
                                            if let Ok(res) = api.list_transfer_files(&sid, &tk).await {
                                                files.set(res.files);
                                            }
                                        }
                                        Err(e) => status_msg.set(Some(format!("Upload error: {e}"))),
                                    }
                                    busy.set(false);
                                });
                            },
                        }

                        div { class: "transfer-file-list",
                            if files.read().is_empty() {
                                p { class: "muted", "No files shared yet. Send a file above or wait for the host." }
                            } else {
                                for f in files.read().iter().cloned() {
                                    {
                                        let dl_url = api.transfer_download_url(&session_id, &f.id, &token.read());
                                        let sz = format_bytes(f.size);
                                        rsx! {
                                            div { key: "tf-{f.id}", class: "transfer-file-row",
                                                div { class: "transfer-file-meta",
                                                    strong { "{f.name}" }
                                                    span { "{sz} • {f.source}" }
                                                }
                                                a {
                                                    class: "button secondary sm",
                                                    href: "{dl_url}",
                                                    download: "{f.name}",
                                                    Icon { kind: IconKind::Download, size: 14 }
                                                    span { "Save" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(msg) = status_msg.read().as_ref() {
                    div { class: "transfer-alert info", "{msg}" }
                }
            }
        }
    }
}
