//! The Settings panel: lists the shortcuts and lets the user change them, chooses which panel
//! buttons are shown (Button settings), and holds the View and theme menus.
//!
//! Recording works through the keyboard listener in `keys.rs`: while `recording` is set,
//! the next combo pressed is sent to the app instead of acting, and the app assigns it
//! (see `main.rs`).

use dioxus::prelude::*;

use crate::buttons::{self, Button, Section};
use crate::configio::UiSettings;
use crate::keys::{self, Action, Keybinds};

/// The search box: finds the typed text in what the panel shows (the shortcuts, the
/// editor or Button settings; an open View or theme menu instead, while one is open) and
/// marks every match with a box drawn over it, the current one brighter. The boxes live in
/// a layer of their own on the page body, outside what the app renders, so the app's own
/// updates of the panel are untouched; they follow scrolling, resizing and changes to the
/// panel. It reports `[current, count]` (current from 1; 0 without matches).
const SEARCH_JS: &str = r#"
(() => {
    if (window.__recvrveSettingsSearch) window.__recvrveSettingsSearch.clear();
    let term = '', index = 0, ranges = [], observer = null, observed = null, pending = false;
    let layer = null;
    const panel = () => document.querySelector('.modal.help');
    // An open menu is what's being looked at; otherwise the whole panel.
    const scope = () => {
        const p = panel();
        return p && (p.querySelector('.menu') || p);
    };
    const report = () => dioxus.send([ranges.length ? index + 1 : 0, ranges.length]);
    function collect() {
        ranges = [];
        const r = scope();
        if (!r || !term) return;
        const needle = term.toLowerCase();
        const walker = document.createTreeWalker(r, NodeFilter.SHOW_TEXT, {
            acceptNode(n) {
                const p = n.parentElement;
                if (!p || p.closest('.settings-search')) return NodeFilter.FILTER_REJECT;
                return p.getClientRects().length ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
            }
        });
        for (let n = walker.nextNode(); n; n = walker.nextNode()) {
            const text = n.data.toLowerCase();
            for (let i = text.indexOf(needle); i !== -1; i = text.indexOf(needle, i + needle.length)) {
                const range = document.createRange();
                range.setStart(n, i);
                range.setEnd(n, i + needle.length);
                ranges.push(range);
            }
        }
    }
    // The part of the window where a match can be seen: inside every scrolling box it is in.
    function clipOf(el) {
        let c = { left: 0, top: 0, right: window.innerWidth, bottom: window.innerHeight };
        for (let e = el; e && e !== document.body; e = e.parentElement) {
            const st = getComputedStyle(e);
            if (/(auto|scroll|hidden)/.test(st.overflow + st.overflowX + st.overflowY)) {
                const b = e.getBoundingClientRect();
                c = { left: Math.max(c.left, b.left), top: Math.max(c.top, b.top),
                      right: Math.min(c.right, b.right), bottom: Math.min(c.bottom, b.bottom) };
            }
        }
        return c;
    }
    function draw() {
        if (!layer || !layer.isConnected) {
            layer = document.createElement('div');
            layer.className = 'settings-search-layer';
            document.body.appendChild(layer);
        }
        layer.textContent = '';
        ranges.forEach((range, i) => {
            const el = range.startContainer.parentElement;
            if (!el || !el.isConnected) return;
            const clip = clipOf(el);
            for (const r of range.getClientRects()) {
                const left = Math.max(r.left, clip.left), right = Math.min(r.right, clip.right);
                const top = Math.max(r.top, clip.top), bottom = Math.min(r.bottom, clip.bottom);
                if (right <= left || bottom <= top) continue;
                const box = document.createElement('div');
                box.className = i === index ? 'settings-search-mark current' : 'settings-search-mark';
                box.style.cssText = `left:${left - 1}px;top:${top}px;width:${right - left + 2}px;height:${bottom - top}px`;
                layer.appendChild(box);
            }
        });
    }
    function paint(scroll) {
        if (index >= ranges.length) index = 0;
        if (scroll && ranges.length) {
            const el = ranges[index].startContainer.parentElement;
            if (el) el.scrollIntoView({ block: 'nearest' });
        }
        draw();
        report();
    }
    function redraw() {
        if (!term || pending) return;
        pending = true;
        requestAnimationFrame(() => { pending = false; draw(); });
    }
    function again() {
        if (!term || pending) return;
        pending = true;
        requestAnimationFrame(() => { pending = false; collect(); paint(false); });
    }
    function watch() {
        const r = panel();
        if (r === observed) return;
        if (observer) observer.disconnect();
        observed = r;
        if (!r) return;
        observer = new MutationObserver(again);
        observer.observe(r, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ['class', 'style'] });
    }
    window.addEventListener('scroll', redraw, true);
    window.addEventListener('resize', redraw);
    window.__recvrveSettingsSearch = {
        set(t) { term = t.trim(); index = 0; watch(); collect(); paint(true); },
        step(d) { if (!ranges.length) return; index = (index + d + ranges.length) % ranges.length; paint(true); },
        clear() {
            term = ''; ranges = [];
            if (observer) observer.disconnect();
            observer = null; observed = null;
            window.removeEventListener('scroll', redraw, true);
            window.removeEventListener('resize', redraw);
            if (layer) layer.remove();
            layer = null;
        },
    };
})();
"#;

