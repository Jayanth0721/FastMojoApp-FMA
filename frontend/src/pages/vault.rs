use std::collections::{BTreeSet, HashMap, HashSet};
use std::f64::consts::TAU;

use dioxus::prelude::*;
use pulldown_cmark::{html, Event, Options, Parser};

use crate::api::types::{KeepNote, VaultAiResponse, VaultSnapshotItem, VaultTagItem, VaultTemplateItem};
use crate::api::{use_api_client, VaultItem};
use crate::app::HandoffState;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

#[derive(Clone, Copy, PartialEq)]
enum VaultTab {
    Files,
    Keep,
}

#[derive(Clone, Copy, PartialEq)]
enum EditorMode {
    Edit,
    Split,
    Preview,
}

#[derive(Clone, PartialEq)]
enum CreateKind {
    Note,
    Folder,
}

#[derive(Clone, PartialEq)]
struct FlatNote {
    name: String,
    path: String,
    content: String,
}

const KEEP_COLORS: &[(&str, &str)] = &[
    ("default", "Default"),
    ("amber", "Warm Amber"),
    ("rose", "Soft Rose"),
    ("blue", "Cobalt Mist"),
    ("mint", "Sage Mint"),
    ("lavender", "Lavender"),
];

fn normalize_note_with_ext(raw: &str, default_ext: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let lower = trimmed.to_lowercase();
    if lower.ends_with(".md") || lower.ends_with(".txt") {
        trimmed
    } else {
        format!("{trimmed}{default_ext}")
    }
}

fn strip_note_ext(name: &str) -> &str {
    if let Some(s) = name.strip_suffix(".md").or_else(|| name.strip_suffix(".MD")) {
        s
    } else if let Some(s) = name.strip_suffix(".txt").or_else(|| name.strip_suffix(".TXT")) {
        s
    } else {
        name
    }
}

fn is_txt_path(path: &str) -> bool {
    path.to_lowercase().ends_with(".txt")
}

