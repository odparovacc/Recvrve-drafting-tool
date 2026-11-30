//! Updates (see update.rs): the top bar button while a new version is around, the update
//! window, and the Updates part of the settings menu.

use super::*;
use crate::update::{self, Mode, Status};

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// One line on how updates stand, for the settings menu.
pub fn status_line(status: &Status) -> String {
    match status {
        Status::Idle => format!("Recvrve {}", update::CURRENT),
        Status::Checking => "Looking for updates…".into(),
        Status::UpToDate => format!("Recvrve {} is up to date", update::CURRENT),
        Status::Available(m) => format!("Recvrve {} is available", m.version),
        Status::Downloading { manifest, done } => format!(
            "Downloading {}… {}%",
            manifest.version,
            done * 100 / manifest.size.max(1)
        ),
        Status::Ready { manifest, .. } => format!(
            "Recvrve {} installs when you close the app",
            manifest.version
        ),
        Status::Failed(e) => e.clone(),
    }
}

/// The top bar button: shown while a newer version is available, downloading or ready.
#[component]
pub fn UpdateButton() -> Element {
    let ctx = use_context::<Ctx>();
    let mut update_open = ctx.update_open;
    let status = ctx.update_status.read();
    let (label, class) = match &*status {
        Status::Available(m) => (format!("Update to {}", m.version), "btn update-btn"),
        Status::Downloading { manifest, done } => (
            format!("Updating… {}%", done * 100 / manifest.size.max(1)),
            "btn update-btn",
        ),
        Status::Ready { .. } => ("Update ready".to_string(), "btn update-btn ready"),
        _ => return rsx! {},
    };
    rsx! {
        button {
            class,
            title: status_line(&status),
            onclick: move |_| update_open.set(true),
            "{label}"
        }
    }
}

/// What's new and what to do about it.
#[component]
pub fn UpdateWindow() -> Element {
    let ctx = use_context::<Ctx>();
    let act = ctx.act;
    let mut update_open = ctx.update_open;
    if !update_open() {
        return rsx! {};
    }
    let status = ctx.update_status.read().clone();
    let in_room = ctx.versus.read().as_ref().is_some_and(|s| s.live());
    let manifest = status.manifest().cloned();
    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| update_open.set(false),
            div {
                class: "modal update-window",
                onclick: move |e| e.stop_propagation(),
                h2 { class: "help-title",
                    match &manifest {
                        Some(m) => format!("Recvrve {}", m.version),
                        None => "Updates".to_string(),
                    }
                }
                p { class: "modal-text muted", "You have {update::CURRENT}." }
                if let Some(m) = &manifest {
                    if !m.notes.is_empty() {
                        div { class: "update-notes", "{m.notes}" }
                    }
                }
                match &status {
                    Status::Available(m) => rsx! {
                        p { class: "modal-text", "The download is {megabytes(m.size)}. It installs when you close Recvrve, or right away with Restart now." }
                        div { class: "modal-buttons",
                            button {
                                class: "btn primary",
                                onclick: move |_| update::download_now(),
                                "Download"
                            }
                            button { class: "btn", onclick: move |_| update_open.set(false), "Later" }
                        }
                    },
                    Status::Downloading { manifest, done } => rsx! {
                        div { class: "update-progress",
                            div {
                                class: "update-progress-bar",
                                style: "width: {done * 100 / manifest.size.max(1)}%",
                            }
                        }
                        p { class: "modal-text muted", "{megabytes(*done)} of {megabytes(manifest.size)}" }
                        div { class: "modal-buttons",
                            button { class: "btn", onclick: move |_| update_open.set(false), "Hide" }
                        }
                    },
                    Status::Ready { .. } => rsx! {
                        p { class: "modal-text", "Downloaded and checked. It installs when you close Recvrve; Restart now closes every window (asking about unsaved tabs), installs and opens the new version." }
                        div { class: "modal-buttons",
                            button {
                                class: "btn primary",
                                disabled: in_room,
                                title: if in_room { "Leave the versus room first" } else { "" },
                                onclick: move |_| act.update_restart.call(()),
                                "Restart now"
                            }
                            button { class: "btn", onclick: move |_| update_open.set(false), "When I close Recvrve" }
                        }
                    },
                    other => rsx! {
                        p { class: "modal-text", "{status_line(other)}" }
                        if matches!(other, Status::Failed(_)) {
                            p { class: "modal-text muted", "New versions can also be downloaded from {update::RELEASES_PAGE}" }
                        }
                        div { class: "modal-buttons",
                            button { class: "btn", onclick: move |_| update::check_now(), "Check again" }
                            button { class: "btn", onclick: move |_| update_open.set(false), "Close" }
                        }
                    },
                }
            }
        }
    }
}

/// The Updates part of the settings menu (installed copies only).
#[component]
pub fn UpdateSettings() -> Element {
    let ctx = use_context::<Ctx>();
    let act = ctx.act;
    let mut ui_settings = ctx.ui_settings;
    let mut update_open = ctx.update_open;
    if !update::enabled() {
        return rsx! {};
    }
    let status = ctx.update_status.read().clone();
    let busy = matches!(status, Status::Checking | Status::Downloading { .. });
    let has_update = status.manifest().is_some();
    rsx! {
        div { class: "menu-separator" }
        div { class: "menu-heading", "Updates" }
        for (label, mode, tip) in [
            ("Automatic", Mode::Automatic, "Download new versions in the background; they install when you close Recvrve"),
            ("Ask first", Mode::Ask, "Show when a new version is out; download it when you say so"),
            ("Off", Mode::Off, "Don't look for new versions (Check for updates still does)"),
        ] {
            label { key: "{label}", class: "menu-item menu-check", title: tip,
                input {
                    r#type: "radio",
                    name: "updates",
                    checked: ui_settings.read().update_mode == mode,
                    onchange: move |_| {
                        ui_settings.write().update_mode = mode;
                        act.save_settings.call(());
                    },
                }
                "{label}"
            }
        }
        div { class: "menu-note", "{status_line(&status)}" }
        if has_update {
            button {
                class: "menu-item",
                onclick: move |_| update_open.set(true),
                "Show the update"
            }
        } else {
            button {
                class: "menu-item",
                disabled: busy,
                onclick: move |_| update::check_now(),
                "Check for updates"
            }
        }
    }
}