fn search_call(code: String) {
    document::eval(&format!(
        "window.__recvrveSettingsSearch && window.__recvrveSettingsSearch.{code};"
    ));
}

/// The action being recorded and the slot the new combo replaces (`None` adds one).
pub type RecordTarget = (Action, Option<usize>);

/// Mouse actions and the fixed Esc key, shown above the keyboard shortcuts.
/// What a branch click does, for the Settings panel and the editor.
const BRANCH_HELP: &str =
    "Add a champion or group as a branch without moving; on release, select the last one clicked";

/// What a copy click does, for the Settings panel and the editor.
const COPY_HELP: &str = "Copy the selected node and everything below it with the clicked champion or group in its place (into the sibling that already has it)";

const FIXED_HELP: [(&str, &str); 6] = [
    ("Alt + drag node onto node", "Swap the two nodes' values"),
    ("Click", "Choose a champion (follows an existing branch)"),
    (
        "Click pick/ban slot",
        "Sandbox mode: champions clicked or dropped there each make a new line (again: empty it)",
    ),
    ("Middle-click pick", "Edit its role tags"),
    ("Right-click node", "Delete that node and its subtree"),
    ("Esc", "Close popups and editors, then leave fullscreen"),
];

/// Saves `binds`, reporting a failure in `message`.
pub fn persist(binds: &Keybinds, mut message: Signal<Option<String>>) {
    if let Err(e) = binds.save() {
        message.set(Some(format!(
            "Could not save {}: {e}",
            keys::path().display()
        )));
    }
}

/// The message after a combo moved from `from` to another action.
pub fn moved_message(binds: &Keybinds, combo: &keys::Combo, from: Action) -> String {
    let rest = if binds.get(from).is_empty() {
        " It has no shortcut now."
    } else {
        ""
    };
    format!(
        "{} was taken from \"{}\".{rest}",
        combo.display(),
        from.description()
    )
}

/// What the Settings panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Shortcuts,
    Customize,
    Buttons,
}