#[component]
pub fn Vault() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();

    let mut active_tab = use_signal(|| VaultTab::Files);
    let mut items = use_signal(Vec::<VaultItem>::new);
    let mut selected_path = use_signal(|| None::<String>);
    let mut content = use_signal(String::new);
    let mut saved_content = use_signal(String::new);
    let mut search = use_signal(String::new);
    let mut editor_mode = use_signal(|| EditorMode::Split);
    let mut collapsed_folders = use_signal(HashSet::<String>::new);

    // Modals & toolbar state for Files (.md / .txt)
    let mut create_modal = use_signal(|| None::<CreateKind>);
    let mut create_path = use_signal(String::new);
    let mut create_ext = use_signal(|| ".md".to_string());
    let mut rename_modal = use_signal(|| false);
    let mut rename_input = use_signal(String::new);
    let mut delete_confirm = use_signal(|| false);
    let mut graph_open = use_signal(|| false);
    let mut history_open = use_signal(|| false);
    let mut snapshots = use_signal(Vec::<VaultSnapshotItem>::new);
    let mut snapshots_loading = use_signal(|| false);
    let mut vault_tags = use_signal(Vec::<VaultTagItem>::new);
    let mut selected_tag = use_signal(|| None::<String>);
    let mut templates_open = use_signal(|| false);
    let mut templates = use_signal(Vec::<VaultTemplateItem>::new);
    let mut tpl_title = use_signal(String::new);
    let mut ai_open = use_signal(|| false);
    let mut ai_prompt = use_signal(String::new);
    let mut ai_result = use_signal(|| None::<VaultAiResponse>);
    let mut ai_loading = use_signal(|| false);
    let mut importing = use_signal(|| false);
    let mut saving = use_signal(|| false);

    // Google Keep-style Quick Notes state
    let mut keep_notes = use_signal(Vec::<KeepNote>::new);
    let mut keep_search = use_signal(String::new);
    let mut keep_composer_open = use_signal(|| false);
    let mut keep_title = use_signal(String::new);
    let mut keep_body = use_signal(String::new);
    let mut keep_color = use_signal(|| "default".to_string());
    let mut keep_pinned = use_signal(|| false);
    let mut keep_seq = use_signal(|| 1usize);
    let mut keep_editing = use_signal(|| None::<KeepNote>);

    let api_init = api.clone();
    use_effect(move || {
        let api = api_init.clone();
        spawn(async move {
            if let Ok(notes) = api.list_vault().await {
                items.set(notes);
            }
            if let Ok(tags) = api.list_vault_tags().await {
                vault_tags.set(tags);
            }
            if let Ok(tpls) = api.list_vault_templates().await {
                templates.set(tpls);
            }
            if let Ok(knotes) = api.list_keep_notes().await {
                let next_idx = knotes.len() + 1;
                keep_seq.set(next_idx);
                keep_notes.set(knotes);
            }
        });
    });

    let mut handoff = use_context::<HandoffState>();
    let api_handoff = api.clone();
    let api_open_handoff = api.clone();
    let mut toast_handoff = toast.clone();
    let mut toast_open_handoff = toast.clone();
    use_effect(move || {
        let pending = handoff.pending.read().clone();
        if let Some(open_path) = pending.vault_open_path {
            {
                let mut pw = handoff.pending.write();
                pw.vault_open_path = None;
            }
            let api = api_open_handoff.clone();
            let mut ts = toast_open_handoff.clone();
            active_tab.set(VaultTab::Files);
            spawn(async move {
                match api.read_vault(&open_path).await {
                    Ok(note) => {
                        content.set(note.content.clone());
                        saved_content.set(note.content);
                        selected_path.set(Some(open_path.clone()));
                        rename_input.set(open_path);
                    }
                    Err(err) => ts.error(err),
                }
            });
        }
        if let (Some(raw_title), Some(body)) = (pending.vault_note_title, pending.vault_note_body) {
            {
                let mut pw = handoff.pending.write();
                pw.vault_note_title = None;
                pw.vault_note_body = None;
            }
            let api = api_handoff.clone();
            let mut ts = toast_handoff.clone();
            let safe_stem: String = raw_title
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
                .collect();
            let note_path = format!("{}.md", if safe_stem.is_empty() { "Note".to_string() } else { safe_stem });
            let note_text = format!("# {raw_title}\n\n{body}");
            active_tab.set(VaultTab::Files);
            spawn(async move {
                let res = api.create_vault(&note_path, &note_text, "file").await;
                let final_res = if res.is_err() {
                    api.write_vault(&note_path, &note_text).await
                } else {
                    res
                };
                match final_res {
                    Ok(_) => {
                        if let Ok(notes) = api.list_vault().await {
                            items.set(notes);
                        }
                        selected_path.set(Some(note_path.clone()));
                        content.set(note_text.clone());
                        saved_content.set(note_text);
                        ts.success(format!("Saved note to Vault: {note_path}"));
                    }
                    Err(err) => ts.error(err),
                }
            });
        }
    });

    use_effect(move || {
        if active_tab() == VaultTab::Keep {
            let _count = keep_notes.read().len();
            spawn(async move {
                let _ = document::eval("if (window.__fastmojo_motion) window.__fastmojo_motion.staggerCards('.keep-grid .keep-card');");
            });
        }
    });

    let all_notes = collect_notes(&items.read());
    let query = search.read().trim().to_lowercase();
    let is_dirty = selected_path.read().is_some() && *content.read() != *saved_content.read();
    let current_is_txt = selected_path
        .read()
        .as_deref()
        .map(is_txt_path)
        .unwrap_or(false);
    let preview_html = if current_is_txt {
        String::new()
    } else {
        render_safe_markdown(&content.read())
    };

    let outgoing_links = if current_is_txt {
        Vec::new()
    } else {
        extract_wikilinks(&content.read())
    };
    let backlinks = selected_path
        .read()
        .as_ref()
        .map(|cur| compute_backlinks(cur, &all_notes))
        .unwrap_or_default();

    let open_note_action = {
        let api = api.clone();
        let notes_ref = all_notes.clone();
        move |target: String| {
            let api = api.clone();
            let resolved = resolve_wikilink_path(&target, &notes_ref);
            if let Some(path) = resolved {
                spawn(async move {
                    match api.read_vault(&path).await {
                        Ok(note) => {
                            content.set(note.content.clone());
                            saved_content.set(note.content);
                            selected_path.set(Some(path.clone()));
                            rename_input.set(path);
                        }
                        Err(err) => toast.error(err),
                    }
                });
            } else {
                let normalized = normalize_note_with_ext(&target, ".md");
                create_ext.set(if is_txt_path(&normalized) {
                    ".txt".to_string()
                } else {
                    ".md".to_string()
                });
                create_path.set(normalized);
                create_modal.set(Some(CreateKind::Note));
            }
        }
    };

    let keep_count = keep_notes.read().len();

    rsx! {
        section {
            class: "workspace-page vault-page",
            onkeydown: {
                let api = api.clone();
                move |e| {
                    if active_tab() == VaultTab::Files
                        && e.modifiers().ctrl()
                        && e.key() == Key::Character("s".to_string())
                    {
                        e.prevent_default();
                        let Some(path) = selected_path.read().clone() else { return; };
                        let text = content.read().clone();
                        let api = api.clone();
                        saving.set(true);
                        spawn(async move {
                            match api.write_vault(&path, &text).await {
                                Ok(_) => {
                                    saved_content.set(text);
                                    toast.success("Note saved");
                                    if let Ok(notes) = api.list_vault().await {
                                        items.set(notes);
                                    }
                                }
                                Err(err) => toast.error(err),
                            }
                            saving.set(false);
                        });
                    }
                }
            },

            div { class: "page-header-bar",
                div { class: "page-header-left",
                    h1 { "Knowledge Vault" }
                    p { "Edit .md & .txt files with [[wikilinks]], or capture Google Keep-style quick notes." }
                }
                div { class: "workspace-hero-actions",
                    div { class: "segmented-control",
                        button {
                            class: if active_tab() == VaultTab::Files { "selected" } else { "" },
                            onclick: move |_| active_tab.set(VaultTab::Files),
                            Icon { kind: IconKind::File, size: 14 }
                            span { "Files (.MD / .TXT)" }
                        }
                        button {
                            class: if active_tab() == VaultTab::Keep { "selected" } else { "" },
                            onclick: move |_| active_tab.set(VaultTab::Keep),
                            Icon { kind: IconKind::Layers, size: 14 }
                            span { "Quick Notes ({keep_count})" }
                        }
                    }

                    if active_tab() == VaultTab::Files {
                        button {
                            class: "button secondary sm",
                            onclick: {
                                let api = api.clone();
                                move |_| {
                                    let api = api.clone();
                                    spawn(async move {
                                        match api.open_daily_note().await {
                                            Ok(daily) => {
                                                content.set(daily.content.clone());
                                                saved_content.set(daily.content);
                                                selected_path.set(Some(daily.path.clone()));
                                                rename_input.set(daily.path.clone());
                                                if let Ok(notes) = api.list_vault().await {
                                                    items.set(notes);
                                                }
                                                if let Ok(tags) = api.list_vault_tags().await {
                                                    vault_tags.set(tags);
                                                }
                                                toast.success(if daily.created {
                                                    format!("Created {}", daily.path)
                                                } else {
                                                    format!("Opened {}", daily.path)
                                                });
                                            }
                                            Err(err) => toast.error(err),
                                        }
                                    });
                                }
                            },
                            "Daily Note"
                        }
                        button {
                            class: "button secondary sm",
                            onclick: move |_| {
                                tpl_title.set(String::new());
                                templates_open.set(true);
                            },
                            "Templates"
                        }
                        button {
                            class: "button secondary sm",
                            onclick: move |_| ai_open.set(true),
                            "Ask AI"
                        }
                        label {
                            class: "button secondary sm",
                            style: "cursor: pointer;",
                            if importing() { "Importing…" } else { "Import" }
                            input {
                                r#type: "file",
                                accept: ".md,.txt,.zip,.enex",
                                style: "display: none;",
                                onchange: {
                                    let api = api.clone();
                                    move |e: dioxus::events::FormEvent| {
                                        let api = api.clone();
                                        let files = e.files();
                                        let Some(file) = files.into_iter().next() else { return; };
                                        importing.set(true);
                                        spawn(async move {
                                            let fname = file.name();
                                            match file.read_bytes().await {
                                                Ok(bytes) => match api.import_vault_bundle(&fname, bytes.to_vec(), "Imported").await {
                                                    Ok(res) => {
                                                        toast.success(format!("Imported {} note(s)", res.count));
                                                        if let Ok(notes) = api.list_vault().await {
                                                            items.set(notes);
                                                        }
                                                        if let Ok(tags) = api.list_vault_tags().await {
                                                            vault_tags.set(tags);
                                                        }
                                                    }
                                                    Err(err) => toast.error(err),
                                                },
                                                Err(err) => toast.error(format!("Read error: {err}")),
                                            }
                                            importing.set(false);
                                        });
                                    }
                                },
                            }
                        }
                        button {
                            class: "button secondary sm",
                            onclick: move |_| graph_open.set(true),
                            Icon { kind: IconKind::Graph, size: 15 }
                            span { "Knowledge Graph" }
                        }
                        button {
                            class: "button primary sm",
                            onclick: move |_| {
                                create_path.set(String::new());
                                create_ext.set(".md".to_string());
                                create_modal.set(Some(CreateKind::Note));
                            },
                            Icon { kind: IconKind::Plus, size: 15 }
                            span { "New Note" }
                        }
                    }
                }
            }

            if active_tab() == VaultTab::Keep {
                // Google Keep-style Quick Notes Board
                div { class: "keep-workspace",
                    div { class: "keep-top-bar",
                        div { class: "search-input-wrap keep-search-wrap",
                            label { class: "sr-only", r#for: "keep-notes-search", "Search quick notes" }
                            Icon { kind: IconKind::Search, size: 15, class: "search-icon".to_string() }
                            input {
                                id: "keep-notes-search",
                                class: "input search-input",
                                r#type: "search",
                                aria_label: "Search quick notes",
                                autocomplete: "off",
                                placeholder: "Search quick notes…",
                                value: "{keep_search}",
                                oninput: move |e| keep_search.set(e.value()),
                            }
                        }
                    }

                    // Expandable Google Keep-style Note Composer
                    div { class: "keep-composer keep-color-{keep_color}",
                        if keep_composer_open() {
                            input {
                                class: "keep-composer-title",
                                placeholder: "Title",
                                value: "{keep_title}",
                                oninput: move |e| keep_title.set(e.value()),
                            }
                        }
                        textarea {
                            class: "keep-composer-body",
                            rows: if keep_composer_open() { "3" } else { "1" },
                            placeholder: "Take a quick note…",
                            value: "{keep_body}",
                            onfocus: move |_| keep_composer_open.set(true),
                            oninput: move |e| {
                                keep_composer_open.set(true);
                                keep_body.set(e.value());
                            },
                        }
                        if keep_composer_open() {
                            div { class: "keep-composer-footer",
                                div { class: "keep-color-dots",
                                    for &(cid, cname) in KEEP_COLORS {
                                        button {
                                            key: "{cid}",
                                            class: if keep_color() == cid { "keep-dot swatch-{cid} active" } else { "keep-dot swatch-{cid}" },
                                            title: "{cname}",
                                            onclick: move |_| keep_color.set(cid.to_string()),
                                        }
                                    }
                                }
                                div { class: "keep-composer-actions",
                                    button {
                                        class: if keep_pinned() { "button secondary sm active-pin" } else { "button ghost sm" },
                                        onclick: move |_| keep_pinned.set(!keep_pinned()),
                                        if keep_pinned() { "Pinned" } else { "Pin" }
                                    }
                                    button {
                                        class: "button ghost sm",
                                        onclick: move |_| {
                                            keep_composer_open.set(false);
                                            keep_title.set(String::new());
                                            keep_body.set(String::new());
                                            keep_color.set("default".to_string());
                                            keep_pinned.set(false);
                                        },
                                        "Close"
                                    }
                                    button {
                                        class: "button primary sm",
                                        disabled: keep_title.read().trim().is_empty() && keep_body.read().trim().is_empty(),
                                        onclick: {
                                            let api = api.clone();
                                            move |_| {
                                                let t = keep_title.read().trim().to_string();
                                                let b = keep_body.read().trim().to_string();
                                                if t.is_empty() && b.is_empty() {
                                                    return;
                                                }
                                                let id_num = keep_seq();
                                                keep_seq.set(id_num + 1);
                                                let new_note = KeepNote {
                                                    id: format!("kn-{id_num}-{}", t.len() + b.len()),
                                                    title: t,
                                                    body: b,
                                                    color: keep_color(),
                                                    pinned: keep_pinned(),
                                                    updated_at: "Just now".to_string(),
                                                };
                                                let mut next_list = keep_notes.read().clone();
                                                next_list.insert(0, new_note);
                                                keep_notes.set(next_list.clone());
                                                keep_title.set(String::new());
                                                keep_body.set(String::new());
                                                keep_color.set("default".to_string());
                                                keep_pinned.set(false);
                                                keep_composer_open.set(false);
                                                let api = api.clone();
                                                spawn(async move {
                                                    if let Err(e) = api.save_keep_notes(&next_list).await {
                                                        toast.error(e);
                                                    } else {
                                                        toast.success("Quick note saved");
                                                    }
                                                });
                                            }
                                        },
                                        Icon { kind: IconKind::Plus, size: 14 }
                                        span { "Add Note" }
                                    }
                                }
                            }
                        }
                    }

                    // Keep Notes Cards Grid (Pinned + Others)
                    {
                        let kq = keep_search.read().trim().to_lowercase();
                        let filtered: Vec<KeepNote> = keep_notes
                            .read()
                            .iter()
                            .filter(|n| {
                                kq.is_empty()
                                    || n.title.to_lowercase().contains(&kq)
                                    || n.body.to_lowercase().contains(&kq)
                            })
                            .cloned()
                            .collect();
                        let pinned: Vec<KeepNote> = filtered.iter().filter(|n| n.pinned).cloned().collect();
                        let others: Vec<KeepNote> = filtered.iter().filter(|n| !n.pinned).cloned().collect();
                        let has_pinned = !pinned.is_empty();

                        rsx! {
                            if filtered.is_empty() {
                                div { class: "empty-panel",
                                    Icon { kind: IconKind::Layers, size: 36 }
                                    p { "No quick notes yet. Click \"Take a quick note…\" above to jot down ideas, checklists, or snippets." }
                                }
                            } else {
                                if has_pinned {
                                    div { class: "keep-section-label", "Pinned" }
                                    div { class: "keep-grid",
                                        for kn in pinned {
                                            KeepCardView {
                                                key: "pin-{kn.id}",
                                                note: kn.clone(),
                                                on_edit: move |n: KeepNote| keep_editing.set(Some(n)),
                                                on_toggle_pin: {
                                                    let api = api.clone();
                                                    move |id: String| {
                                                        let mut next = keep_notes.read().clone();
                                                        for item in next.iter_mut() {
                                                            if item.id == id {
                                                                item.pinned = !item.pinned;
                                                            }
                                                        }
                                                        keep_notes.set(next.clone());
                                                        let api = api.clone();
                                                        spawn(async move {
                                                            let _ = api.save_keep_notes(&next).await;
                                                        });
                                                    }
                                                },
                                                on_color: {
                                                    let api = api.clone();
                                                    move |(id, clr): (String, String)| {
                                                        let mut next = keep_notes.read().clone();
                                                        for item in next.iter_mut() {
                                                            if item.id == id {
                                                                item.color = clr.clone();
                                                            }
                                                        }
                                                        keep_notes.set(next.clone());
                                                        let api = api.clone();
                                                        spawn(async move {
                                                            let _ = api.save_keep_notes(&next).await;
                                                        });
                                                    }
                                                },
                                                on_export_txt: {
                                                    let api = api.clone();
                                                    move |n: KeepNote| {
                                                        let api = api.clone();
                                                        spawn(async move {
                                                            let raw_name = if n.title.trim().is_empty() {
                                                                format!("quick-note-{}.txt", n.id)
                                                            } else {
                                                                let safe: String = n.title.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '-' }).collect();
                                                                format!("{}.txt", safe.trim())
                                                            };
                                                            let body = if n.title.trim().is_empty() { n.body.clone() } else { format!("{}\n\n{}", n.title, n.body) };
                                                            match api.write_vault(&raw_name, &body).await {
                                                                Ok(resp) => {
                                                                    let saved_p = resp.path.unwrap_or(raw_name);
                                                                    toast.success(format!("Saved as {saved_p}"));
                                                                    if let Ok(notes) = api.list_vault().await {
                                                                        items.set(notes);
                                                                    }
                                                                    selected_path.set(Some(saved_p.clone()));
                                                                    content.set(body.clone());
                                                                    saved_content.set(body);
                                                                    rename_input.set(saved_p);
                                                                    active_tab.set(VaultTab::Files);
                                                                }
                                                                Err(e) => toast.error(e),
                                                            }
                                                        });
                                                    }
                                                },
                                                on_delete: {
                                                    let api = api.clone();
                                                    move |id: String| {
                                                        let mut next = keep_notes.read().clone();
                                                        next.retain(|x| x.id != id);
                                                        keep_notes.set(next.clone());
                                                        let api = api.clone();
                                                        spawn(async move {
                                                            if let Err(e) = api.save_keep_notes(&next).await {
                                                                toast.error(e);
                                                            } else {
                                                                toast.success("Note removed");
                                                            }
                                                        });
                                                    }
                                                },
                                            }
                                        }
                                    }
                                }

                                if !others.is_empty() {
                                    if has_pinned {
                                        div { class: "keep-section-label", "Others" }
                                    }
                                    div { class: "keep-grid",
                                        for kn in others {
                                            KeepCardView {
                                                key: "note-{kn.id}",
                                                note: kn.clone(),
                                                on_edit: move |n: KeepNote| keep_editing.set(Some(n)),
                                                on_toggle_pin: {
                                                    let api = api.clone();
                                                    move |id: String| {
                                                        let mut next = keep_notes.read().clone();
                                                        for item in next.iter_mut() {
                                                            if item.id == id {
                                                                item.pinned = !item.pinned;
                                                            }
                                                        }
                                                        keep_notes.set(next.clone());
                                                        let api = api.clone();
                                                        spawn(async move {
                                                            let _ = api.save_keep_notes(&next).await;
                                                        });
                                                    }
                                                },
                                                on_color: {
                                                    let api = api.clone();
                                                    move |(id, clr): (String, String)| {
                                                        let mut next = keep_notes.read().clone();
                                                        for item in next.iter_mut() {
                                                            if item.id == id {
                                                                item.color = clr.clone();
                                                            }
                                                        }
                                                        keep_notes.set(next.clone());
                                                        let api = api.clone();
                                                        spawn(async move {
                                                            let _ = api.save_keep_notes(&next).await;
                                                        });
                                                    }
                                                },
                                                on_export_txt: {
                                                    let api = api.clone();
                                                    move |n: KeepNote| {
                                                        let api = api.clone();
                                                        spawn(async move {
                                                            let raw_name = if n.title.trim().is_empty() {
                                                                format!("quick-note-{}.txt", n.id)
                                                            } else {
                                                                let safe: String = n.title.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '-' }).collect();
                                                                format!("{}.txt", safe.trim())
                                                            };
                                                            let body = if n.title.trim().is_empty() { n.body.clone() } else { format!("{}\n\n{}", n.title, n.body) };
                                                            match api.write_vault(&raw_name, &body).await {
                                                                Ok(resp) => {
                                                                    let saved_p = resp.path.unwrap_or(raw_name);
                                                                    toast.success(format!("Saved as {saved_p}"));
                                                                    if let Ok(notes) = api.list_vault().await {
                                                                        items.set(notes);
                                                                    }
                                                                    selected_path.set(Some(saved_p.clone()));
                                                                    content.set(body.clone());
                                                                    saved_content.set(body);
                                                                    rename_input.set(saved_p);
                                                                    active_tab.set(VaultTab::Files);
                                                                }
                                                                Err(e) => toast.error(e),
                                                            }
                                                        });
                                                    }
                                                },
                                                on_delete: {
                                                    let api = api.clone();
                                                    move |id: String| {
                                                        let mut next = keep_notes.read().clone();
                                                        next.retain(|x| x.id != id);
                                                        keep_notes.set(next.clone());
                                                        let api = api.clone();
                                                        spawn(async move {
                                                            if let Err(e) = api.save_keep_notes(&next).await {
                                                                toast.error(e);
                                                            } else {
                                                                toast.success("Note removed");
                                                            }
                                                        });
                                                    }
                                                },
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                // Markdown (.md) & Plain Text (.txt) File Vault
                div { class: "vault-layout",
                    aside { class: "vault-sidebar",
                        div { class: "search-input-wrap",
                            label { class: "sr-only", r#for: "vault-notes-search", "Search vault notes" }
                            Icon { kind: IconKind::Search, size: 15, class: "search-icon".to_string() }
                            input {
                                id: "vault-notes-search",
                                class: "input search-input",
                                r#type: "search",
                                aria_label: "Search Markdown and text notes",
                                autocomplete: "off",
                                placeholder: "Search .md & .txt notes…",
                                value: "{search}",
                                oninput: move |e| search.set(e.value()),
                            }
                        }

                        div { class: "vault-all-notes",
                            span { "All Notes (.md / .txt)" }
                            span { class: "vault-all-notes-count", "{count_vault_files(&items.read())}" }
                        }

                        div { class: "vault-sidebar-actions",
                            button {
                                class: "button secondary sm",
                                onclick: move |_| {
                                    create_path.set(String::new());
                                    create_ext.set(".md".to_string());
                                    create_modal.set(Some(CreateKind::Note));
                                },
                                Icon { kind: IconKind::Plus, size: 14 }
                                span { "Note" }
                            }
                            button {
                                class: "button secondary sm",
                                onclick: move |_| {
                                    create_path.set(String::new());
                                    create_modal.set(Some(CreateKind::Folder));
                                },
                                Icon { kind: IconKind::Folder, size: 14 }
                                span { "Folder" }
                            }
                        }

                        if !vault_tags.read().is_empty() {
                            div { class: "format-grid", style: "margin: 6px 0 8px 0;",
                                for t in vault_tags.read().iter().take(12).cloned() {
                                    {
                                        let tag_name = t.tag.clone();
                                        let is_sel = selected_tag.read().as_deref() == Some(tag_name.as_str());
                                        rsx! {
                                            button {
                                                key: "tag-{tag_name}",
                                                class: if is_sel { "format-chip selected" } else { "format-chip" },
                                                onclick: move |_| {
                                                    let cur = selected_tag.read().clone();
                                                    if cur.as_deref() == Some(tag_name.as_str()) {
                                                        selected_tag.set(None);
                                                    } else {
                                                        selected_tag.set(Some(tag_name.clone()));
                                                    }
                                                },
                                                "#{t.tag} ({t.count})"
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(active_tag) = selected_tag.read().clone() {
                                if let Some(tag_entry) = vault_tags.read().iter().find(|t| t.tag == active_tag).cloned() {
                                    div { class: "stack-gap-sm", style: "margin-bottom: 8px;",
                                        for p in tag_entry.paths.iter().cloned() {
                                            {
                                                let api = api.clone();
                                                let path_open = p.clone();
                                                rsx! {
                                                    button {
                                                        key: "tagged-{path_open}",
                                                        class: "button secondary sm",
                                                        style: "justify-content: flex-start; text-align: left;",
                                                        onclick: move |_| {
                                                            let api = api.clone();
                                                            let target = path_open.clone();
                                                            spawn(async move {
                                                                match api.read_vault(&target).await {
                                                                    Ok(note) => {
                                                                        content.set(note.content.clone());
                                                                        saved_content.set(note.content);
                                                                        selected_path.set(Some(target.clone()));
                                                                        rename_input.set(target);
                                                                    }
                                                                    Err(err) => toast.error(err),
                                                                }
                                                            });
                                                        },
                                                        "{p}"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "note-tree",
                            if items.read().is_empty() {
                                p { class: "empty-state", "Vault is empty. Create a .md or .txt note." }
                            } else {
                                VaultTreeNodes {
                                    nodes: items.read().clone(),
                                    query: query.clone(),
                                    selected_path: selected_path.read().clone(),
                                    collapsed: collapsed_folders.read().clone(),
                                    depth: 0,
                                    on_toggle_folder: move |folder_path: String| {
                                        let mut set = collapsed_folders.write();
                                        if set.contains(&folder_path) {
                                            set.remove(&folder_path);
                                        } else {
                                            set.insert(folder_path);
                                        }
                                    },
                                    on_new_in_folder: move |folder_path: String| {
                                        create_path.set(format!("{folder_path}/"));
                                        create_ext.set(".md".to_string());
                                        create_modal.set(Some(CreateKind::Note));
                                    },
                                    on_select_note: {
                                        let api = api.clone();
                                        move |path: String| {
                                            let api = api.clone();
                                            spawn(async move {
                                                match api.read_vault(&path).await {
                                                    Ok(note) => {
                                                        content.set(note.content.clone());
                                                        saved_content.set(note.content);
                                                        selected_path.set(Some(path.clone()));
                                                        rename_input.set(path);
                                                    }
                                                    Err(err) => toast.error(err),
                                                }
                                            });
                                        }
                                    },
                                }
                            }
                        }
                    }

                    div { class: "vault-editor",
                        if let Some(active_path) = selected_path.read().clone() {
                            div { class: "editor-toolbar",
                                div { class: "editor-title-row",
                                    Icon { kind: IconKind::File, size: 16 }
                                    span { class: "editor-path", "{active_path}" }
                                    span { class: "format-chip",
                                        if current_is_txt { "TXT" } else { "MD" }
                                    }
                                    if is_dirty {
                                        span { class: "badge badge-warning", "Unsaved" }
                                    } else {
                                        span { class: "badge badge-success", "Saved" }
                                    }
                                }

                                div { class: "editor-toolbar-actions",
                                    div { class: "segmented-control compact",
                                        button {
                                            class: if *editor_mode.read() == EditorMode::Edit { "selected" } else { "" },
                                            onclick: move |_| editor_mode.set(EditorMode::Edit),
                                            Icon { kind: IconKind::Edit, size: 14 }
                                            span { "Edit" }
                                        }
                                        button {
                                            class: if *editor_mode.read() == EditorMode::Split { "selected" } else { "" },
                                            onclick: move |_| editor_mode.set(EditorMode::Split),
                                            Icon { kind: IconKind::Split, size: 14 }
                                            span { "Split" }
                                        }
                                        button {
                                            class: if *editor_mode.read() == EditorMode::Preview { "selected" } else { "" },
                                            onclick: move |_| editor_mode.set(EditorMode::Preview),
                                            Icon { kind: IconKind::Eye, size: 14 }
                                            span { "Preview" }
                                        }
                                    }

                                    button {
                                        class: "button secondary sm",
                                        title: "Note revision snapshots",
                                        onclick: {
                                            let api = api.clone();
                                            let path_snap = active_path.clone();
                                            move |_| {
                                                let api = api.clone();
                                                let target = path_snap.clone();
                                                history_open.set(true);
                                                snapshots_loading.set(true);
                                                spawn(async move {
                                                    match api.list_vault_snapshots(&target).await {
                                                        Ok(list) => snapshots.set(list),
                                                        Err(err) => toast.error(err),
                                                    }
                                                    snapshots_loading.set(false);
                                                });
                                            }
                                        },
                                        "History"
                                    }
                                    a {
                                        class: "button secondary sm",
                                        title: "Export note as self-contained HTML",
                                        href: "{api.vault_export_url(&active_path, \"html\")}",
                                        download: "",
                                        "HTML"
                                    }
                                    a {
                                        class: "button secondary sm",
                                        title: "Export note as PDF",
                                        href: "{api.vault_export_url(&active_path, \"pdf\")}",
                                        download: "",
                                        "PDF"
                                    }
                                    button {
                                        class: "icon-button sm",
                                        title: "Rename note",
                                        onclick: move |_| {
                                            rename_input.set(active_path.clone());
                                            rename_modal.set(true);
                                        },
                                        Icon { kind: IconKind::Edit, size: 15 }
                                    }
                                    button {
                                        class: "icon-button sm danger",
                                        title: "Delete note",
                                        onclick: move |_| delete_confirm.set(true),
                                        Icon { kind: IconKind::Trash, size: 15 }
                                    }
                                    button {
                                        class: "button primary sm",
                                        disabled: saving(),
                                        onclick: {
                                            let api = api.clone();
                                            move |_| {
                                                let Some(path) = selected_path.read().clone() else { return; };
                                                let text = content.read().clone();
                                                let api = api.clone();
                                                saving.set(true);
                                                spawn(async move {
                                                    match api.write_vault(&path, &text).await {
                                                        Ok(_) => {
                                                            saved_content.set(text);
                                                            toast.success("Note saved");
                                                            if let Ok(notes) = api.list_vault().await {
                                                                items.set(notes);
                                                            }
                                                        }
                                                        Err(err) => toast.error(err),
                                                    }
                                                    saving.set(false);
                                                });
                                            }
                                        },
                                        Icon { kind: IconKind::Save, size: 14 }
                                        span { if saving() { "Saving…" } else { "Save" } }
                                    }
                                }
                            }

                            div {
                                class: match *editor_mode.read() {
                                    EditorMode::Edit => "editor-split mode-edit",
                                    EditorMode::Split => "editor-split mode-split",
                                    EditorMode::Preview => "editor-split mode-preview",
                                },
                                if *editor_mode.read() != EditorMode::Preview {
                                    textarea {
                                        class: "markdown-editor",
                                        aria_label: if current_is_txt { "Text note editor" } else { "Markdown editor" },
                                        placeholder: if current_is_txt {
                                            "Write plain text note here… Press Ctrl+S to save."
                                        } else {
                                            "Write Markdown here… Link notes with [[note-name]]. Press Ctrl+S to save."
                                        },
                                        value: "{content}",
                                        oninput: move |e| content.set(e.value()),
                                    }
                                }
                                if *editor_mode.read() != EditorMode::Edit {
                                    if current_is_txt {
                                        pre { class: "plain-text-preview", "{content}" }
                                    } else {
                                        div {
                                            class: "markdown-preview",
                                            dangerous_inner_html: "{preview_html}",
                                        }
                                    }
                                }
                            }

                            if !outgoing_links.is_empty() || !backlinks.is_empty() {
                                div { class: "vault-links-bar",
                                    if !outgoing_links.is_empty() {
                                        div { class: "links-group",
                                            span { class: "links-label",
                                                Icon { kind: IconKind::Link, size: 13 }
                                                span { "Links:" }
                                            }
                                            for link in outgoing_links {
                                                button {
                                                    key: "out-{link}",
                                                    class: "wikilink-chip",
                                                    onclick: {
                                                        let mut open = open_note_action.clone();
                                                        let link = link.clone();
                                                        move |_| open(link.clone())
                                                    },
                                                    "[[{link}]]"
                                                }
                                            }
                                        }
                                    }
                                    if !backlinks.is_empty() {
                                        div { class: "links-group",
                                            span { class: "links-label",
                                                Icon { kind: IconKind::Link, size: 13 }
                                                span { "Backlinks:" }
                                            }
                                            for src in backlinks {
                                                button {
                                                    key: "in-{src.path}",
                                                    class: "wikilink-chip backlink",
                                                    onclick: {
                                                        let mut open = open_note_action.clone();
                                                        let p = src.path.clone();
                                                        move |_| open(p.clone())
                                                    },
                                                    "{src.name}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "empty-editor",
                                Icon { kind: IconKind::Vault, size: 42 }
                                h2 { "Select or create a note" }
                                p { "Open any .md or .txt file from the sidebar, switch to Quick Notes for Keep-style cards, or inspect the Knowledge Graph." }
                                div { class: "empty-editor-actions",
                                    button {
                                        class: "button primary sm",
                                        onclick: move |_| {
                                            create_path.set(String::new());
                                            create_ext.set(".md".to_string());
                                            create_modal.set(Some(CreateKind::Note));
                                        },
                                        Icon { kind: IconKind::Plus, size: 14 }
                                        span { "Create Note" }
                                    }
                                    button {
                                        class: "button secondary sm",
                                        onclick: move |_| active_tab.set(VaultTab::Keep),
                                        Icon { kind: IconKind::Layers, size: 14 }
                                        span { "Open Quick Notes" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Edit Keep Note Modal
            if let Some(editing) = keep_editing.read().clone() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| keep_editing.set(None),
                    div {
                        class: "modal-dialog keep-edit-dialog keep-color-{editing.color}",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "modal-header",
                            h3 { "Edit Quick Note" }
                            button { class: "icon-button sm", onclick: move |_| keep_editing.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body",
                            input {
                                class: "input",
                                placeholder: "Title",
                                value: "{editing.title}",
                                oninput: move |e| {
                                    if let Some(ref mut cur) = *keep_editing.write() {
                                        cur.title = e.value();
                                    }
                                },
                            }
                            textarea {
                                class: "input",
                                rows: "6",
                                placeholder: "Write note…",
                                value: "{editing.body}",
                                oninput: move |e| {
                                    if let Some(ref mut cur) = *keep_editing.write() {
                                        cur.body = e.value();
                                    }
                                },
                            }
                            div { class: "keep-color-dots",
                                for &(cid, cname) in KEEP_COLORS {
                                    button {
                                        key: "ed-{cid}",
                                        class: if editing.color == cid { "keep-dot swatch-{cid} active" } else { "keep-dot swatch-{cid}" },
                                        title: "{cname}",
                                        onclick: move |_| {
                                            if let Some(ref mut cur) = *keep_editing.write() {
                                                cur.color = cid.to_string();
                                            }
                                        },
                                    }
                                }
                            }
                        }
                        div { class: "modal-footer",
                            button { class: "button secondary sm", onclick: move |_| keep_editing.set(None), "Cancel" }
                            button {
                                class: "button primary sm",
                                onclick: {
                                    let api = api.clone();
                                    move |_| {
                                        let Some(updated) = keep_editing.read().clone() else { return; };
                                        let mut next = keep_notes.read().clone();
                                        for item in next.iter_mut() {
                                            if item.id == updated.id {
                                                *item = updated.clone();
                                            }
                                        }
                                        keep_notes.set(next.clone());
                                        keep_editing.set(None);
                                        let api = api.clone();
                                        spawn(async move {
                                            if let Err(e) = api.save_keep_notes(&next).await {
                                                toast.error(e);
                                            } else {
                                                toast.success("Quick note updated");
                                            }
                                        });
                                    }
                                },
                                "Save"
                            }
                        }
                    }
                }
            }

            // Create Note / Folder Modal (.md or .txt supported cleanly)
            if let Some(kind) = create_modal.read().clone() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| create_modal.set(None),
                    div {
                        class: "modal-dialog",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "modal-header",
                            h3 {
                                if kind == CreateKind::Note { "Create New Note" } else { "Create New Folder" }
                            }
                            button { class: "icon-button sm", onclick: move |_| create_modal.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body",
                            if kind == CreateKind::Note {
                                div { class: "pdf-field",
                                    label { class: "label", "File Format" }
                                    div { class: "segmented-control compact",
                                        button {
                                            class: if create_ext() == ".md" { "selected" } else { "" },
                                            onclick: move |_| create_ext.set(".md".to_string()),
                                            "Markdown (.md)"
                                        }
                                        button {
                                            class: if create_ext() == ".txt" { "selected" } else { "" },
                                            onclick: move |_| create_ext.set(".txt".to_string()),
                                            "Plain Text (.txt)"
                                        }
                                    }
                                }
                            }
                            label { class: "label",
                                if kind == CreateKind::Note {
                                    "Note path (supports .md and .txt, e.g. ideas/roadmap.txt)"
                                } else {
                                    "Folder path (e.g. projects/2026)"
                                }
                            }
                            input {
                                class: "input",
                                placeholder: if kind == CreateKind::Note {
                                    if create_ext() == ".txt" { "my-note.txt" } else { "my-note.md" }
                                } else {
                                    "folder-name"
                                },
                                value: "{create_path}",
                                oninput: move |e| create_path.set(e.value()),
                            }
                        }
                        div { class: "modal-footer",
                            button { class: "button secondary sm", onclick: move |_| create_modal.set(None), "Cancel" }
                            button {
                                class: "button primary sm",
                                onclick: {
                                    let api = api.clone();
                                    move |_| {
                                        let raw_input = create_path.read().trim().to_string();
                                        if raw_input.is_empty() {
                                            return;
                                        }
                                        let api = api.clone();
                                        let is_folder = kind == CreateKind::Folder;
                                        let ext_pref = create_ext();
                                        let raw_path = if is_folder {
                                            raw_input
                                        } else {
                                            normalize_note_with_ext(&raw_input, &ext_pref)
                                        };
                                        spawn(async move {
                                            let initial = if is_folder {
                                                String::new()
                                            } else if is_txt_path(&raw_path) {
                                                String::new()
                                            } else {
                                                let base = raw_path.rsplit('/').next().unwrap_or(&raw_path);
                                                let title = strip_note_ext(base);
                                                format!("# {title}\n\n")
                                            };
                                            match api
                                                .create_vault(
                                                    &raw_path,
                                                    &initial,
                                                    if is_folder { "folder" } else { "file" },
                                                )
                                                .await
                                            {
                                                Ok(resp) => {
                                                    let final_path = resp.path.unwrap_or(raw_path);
                                                    toast.success(if is_folder {
                                                        "Folder created"
                                                    } else {
                                                        "Note created"
                                                    });
                                                    if let Ok(notes) = api.list_vault().await {
                                                        items.set(notes);
                                                    }
                                                    if !is_folder {
                                                        selected_path.set(Some(final_path.clone()));
                                                        content.set(initial.clone());
                                                        saved_content.set(initial);
                                                        rename_input.set(final_path);
                                                    }
                                                    create_modal.set(None);
                                                }
                                                Err(err) => toast.error(err),
                                            }
                                        });
                                    }
                                },
                                "Create"
                            }
                        }
                    }
                }
            }

            // Rename Modal
            if rename_modal() {
                if let Some(old_path) = selected_path.read().clone() {
                    div {
                        class: "modal-backdrop",
                        onclick: move |_| rename_modal.set(false),
                        div {
                            class: "modal-dialog",
                            onclick: move |e| e.stop_propagation(),
                            div { class: "modal-header",
                                h3 { "Rename / Move Note" }
                                button { class: "icon-button sm", onclick: move |_| rename_modal.set(false),
                                    Icon { kind: IconKind::Close, size: 16 }
                                }
                            }
                            div { class: "modal-body",
                                label { class: "label", "New path (.md or .txt)" }
                                input {
                                    class: "input",
                                    value: "{rename_input}",
                                    oninput: move |e| rename_input.set(e.value()),
                                }
                            }
                            div { class: "modal-footer",
                                button { class: "button secondary sm", onclick: move |_| rename_modal.set(false), "Cancel" }
                                button {
                                    class: "button primary sm",
                                    onclick: {
                                        let api = api.clone();
                                        move |_| {
                                            let old_p = old_path.clone();
                                            let new_p = rename_input.read().trim().to_string();
                                            if new_p.is_empty() || new_p == old_p {
                                                rename_modal.set(false);
                                                return;
                                            }
                                            let api = api.clone();
                                            spawn(async move {
                                                match api.rename_vault(&old_p, &new_p).await {
                                                    Ok(resp) => {
                                                        let final_p = resp.path.unwrap_or(new_p);
                                                        selected_path.set(Some(final_p.clone()));
                                                        rename_input.set(final_p);
                                                        toast.success("Note renamed");
                                                        if let Ok(notes) = api.list_vault().await {
                                                            items.set(notes);
                                                        }
                                                    }
                                                    Err(err) => toast.error(err),
                                                }
                                                rename_modal.set(false);
                                            });
                                        }
                                    },
                                    "Rename"
                                }
                            }
                        }
                    }
                }
            }

            // Note Snapshot History Modal
            if history_open() {
                if let Some(target_path) = selected_path.read().clone() {
                    div {
                        class: "modal-backdrop",
                        onclick: move |_| history_open.set(false),
                        div {
                            class: "modal-dialog",
                            onclick: move |e| e.stop_propagation(),
                            div { class: "modal-header",
                                h3 { "Snapshot History — {target_path}" }
                                button { class: "icon-button sm", onclick: move |_| history_open.set(false),
                                    Icon { kind: IconKind::Close, size: 16 }
                                }
                            }
                            div { class: "modal-body",
                                if snapshots_loading() {
                                    p { class: "muted", "Loading snapshots…" }
                                } else if snapshots.read().is_empty() {
                                    p { class: "muted", "No backups yet. Saving edits automatically stores up to 10 snapshots." }
                                } else {
                                    div { class: "stack-gap-sm",
                                        for snap in snapshots.read().iter().cloned() {
                                            {
                                                let snap_id = snap.id.clone();
                                                let path_restore = target_path.clone();
                                                let api = api.clone();
                                                rsx! {
                                                    div {
                                                        key: "{snap.id}",
                                                        class: "pdfcraft-markup-row",
                                                        div {
                                                            strong { "{snap.created_at}" }
                                                            div { class: "muted", "{snap.preview}" }
                                                        }
                                                        button {
                                                            class: "button primary sm",
                                                            onclick: move |_| {
                                                                let api = api.clone();
                                                                let path_r = path_restore.clone();
                                                                let sid = snap_id.clone();
                                                                spawn(async move {
                                                                    match api.restore_vault_snapshot(&path_r, &sid).await {
                                                                        Ok(res) => {
                                                                            content.set(res.content.clone());
                                                                            saved_content.set(res.content);
                                                                            history_open.set(false);
                                                                            toast.success("Snapshot restored");
                                                                        }
                                                                        Err(err) => toast.error(err),
                                                                    }
                                                                });
                                                            },
                                                            "Restore"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Templates Modal
            if templates_open() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| templates_open.set(false),
                    div {
                        class: "modal-dialog",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "modal-header",
                            h3 { "Create from Template" }
                            button { class: "icon-button sm", onclick: move |_| templates_open.set(false),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body stack-gap-sm",
                            input {
                                class: "field-input",
                                placeholder: "Note title (optional)…",
                                value: "{tpl_title}",
                                oninput: move |e| tpl_title.set(e.value()),
                            }
                            for tpl in templates.read().iter().cloned() {
                                {
                                    let tid = tpl.id.clone();
                                    let api = api.clone();
                                    rsx! {
                                        div { key: "{tpl.id}", class: "pdfcraft-markup-row",
                                            div {
                                                strong { "{tpl.name}" }
                                                div { class: "muted", "{tpl.description}" }
                                            }
                                            button {
                                                class: "button primary sm",
                                                onclick: move |_| {
                                                    let api = api.clone();
                                                    let id_c = tid.clone();
                                                    let t_val = tpl_title.read().clone();
                                                    spawn(async move {
                                                        match api.apply_vault_template(&id_c, &t_val, "").await {
                                                            Ok(res) => {
                                                                content.set(res.content.clone());
                                                                saved_content.set(res.content);
                                                                selected_path.set(Some(res.path.clone()));
                                                                rename_input.set(res.path.clone());
                                                                templates_open.set(false);
                                                                if let Ok(notes) = api.list_vault().await {
                                                                    items.set(notes);
                                                                }
                                                                if let Ok(tags) = api.list_vault_tags().await {
                                                                    vault_tags.set(tags);
                                                                }
                                                                toast.success(format!("Created {}", res.path));
                                                            }
                                                            Err(err) => toast.error(err),
                                                        }
                                                    });
                                                },
                                                "Use"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Local Ollama AI Vault Assistant Modal
            if ai_open() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| ai_open.set(false),
                    div {
                        class: "modal-dialog",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "modal-header",
                            h3 { "Ask Local Vault AI (Ollama)" }
                            button { class: "icon-button sm", onclick: move |_| ai_open.set(false),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body stack-gap-sm",
                            input {
                                class: "field-input",
                                placeholder: "Ask a question about your notes…",
                                value: "{ai_prompt}",
                                oninput: move |e| ai_prompt.set(e.value()),
                            }
                            button {
                                class: "button primary sm",
                                disabled: ai_loading(),
                                onclick: {
                                    let api = api.clone();
                                    move |_| {
                                        let api = api.clone();
                                        let q = ai_prompt.read().clone();
                                        let np = selected_path.read().clone().unwrap_or_default();
                                        if q.trim().is_empty() {
                                            return;
                                        }
                                        ai_loading.set(true);
                                        spawn(async move {
                                            match api.ask_vault_ai(&q, &np).await {
                                                Ok(res) => ai_result.set(Some(res)),
                                                Err(err) => toast.error(err),
                                            }
                                            ai_loading.set(false);
                                        });
                                    }
                                },
                                if ai_loading() { "Thinking…" } else { "Ask Local AI" }
                            }
                            if let Some(res) = ai_result.read().clone() {
                                div { class: "stack-gap-sm",
                                    p { "{res.answer}" }
                                    if !res.sources.is_empty() {
                                        p { class: "muted", "Context: {res.sources.join(\", \")}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Delete Confirmation Modal
            if delete_confirm() {
                if let Some(target_path) = selected_path.read().clone() {
                    div {
                        class: "modal-backdrop",
                        onclick: move |_| delete_confirm.set(false),
                        div {
                            class: "modal-dialog",
                            onclick: move |e| e.stop_propagation(),
                            div { class: "modal-header",
                                h3 { "Delete Note" }
                                button { class: "icon-button sm", onclick: move |_| delete_confirm.set(false),
                                    Icon { kind: IconKind::Close, size: 16 }
                                }
                            }
                            div { class: "modal-body",
                                p { "Permanently delete \"{target_path}\" from your vault?" }
                            }
                            div { class: "modal-footer",
                                button { class: "button secondary sm", onclick: move |_| delete_confirm.set(false), "Cancel" }
                                button {
                                    class: "button danger sm",
                                    onclick: {
                                        let api = api.clone();
                                        move |_| {
                                            let target = target_path.clone();
                                            let api = api.clone();
                                            spawn(async move {
                                                match api.delete_vault(&target).await {
                                                    Ok(_) => {
                                                        selected_path.set(None);
                                                        content.set(String::new());
                                                        saved_content.set(String::new());
                                                        toast.success("Note deleted");
                                                        if let Ok(notes) = api.list_vault().await {
                                                            items.set(notes);
                                                        }
                                                    }
                                                    Err(err) => toast.error(err),
                                                }
                                                delete_confirm.set(false);
                                            });
                                        }
                                    },
                                    "Delete"
                                }
                            }
                        }
                    }
                }
            }

            // Interactive SVG Knowledge Graph Modal
            if graph_open() {
                KnowledgeGraphModal {
                    notes: all_notes.clone(),
                    active_path: selected_path.read().clone(),
                    on_select: {
                        let api = api.clone();
                        move |path: String| {
                            let api = api.clone();
                            graph_open.set(false);
                            spawn(async move {
                                match api.read_vault(&path).await {
                                    Ok(note) => {
                                        content.set(note.content.clone());
                                        saved_content.set(note.content);
                                        selected_path.set(Some(path.clone()));
                                        rename_input.set(path);
                                    }
                                    Err(err) => toast.error(err),
                                }
                            });
                        }
                    },
                    on_close: move |_| graph_open.set(false),
                }
            }
        }
    }
}

#[component]
fn KeepCardView(
    note: KeepNote,
    on_edit: EventHandler<KeepNote>,
    on_toggle_pin: EventHandler<String>,
    on_color: EventHandler<(String, String)>,
    on_export_txt: EventHandler<KeepNote>,
    on_delete: EventHandler<String>,
) -> Element {
    let n_edit = note.clone();
    let n_export = note.clone();
    let id_pin = note.id.clone();
    let id_del = note.id.clone();

    rsx! {
        article { class: "keep-card keep-color-{note.color}",
            div { class: "keep-card-head",
                h3 {
                    class: "keep-card-title",
                    onclick: {
                        let n = n_edit.clone();
                        move |_| on_edit.call(n.clone())
                    },
                    if note.title.trim().is_empty() { "Quick Note" } else { "{note.title}" }
                }
                button {
                    class: if note.pinned { "keep-pin-btn active" } else { "keep-pin-btn" },
                    title: if note.pinned { "Unpin" } else { "Pin to top" },
                    onclick: move |_| on_toggle_pin.call(id_pin.clone()),
                    svg {
                        width: "14",
                        height: "14",
                        view_box: "0 0 24 24",
                        fill: if note.pinned { "currentColor" } else { "none" },
                        stroke: "currentColor",
                        stroke_width: "1.8",
                        "aria-hidden": "true",
                        path { d: "M12 17v5M9 3h6l-1 7 3 3v2H7v-2l3-3-1-7Z" }
                    }
                }
            }

            div {
                class: "keep-card-body",
                onclick: move |_| on_edit.call(n_edit.clone()),
                if note.body.trim().is_empty() {
                    span { class: "keep-empty-body", "Empty note — click to edit" }
                } else {
                    "{note.body}"
                }
            }

            div { class: "keep-card-footer",
                div { class: "keep-color-dots compact",
                    for &(cid, cname) in KEEP_COLORS {
                        {
                            let id_clr = note.id.clone();
                            let c_val = cid.to_string();
                            rsx! {
                                button {
                                    key: "{cid}",
                                    class: if note.color == cid { "keep-dot sm swatch-{cid} active" } else { "keep-dot sm swatch-{cid}" },
                                    title: "{cname}",
                                    onclick: move |_| on_color.call((id_clr.clone(), c_val.clone())),
                                }
                            }
                        }
                    }
                }
                div { class: "keep-card-actions",
                    button {
                        class: "keep-export-btn",
                        title: "Save copy into Vault as .txt file",
                        onclick: move |_| on_export_txt.call(n_export.clone()),
                        "→ .txt"
                    }
                    button {
                        class: "icon-button xs danger",
                        title: "Delete quick note",
                        onclick: move |_| on_delete.call(id_del.clone()),
                        Icon { kind: IconKind::Trash, size: 13 }
                    }
                }
            }
        }
    }
}

#[component]
fn VaultTreeNodes(
    nodes: Vec<VaultItem>,
    query: String,
    selected_path: Option<String>,
    collapsed: HashSet<String>,
    depth: usize,
    on_toggle_folder: EventHandler<String>,
    on_new_in_folder: EventHandler<String>,
    on_select_note: EventHandler<String>,
) -> Element {
    rsx! {
        for item in nodes {
            if item.item_type == "folder" {
                {
                    let folder_path = item.path.clone();
                    let folder_path_new = folder_path.clone();
                    let folder_path_toggle = folder_path.clone();
                    let is_collapsed = collapsed.contains(&folder_path);
                    let children = item.children.clone().unwrap_or_default();
                    let matches_folder = query.is_empty() || folder_contains_match(&item, &query);
                    if matches_folder {
                        rsx! {
                            div { key: "dir-{folder_path}", class: "tree-folder",
                                div {
                                    class: "tree-folder-row",
                                    style: "padding-left: {depth * 14 + 8}px;",
                                    onclick: move |_| on_toggle_folder.call(folder_path_toggle.clone()),
                                    span { class: "tree-chevron",
                                        if is_collapsed {
                                            Icon { kind: IconKind::ChevronRight, size: 14 }
                                        } else {
                                            Icon { kind: IconKind::ChevronLeft, size: 14, class: "rotate-neg-90".to_string() }
                                        }
                                    }
                                    Icon { kind: IconKind::Folder, size: 15 }
                                    span { class: "tree-label", "{item.name}" }
                                    button {
                                        class: "icon-button xs tree-add-btn",
                                        title: "New note in folder",
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            on_new_in_folder.call(folder_path_new.clone());
                                        },
                                        Icon { kind: IconKind::Plus, size: 12 }
                                    }
                                }
                                if !is_collapsed {
                                    VaultTreeNodes {
                                        nodes: children,
                                        query: query.clone(),
                                        selected_path: selected_path.clone(),
                                        collapsed: collapsed.clone(),
                                        depth: depth + 1,
                                        on_toggle_folder: on_toggle_folder,
                                        on_new_in_folder: on_new_in_folder,
                                        on_select_note: on_select_note,
                                    }
                                }
                            }
                        }
                    } else {
                        rsx! {}
                    }
                }
            } else {
                {
                    let note_path = item.path.clone();
                    let note_content = item.content.as_deref().unwrap_or("");
                    let matches = query.is_empty()
                        || note_path.to_lowercase().contains(&query)
                        || note_content.to_lowercase().contains(&query);
                    if matches {
                        let is_active = selected_path.as_deref() == Some(note_path.as_str());
                        let note_path_click = note_path.clone();
                        rsx! {
                            button {
                                key: "file-{note_path}",
                                class: if is_active { "note-link active" } else { "note-link" },
                                style: "padding-left: {depth * 14 + 12}px;",
                                onclick: move |_| on_select_note.call(note_path_click.clone()),
                                Icon { kind: IconKind::File, size: 15 }
                                span { class: "tree-label", "{item.name}" }
                            }
                        }
                    } else {
                        rsx! {}
                    }
                }
            }
        }
    }
}

#[component]
fn KnowledgeGraphModal(
    notes: Vec<FlatNote>,
    active_path: Option<String>,
    on_select: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let width = 760.0_f64;
    let height = 460.0_f64;

    use_effect(move || {
        spawn(async move {
            let _ = document::eval("if (window.__fastmojo_motion) window.__fastmojo_motion.drawKnowledgeGraph();");
        });
    });
    let cx = width / 2.0;
    let cy = height / 2.0;
    let count = notes.len().max(1);
    let radius = if count == 1 { 0.0 } else { 155.0 };

    let mut positions: HashMap<String, (f64, f64)> = HashMap::new();
    for (idx, note) in notes.iter().enumerate() {
        let angle = (idx as f64 / count as f64) * TAU - std::f64::consts::FRAC_PI_2;
        let x = cx + radius * angle.cos();
        let y = cy + radius * angle.sin();
        positions.insert(note.path.clone(), (x, y));
    }

    let mut edges: Vec<(f64, f64, f64, f64)> = Vec::new();
    for note in &notes {
        let Some(&(x1, y1)) = positions.get(&note.path) else { continue; };
        for target in extract_wikilinks(&note.content) {
            if let Some(target_path) = resolve_wikilink_path(&target, &notes) {
                if target_path != note.path {
                    if let Some(&(x2, y2)) = positions.get(&target_path) {
                        edges.push((x1, y1, x2, y2));
                    }
                }
            }
        }
    }

    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| on_close.call(()),
            div {
                class: "modal-dialog graph-dialog",
                onclick: move |e| e.stop_propagation(),
                div { class: "modal-header",
                    div {
                        h3 { "Knowledge Graph" }
                        p { class: "graph-subtitle", "{notes.len()} notes · {edges.len()} wikilink connections (click a node to open)" }
                    }
                    button { class: "icon-button sm", onclick: move |_| on_close.call(()),
                        Icon { kind: IconKind::Close, size: 16 }
                    }
                }
                div { class: "graph-stage",
                    if notes.is_empty() {
                        div { class: "empty-panel",
                            p { "Create notes with [[wikilinks]] to visualize your knowledge graph." }
                        }
                    } else {
                        svg {
                            class: "knowledge-graph-svg",
                            view_box: "0 0 760 460",
                            for (idx, (x1, y1, x2, y2)) in edges.iter().enumerate() {
                                line {
                                    key: "edge-{idx}",
                                    x1: "{x1}",
                                    y1: "{y1}",
                                    x2: "{x2}",
                                    y2: "{y2}",
                                    class: "graph-edge-line",
                                }
                            }
                            for note in &notes {
                                {
                                    let (x, y) = positions.get(&note.path).copied().unwrap_or((cx, cy));
                                    let is_active = active_path.as_deref() == Some(note.path.as_str());
                                    let label = strip_note_ext(&note.name);
                                    let path_click = note.path.clone();
                                    rsx! {
                                        g {
                                            key: "node-{note.path}",
                                            class: if is_active { "graph-node-group active" } else { "graph-node-group" },
                                            onclick: move |_| on_select.call(path_click.clone()),
                                            circle {
                                                cx: "{x}",
                                                cy: "{y}",
                                                r: if is_active { "18" } else { "14" },
                                                class: "graph-node-circle",
                                            }
                                            text {
                                                x: "{x}",
                                                y: "{y + 28.0}",
                                                text_anchor: "middle",
                                                class: "graph-node-label",
                                                "{label}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn folder_contains_match(item: &VaultItem, query: &str) -> bool {
    if item.name.to_lowercase().contains(query) {
        return true;
    }
    if let Some(children) = &item.children {
        for child in children {
            if child.item_type == "folder" && folder_contains_match(child, query) {
                return true;
            }
            if child.item_type == "file"
                && (child.path.to_lowercase().contains(query)
                    || child
                        .content
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(query))
            {
                return true;
            }
        }
    }
    false
}

fn collect_notes(items: &[VaultItem]) -> Vec<FlatNote> {
    let mut notes = Vec::new();
    for item in items {
        if item.item_type == "file" {
            notes.push(FlatNote {
                name: item.name.clone(),
                path: item.path.clone(),
                content: item.content.clone().unwrap_or_default(),
            });
        }
        if let Some(children) = &item.children {
            notes.extend(collect_notes(children));
        }
    }
    notes
}

fn extract_wikilinks(markdown: &str) -> Vec<String> {
    let mut links = BTreeSet::new();
    let mut rest = markdown;
    while let Some(start) = rest.find("[[") {
        let after_start = &rest[start + 2..];
        if let Some(end) = after_start.find("]]") {
            let raw = after_start[..end].trim();
            let target = raw.split('|').next().unwrap_or(raw).trim();
            if !target.is_empty() && !target.contains('\n') {
                links.insert(target.to_string());
            }
            rest = &after_start[end + 2..];
        } else {
            break;
        }
    }
    links.into_iter().collect()
}

fn resolve_wikilink_path(target: &str, notes: &[FlatNote]) -> Option<String> {
    let normalized = target.trim().replace('\\', "/");
    let lower = normalized.to_lowercase();
    let candidates = if lower.ends_with(".md") || lower.ends_with(".txt") {
        vec![lower]
    } else {
        vec![format!("{lower}.md"), format!("{lower}.txt")]
    };
    for cand in candidates {
        for note in notes {
            if note.path.to_lowercase() == cand || note.name.to_lowercase() == cand {
                return Some(note.path.clone());
            }
        }
    }
    None
}

fn compute_backlinks(current_path: &str, notes: &[FlatNote]) -> Vec<FlatNote> {
    let mut result = Vec::new();
    for note in notes {
        if note.path == current_path {
            continue;
        }
        let links = extract_wikilinks(&note.content);
        if links
            .iter()
            .any(|link| resolve_wikilink_path(link, notes).as_deref() == Some(current_path))
        {
            result.push(note.clone());
        }
    }
    result
}

/// Convert Markdown to sanitized HTML (escaping raw HTML blocks/tags) and highlight [[wikilinks]].
pub(crate) fn render_safe_markdown(markdown: &str) -> String {
    let parser = Parser::new_ext(markdown, Options::all()).map(|event| match event {
        Event::Html(raw) | Event::InlineHtml(raw) => Event::Text(raw),
        other => other,
    });
    let mut raw_html = String::new();
    html::push_html(&mut raw_html, parser);
    highlight_wikilinks_in_html(&raw_html)
}

fn highlight_wikilinks_in_html(html_input: &str) -> String {
    let mut out = String::with_capacity(html_input.len());
    let mut rest = html_input;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("]]") {
            let inner = &after[..end];
            if !inner.contains('<') && !inner.contains('\n') && !inner.trim().is_empty() {
                out.push_str("<span class=\"wikilink-inline\">[[");
                out.push_str(inner);
                out.push_str("]]</span>");
                rest = &after[end + 2..];
                continue;
            }
        }
        out.push_str("[[");
        rest = after;
    }
    out.push_str(rest);
    out
}

fn count_vault_files(items: &[crate::api::VaultItem]) -> usize {
    items.iter().fold(0, |acc, item| {
        let self_count = usize::from(item.item_type == "file");
        let child_count = item.children.as_deref().map(count_vault_files).unwrap_or(0);
        acc + self_count + child_count
    })
}
