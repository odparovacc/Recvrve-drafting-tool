//! The Help popup: how to get started, and the way to the full guide (the README). The
//! shortcuts, button settings, view and theme are in the Settings panel (the ⚙ button).

use super::*;

/// The cogwheel on the Settings button.
#[component]
pub fn CogIcon() -> Element {
    rsx! {
        svg {
            class: "cog-icon",
            view_box: "0 0 24 24",
            width: "16",
            height: "16",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "2",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            "aria-hidden": "true",
            circle { cx: "12", cy: "12", r: "3" }
            path { d: "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.08a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.08a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.08a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" }
        }
    }
}

#[component]
pub fn HelpWindow() -> Element {
    let ctx = use_context::<Ctx>();
    let act = ctx.act;
    let mut guide_open = ctx.guide_open;
    let mut help_open = ctx.help_open;
    if !guide_open() {
        return rsx! {};
    }
    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| guide_open.set(false),
            div {
                class: "modal help-window",
                onclick: move |e| e.stop_propagation(),
                h2 { class: "help-title", "Getting started" }
                div { class: "help-guide",
                    p {
                        "To get a feel for the app, start by clicking on the champions in the selection panel, and try holding "
                        b { "Shift" }
                        " while clicking as well. Create a branch, move into one of its earlier phases and try holding "
                        b { "Control" }
                        " while clicking a champion."
                    }
                    p {
                        "You can select a champion by clicking a phase in one of the side panels and selecting a champion. You can delete branches by right-clicking them, or by selecting them and pressing "
                        b { "Delete" }
                        "."
                    }
                    p {
                        "To set a node to an empty value, select it in the graph and press "
                        b { "Alt + O" }
                        ". To change its value, press "
                        b { "Alt + W" }
                        " and select the new champion or representational group. You can select several nodes at the same depth as the selected node by dragging a box over them, starting on empty space in the graph. Hide or unhide a node's branches by selecting it and pressing "
                        b { "Alt + H" }
                        "."
                    }
                    p {
                        "For more features, either open the full guide (the README) or browse the Settings (the ⚙ button)."
                    }
                }
                div { class: "modal-buttons",
                    button {
                        class: "btn primary",
                        title: "{crate::links::README_URL}",
                        onclick: move |_| {
                            if let Err(e) = crate::links::open(crate::links::README_URL) {
                                act.show_notice.call(format!("Could not open the browser ({e}). The guide is at {}", crate::links::README_URL));
                            }
                        },
                        "Open the full guide"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            guide_open.set(false);
                            help_open.set(true);
                        },
                        "Settings"
                    }
                    button { class: "btn", onclick: move |_| guide_open.set(false), "Close" }
                }
            }
        }
    }
}