#[component]
pub fn ShortcutsPanel(
    keybinds: Signal<Keybinds>,
    recording: Signal<Option<RecordTarget>>,
    message: Signal<Option<String>>,
    ui_settings: Signal<UiSettings>,
    /// Saves the UI settings after a button is shown or hidden.
    on_settings: EventHandler<()>,
    /// The View and theme menus, next to Customize and Button settings.
    menus: Element,
    on_close: EventHandler<()>,
) -> Element {
    let mut mode = use_signal(|| Mode::Shortcuts);
    // The search box (see SEARCH_JS) and what it found: the current match and the count.
    let mut search = use_signal(String::new);
    let mut found = use_signal(|| (0usize, 0usize));
    use_future(move || async move {
        let mut js = document::eval(SEARCH_JS);
        while let Ok([current, count]) = js.recv::<[usize; 2]>().await {
            found.set((current, count));
        }
    });
    use_drop(|| search_call("clear()".into()));
    // Search again when the text or the panel's view changes.
    use_effect(move || {
        let term = search();
        let _ = mode();
        let json = serde_json::to_string(&term).unwrap_or_default();
        search_call(format!("set({json})"));
    });
    let editing = move || mode() == Mode::Customize;
    let binds = keybinds.read();
    let rec = recording();
    let all_default = *binds == Keybinds::default();

    let mut start = move |target: RecordTarget| {
        message.set(None);
        recording.set(Some(target));
    };

    let body = if mode() == Mode::Buttons {
        let overrides = ui_settings.read().buttons.clone();
        rsx! {
            div { class: "btn-settings",
                for section in Section::ALL {
                    div { class: "btn-section", key: "{section.label()}",
                        h3 { class: "btn-section-title", "{section.label()}" }
                        for b in Button::ALL.into_iter().filter(|b| b.section() == section) {
                            {
                                let on = buttons::shown(&overrides, b);
                                let combos: Vec<String> = match b.action() {
                                    Some(Action::ToggleFilter(_)) => {
                                        let first = binds.get(Action::ToggleFilter(0)).first().map(|c| c.display());
                                        let last = binds.get(Action::ToggleFilter(8)).first().map(|c| c.display());
                                        match (first, last) {
                                            (Some(f), Some(l)) => vec![format!("{f} … {l}")],
                                            (Some(f), None) => vec![f],
                                            _ => Vec::new(),
                                        }
                                    }
                                    Some(a) => binds.get(a).iter().map(|c| c.display()).collect(),
                                    None => Vec::new(),
                                };
                                rsx! {
                                    label {
                                        key: "{b.id()}",
                                        class: if on { "btn-toggle on" } else { "btn-toggle" },
                                        title: if on { "Shown: click to hide it" } else { "Hidden: click to show it" },
                                        input {
                                            r#type: "checkbox",
                                            checked: on,
                                            onchange: move |e| {
                                                buttons::set_shown(&mut ui_settings.write().buttons, b, e.checked());
                                                on_settings.call(());
                                            },
                                        }
                                        span { class: "btn-toggle-name", "{b.label()}" }
                                        span { class: "btn-toggle-keys",
                                            for (i, c) in combos.iter().enumerate() {
                                                if i > 0 { " / " }
                                                kbd { "{c}" }
                                            }
                                            if b.default_shown() != on {
                                                span { class: "btn-toggle-changed", title: "Not the default", "•" }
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
    } else if editing() {
        rsx! {
            div { class: "kb-list",
                div { class: "kb-row", key: "branch-click",
                    span { class: "kb-what", "{BRANCH_HELP} (hold, then click)" }
                    div { class: "kb-combos",
                        for mods in keys::ClickMods::options() {
                            button {
                                key: "{mods.id()}",
                                class: if binds.branch_click == mods { "btn small active" } else { "btn small" },
                                title: "Hold {mods.display()} and click",
                                onclick: move |_| {
                                    recording.set(None);
                                    if keybinds.peek().copy_click == mods {
                                        message.set(Some(format!("{} is the copy click. Give that another one first.", mods.display())));
                                        return;
                                    }
                                    message.set(None);
                                    keybinds.write().branch_click = mods;
                                    persist(&keybinds.peek(), message);
                                },
                                "{mods.display()}"
                            }
                        }
                    }
                    button {
                        class: "btn small",
                        title: "Back to the default (Shift)",
                        disabled: binds.branch_click == keys::ClickMods::SHIFT,
                        onclick: move |_| {
                            if keybinds.peek().copy_click == keys::ClickMods::SHIFT {
                                message.set(Some("Shift is the copy click. Give that another one first.".into()));
                                return;
                            }
                            keybinds.write().branch_click = keys::ClickMods::SHIFT;
                            persist(&keybinds.peek(), message);
                        },
                        "Reset"
                    }
                }
                div { class: "kb-row", key: "copy-click",
                    span { class: "kb-what", "{COPY_HELP} (hold, then click)" }
                    div { class: "kb-combos",
                        for mods in keys::ClickMods::options() {
                            button {
                                key: "{mods.id()}",
                                class: if binds.copy_click == mods { "btn small active" } else { "btn small" },
                                title: "Hold {mods.display()} and click",
                                onclick: move |_| {
                                    recording.set(None);
                                    if keybinds.peek().branch_click == mods {
                                        message.set(Some(format!("{} is the branch click. Give that another one first.", mods.display())));
                                        return;
                                    }
                                    message.set(None);
                                    keybinds.write().copy_click = mods;
                                    persist(&keybinds.peek(), message);
                                },
                                "{mods.display()}"
                            }
                        }
                    }
                    button {
                        class: "btn small",
                        title: "Back to the default (Ctrl)",
                        disabled: binds.copy_click == keys::ClickMods::CTRL,
                        onclick: move |_| {
                            if keybinds.peek().branch_click == keys::ClickMods::CTRL {
                                message.set(Some("Ctrl is the branch click. Give that another one first.".into()));
                                return;
                            }
                            keybinds.write().copy_click = keys::ClickMods::CTRL;
                            persist(&keybinds.peek(), message);
                        },
                        "Reset"
                    }
                }
                for action in Action::all() {
                    {
                        let combos = binds.get(action).to_vec();
                        let adding = rec == Some((action, None));
                        let row_class = if rec.is_some_and(|(a, _)| a == action) { "kb-row recording" } else { "kb-row" };
                        rsx! {
                            div { class: row_class, key: "{action.id()}",
                                span { class: "kb-what", "{action.description()}" }
                                div { class: "kb-combos",
                                    for (i, combo) in combos.into_iter().enumerate() {
                                        {
                                            let now = rec == Some((action, Some(i)));
                                            rsx! {
                                                span { class: if now { "kb-chip recording" } else { "kb-chip" }, key: "{i}",
                                                    button {
                                                        class: "kb-key",
                                                        title: "Click, then press the new keys",
                                                        onclick: move |_| start((action, Some(i))),
                                                        if now { "Press keys…" } else { "{combo.display()}" }
                                                    }
                                                    button {
                                                        class: "kb-remove",
                                                        title: "Remove this shortcut",
                                                        onclick: move |_| {
                                                            recording.set(None);
                                                            keybinds.write().remove(action, i);
                                                            persist(&keybinds.peek(), message);
                                                        },
                                                        "×"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if adding {
                                        span { class: "kb-chip recording",
                                            span { class: "kb-key", "Press keys…" }
                                        }
                                    } else if binds.get(action).is_empty() {
                                        span { class: "kb-none", "none" }
                                    }
                                    button {
                                        class: "btn small kb-add",
                                        title: "Add a shortcut",
                                        onclick: move |_| start((action, None)),
                                        "+"
                                    }
                                }
                                button {
                                    class: "btn small",
                                    title: "Back to the default shortcut",
                                    disabled: binds.is_default(action),
                                    onclick: move |_| {
                                        recording.set(None);
                                        let moved = keybinds.write().reset(action);
                                        let b = keybinds.peek();
                                        persist(&b, message);
                                        if !moved.is_empty() {
                                            let names: Vec<String> = moved.iter().map(|a| format!("\"{}\"", a.description())).collect();
                                            message.set(Some(format!("Taken back from {}.", names.join(", "))));
                                        }
                                    },
                                    "Reset"
                                }
                            }
                        }
                    }
                }
            }
        }
    } else {
        let rows = binds.help_rows();
        rsx! {
            div { class: "help-list",
                for (combo, what) in [
                    (format!("{} + Click", binds.branch_click.display()), BRANCH_HELP.to_string()),
                    (
                        format!("{} + Click Empty", binds.branch_click.display()),
                        "Add another empty branch, even if one exists".to_string(),
                    ),
                    (format!("{} + Click", binds.copy_click.display()), COPY_HELP.to_string()),
                ]
                    .into_iter()
                    .chain(FIXED_HELP.iter().map(|(c, w)| (c.to_string(), w.to_string())))
                {
                    div { class: "help-row", key: "{combo}",
                        span { class: "help-keys", kbd { "{combo}" } }
                        span { "{what}" }
                    }
                }
                for (combos, what) in rows {
                    div { class: "help-row", key: "{what}",
                        span { class: "help-keys",
                            if combos.is_empty() {
                                span { class: "kb-none", "none" }
                            }
                            for (i, c) in combos.iter().enumerate() {
                                if i > 0 { " / " }
                                kbd { "{c}" }
                            }
                        }
                        span { "{what}" }
                    }
                }
            }
        }
    };

    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| on_close.call(()),
            div {
                class: "modal help",
                onclick: move |e| e.stop_propagation(),
                button {
                    class: "modal-close",
                    title: "Close",
                    onclick: move |_| on_close.call(()),
                    "×"
                }
                div { class: "help-head",
                    h2 { class: "help-title",
                        if mode() == Mode::Buttons { "Button settings" } else { "Keyboard shortcuts" }
                    }
                    button {
                        class: if editing() { "btn small active" } else { "btn small" },
                        title: "Change the shortcuts",
                        onclick: move |_| {
                            recording.set(None);
                            message.set(None);
                            mode.set(if editing() { Mode::Shortcuts } else { Mode::Customize });
                        },
                        if editing() { "Done" } else { "Customize" }
                    }
                    button {
                        class: if mode() == Mode::Buttons { "btn small active" } else { "btn small" },
                        title: "Choose which buttons the panels show",
                        onclick: move |_| {
                            recording.set(None);
                            message.set(None);
                            mode.set(if mode() == Mode::Buttons { Mode::Shortcuts } else { Mode::Buttons });
                        },
                        if mode() == Mode::Buttons { "Done" } else { "Button settings" }
                    }
                    {menus}
                    div { class: "settings-search",
                        input {
                            r#type: "search",
                            placeholder: "Search settings",
                            "aria-label": "Search settings",
                            spellcheck: "false",
                            value: "{search}",
                            oninput: move |e| search.set(e.value()),
                            onkeydown: move |e: KeyboardEvent| {
                                if e.key() == Key::Enter {
                                    e.prevent_default();
                                    let back = e.modifiers().contains(Modifiers::SHIFT);
                                    search_call(format!("step({})", if back { -1 } else { 1 }));
                                }
                            },
                        }
                        if !search.read().trim().is_empty() {
                            span {
                                class: "settings-search-count",
                                title: "Enter: next match, Shift + Enter: previous",
                                match found() {
                                    (_, 0) => "No matches".to_string(),
                                    (current, count) => format!("{current} of {count}"),
                                }
                            }
                        }
                    }
                }
                div { class: "help-body", {body} }
                if editing() {
                    if let Some(m) = message() {
                        p { class: "kb-message", "{m}" }
                    }
                    div { class: "help-foot",
                        p { class: "help-note",
                            "Click a shortcut and press the new keys (Esc cancels). A shortcut needs at least two keys pressed together, such as Ctrl + K or Shift + K. A shortcut already in use moves here. Changes are saved to config/keybinds.json."
                        }
                        button {
                            class: "btn small",
                            disabled: all_default,
                            title: "Every shortcut back to its default",
                            onclick: move |_| {
                                recording.set(None);
                                keybinds.set(Keybinds::default());
                                persist(&keybinds.peek(), message);
                                message.set(Some("All shortcuts are back to their defaults.".into()));
                            },
                            "Reset all"
                        }
                    }
                } else if mode() == Mode::Buttons {
                    div { class: "help-foot",
                        p { class: "help-note",
                            "Hidden buttons leave their panel; shown again, they come back in their usual place. Their shortcuts work either way. Changes are saved to config/settings.json."
                        }
                        button {
                            class: "btn small",
                            disabled: Button::ALL.iter().all(|&b| buttons::shown(&ui_settings.read().buttons, b)),
                            title: "Show every button",
                            onclick: move |_| {
                                buttons::show_all(&mut ui_settings.write().buttons);
                                on_settings.call(());
                            },
                            "Show all"
                        }
                        button {
                            class: "btn small",
                            disabled: ui_settings.read().buttons.is_empty(),
                            title: "Every button back to its default",
                            onclick: move |_| {
                                ui_settings.write().buttons.clear();
                                on_settings.call(());
                            },
                            "Reset to defaults"
                        }
                    }
                } else {
                    p { class: "help-note",
                        "Plain letters are never shortcuts, so you can always type in the search box. Delete only removes nodes while no text field is focused. Ctrl + C, Ctrl + Z and Ctrl + Y act on text while a text field is focused, and nothing works as a shortcut inside the share box."
                    }
                }
            }
        }
    }
}
