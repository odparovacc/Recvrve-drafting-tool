//! Versus mode's panels: the status bar under the top bar while in a room, the Versus
//! window (create, join, lobby, server), and the takeback and role prompts.

use super::*;
use crate::versus::protocol::{
    ClientMsg, FearlessMode, Phase, Role, Seat, Settings, Side, State, You,
};
use crate::versus::{Session, Status};

/// "Blue Pick 2".
fn step_label(step: usize) -> String {
    DRAFT_ORDER.get(step).map_or_else(String::new, |s| {
        format!("{} {} {}", s.team.label(), s.action.label(), s.number)
    })
}

/// The champion of action `i` of the current game, or "no ban".
fn action_name(actions: &[Option<String>], i: usize) -> &'static str {
    actions
        .get(i)
        .and_then(|a| a.as_deref())
        .and_then(crate::versus::value_of_key)
        .and_then(champions::by_value)
        .map_or("no ban", |c| c.name)
}

/// Action `i` of the current game: "Ahri at Blue pick 1" ("no ban at ...").
fn action_text(actions: &[Option<String>], i: usize) -> String {
    format!("{} at {}", action_name(actions, i), step_label(i))
}

fn clock(d: std::time::Duration) -> String {
    let s = d.as_secs_f64().ceil() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// What the room is waiting for, in a few words.
fn phase_text(s: &Session) -> String {
    match &s.status {
        Status::Connecting => return "Connecting…".into(),
        Status::Reconnecting(n) => return format!("Connection lost, reconnecting (attempt {n})…"),
        Status::Ended(why) => return why.clone(),
        Status::Live => {}
    }
    let Some(state) = &s.state else {
        return "Connecting…".into();
    };
    let me = s.seat();
    match state.phase {
        Phase::Lobby if state.players.guest.is_none() => "Waiting for the opponent to join".into(),
        Phase::Lobby | Phase::Done => {
            let waiting: Vec<String> = [Seat::Host, Seat::Guest]
                .into_iter()
                .filter(|&seat| state.players.get(seat).is_some_and(|p| !p.ready))
                .map(|seat| {
                    if Some(seat) == me {
                        "you".to_string()
                    } else {
                        s.name_of(seat)
                    }
                })
                .collect();
            let what = if state.phase == Phase::Done {
                format!("Game {} is over. Next game", state.game)
            } else {
                "The draft".to_string()
            };
            if waiting.is_empty() {
                format!("{what} starts")
            } else {
                format!(
                    "{what} starts when ready: waiting for {}",
                    waiting.join(" and ")
                )
            }
        }
        Phase::Draft => match state.turn() {
            Some((step, seat)) if Some(seat) == me => format!("Your turn: {}", step_label(step)),
            Some((step, seat)) => format!("{} is choosing {}", s.name_of(seat), step_label(step)),
            None => String::new(),
        },
        Phase::Roles => match me {
            Some(seat) if !state.role_status.get(seat) => "Choose your roles".into(),
            _ => "Choosing roles".into(),
        },
        Phase::Over => "The series is over".into(),
    }
}

/// The status bar under the top bar while this window is in a versus room.
#[component]
pub fn VersusBar() -> Element {
    let ctx = use_context::<Ctx>();
    let Ctx {
        versus,
        mut versus_open,
        fullscreen,
        act,
        ..
    } = ctx;
    // The takeback list is open.
    let mut takeback_menu = use_signal(|| false);
    // Counts the timer down.
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            if versus
                .peek()
                .as_ref()
                .is_some_and(|s| s.remaining().is_some())
            {
                tick += 1;
            }
        }
    });
    let _ = tick();
    let session = versus.read();
    let Some(s) = session.as_ref() else {
        return rsx! {};
    };
    if fullscreen() {
        return rsx! {};
    }
    let me = s.seat();
    let state = s.live_state();
    let text = phase_text(s);
    let timer = s.remaining().map(clock);
    let urgent = s.remaining().is_some_and(|d| d.as_secs() < 10);
    let player = |seat: Seat| -> (String, bool, bool) {
        let p = s.state.as_ref().and_then(|st| st.players.get(seat));
        (
            s.name_of(seat),
            p.is_some_and(|p| p.online),
            Some(seat) == me,
        )
    };
    let sides = s.state.as_ref().map(|st| st.sides);
    let can_ready = me.is_some()
        && state.is_some_and(|st| {
            matches!(st.phase, Phase::Lobby | Phase::Done) && st.players.guest.is_some()
        });
    let ready_now = me
        .zip(state)
        .and_then(|(seat, st)| st.players.get(seat).map(|p| p.ready))
        .unwrap_or(false);
    let can_takeback = me.is_some()
        && state.is_some_and(|st| {
            matches!(st.phase, Phase::Draft | Phase::Roles)
                && !st.actions.is_empty()
                && st.takeback.is_none()
        });
    let waiting_takeback = me.is_some() && state.is_some_and(|st| st.takeback == me);
    // The steps a takeback can go back to, latest first: (step, menu text, tooltip).
    let takeback_steps: Vec<(usize, String, String)> = match state {
        Some(st) if can_takeback => {
            let n = st.actions.len();
            (0..n)
                .rev()
                .map(|i| {
                    let what = action_name(&st.actions, i);
                    let label = if i + 1 == n {
                        format!("Takeback: {} · {what}", step_label(i))
                    } else {
                        format!("Back to {} · {what}", step_label(i))
                    };
                    let undone = n - i;
                    let tip = if undone == 1 {
                        "Undoes the last action".to_string()
                    } else {
                        format!(
                            "Undoes the last {undone} actions; the draft goes on from {}",
                            step_label(i)
                        )
                    };
                    (i, label, tip)
                })
                .collect()
        }
        _ => Vec::new(),
    };
    let last_step = takeback_steps.first().map(|t| t.0);
    let waiting_text = state
        .and_then(|st| st.takeback_target().map(|to| (st, to)))
        .filter(|_| waiting_takeback)
        .map(|(st, to)| {
            if to + 1 == st.actions.len() {
                "Takeback asked…".to_string()
            } else {
                format!("Asked to go back to {}…", step_label(to))
            }
        });
    let game = s
        .state
        .as_ref()
        .map(|st| {
            let fearless = match st.fearless {
                FearlessMode::Off => "",
                FearlessMode::Hard => " · hard fearless",
                FearlessMode::Soft => " · soft fearless",
            };
            if st.games > 1 {
                format!("Game {} of {}{fearless}", st.game, st.games)
            } else {
                "One game".to_string()
            }
        })
        .unwrap_or_default();
    let spectators = s.state.as_ref().map_or(0, |st| st.spectators);
    let live = s.live();

    rsx! {
        div { class: "versus-bar",
            span { class: "vs-title", "Versus" }
            if !game.is_empty() {
                span { class: "vs-game", "{game}" }
            }
            if let Some(sides) = sides {
                span { class: "vs-players",
                    for (side, seat) in [("blue", sides.blue), ("red", sides.red)] {
                        {
                            let (name, online, mine) = player(seat);
                            rsx! {
                                span {
                                    key: "{side}",
                                    class: if online { "vs-player {side}" } else { "vs-player {side} offline" },
                                    title: if online { "Connected" } else { "Not connected" },
                                    "{name}"
                                    if mine { span { class: "vs-you", " (you)" } }
                                }
                            }
                        }
                        if side == "blue" { span { class: "vs-vs", "vs" } }
                    }
                }
            }
            span { class: "vs-phase", "{text}" }
            if let Some(t) = timer {
                span { class: if urgent { "vs-timer urgent" } else { "vs-timer" }, "{t}" }
            }
            if spectators > 0 {
                span { class: "vs-spectators", title: "Spectators watching", "👁 {spectators}" }
            }
            if s.you == You::Spectator && live {
                span { class: "vs-game", "Watching" }
            }
            div { class: "vs-actions",
                if can_ready {
                    button {
                        class: if ready_now { "btn small active" } else { "btn small" },
                        title: "The game starts when both players are ready",
                        onclick: move |_| act.versus_send.call(ClientMsg::Ready { ready: !ready_now }),
                        if ready_now { "Ready ✓" } else { "Ready" }
                    }
                }
                if let Some(last) = last_step {
                    div { class: "menu-wrap vs-takeback",
                        button {
                            class: "btn small vs-takeback-main",
                            title: "Ask the other player to undo the last pick or ban",
                            onclick: move |_| {
                                takeback_menu.set(false);
                                act.versus_send.call(ClientMsg::Takeback { to: last as u8 });
                            },
                            "Takeback"
                        }
                        button {
                            class: if takeback_menu() { "btn small vs-takeback-more active" } else { "btn small vs-takeback-more" },
                            title: "Go back further: pick the step to take the draft back to",
                            "aria-label": "Take back to an earlier step",
                            onclick: move |_| takeback_menu.toggle(),
                            "▾"
                        }
                        if takeback_menu() {
                            div {
                                class: "menu-backdrop",
                                onclick: move |_| takeback_menu.set(false),
                            }
                            div { class: "menu vs-takeback-menu",
                                for (i, (step, label, tip)) in takeback_steps.into_iter().enumerate() {
                                    button {
                                        key: "{step}",
                                        class: if i == 0 { "menu-item default" } else { "menu-item" },
                                        title: "{tip}",
                                        onclick: move |_| {
                                            takeback_menu.set(false);
                                            act.versus_send.call(ClientMsg::Takeback { to: step as u8 });
                                        },
                                        "{label}"
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(t) = waiting_text {
                    span { class: "vs-game", "{t}" }
                }
                button {
                    class: "btn small",
                    title: "The room: links, players, sides",
                    onclick: move |_| versus_open.set(true),
                    "Room"
                }
                button {
                    class: "btn small",
                    title: if live { "Leave the room (it ends for everyone)" } else { "Close the ended room" },
                    onclick: move |_| act.versus_leave.call(()),
                    if live { "Leave" } else { "Close" }
                }
            }
        }
    }
}

/// The Versus window and the prompts that need an answer.
#[component]
pub fn VersusOverlays() -> Element {
    let ctx = use_context::<Ctx>();
    let session = ctx.versus.read();
    let prompt = session.as_ref().and_then(|s| {
        let seat = s.seat()?;
        let st = s.live_state()?;
        if st.takeback == Some(seat.other()) {
            Some("takeback")
        } else if st.phase == Phase::Roles && !st.role_status.get(seat) && st.takeback.is_none() {
            Some("roles")
        } else {
            None
        }
    });
    rsx! {
        if (ctx.versus_open)() {
            VersusWindow {}
        }
        match prompt {
            Some("takeback") => rsx! { TakebackPrompt {} },
            Some("roles") => rsx! { RolesPrompt {} },
            _ => rsx! {},
        }
    }
}

#[component]
fn VersusWindow() -> Element {
    let ctx = use_context::<Ctx>();
    let Ctx {
        versus,
        mut versus_open,
        versus_busy,
        mut versus_link,
        mut ui_settings,
        act,
        ..
    } = ctx;
    let settings = ui_settings.read().clone();
    let mut room = use_signal(Settings::default);
    let mut server_text = use_signal(|| settings.versus_server.clone());
    let mut server_error = use_signal(|| None::<String>);
    let session = versus.read();
    let r = room();

    let close = move |_| versus_open.set(false);
    let body = match session.as_ref() {
        Some(s) => rsx! { RoomView { session: s.clone() } },
        None => rsx! {
            div { class: "vs-section",
                label { class: "vs-field",
                    span { "Your name" }
                    input {
                        r#type: "text",
                        maxlength: "{crate::versus::protocol::MAX_NAME}",
                        placeholder: "Optional",
                        value: "{settings.versus_name}",
                        oninput: move |e| ui_settings.write().versus_name = e.value(),
                        onchange: move |_| act.save_settings.call(()),
                    }
                }
            }
            div { class: "vs-section",
                h3 { "Create a room" }
                div { class: "vs-row",
                    span { class: "export-label", "Your side" }
                    div { class: "seg",
                        for (label, side) in [("Blue", Side::Blue), ("Red", Side::Red)] {
                            button {
                                key: "{label}",
                                class: if r.side == side { "seg-btn active" } else { "seg-btn" },
                                onclick: move |_| room.write().side = side,
                                "{label}"
                            }
                        }
                    }
                }
                div { class: "vs-row",
                    span { class: "export-label", "Games" }
                    div { class: "seg",
                        for g in 1..=5u32 {
                            button {
                                key: "{g}",
                                class: if r.games == g { "seg-btn active" } else { "seg-btn" },
                                title: if g == 1 { "A single game".to_string() } else { format!("A series of {g} games") },
                                onclick: move |_| {
                                    let mut x = room.write();
                                    x.games = g;
                                    if g == 1 {
                                        x.fearless = FearlessMode::Off;
                                    }
                                },
                                "{g}"
                            }
                        }
                    }
                }
                div { class: "vs-row",
                    span { class: "export-label", "Fearless" }
                    div { class: "seg",
                        for (label, mode, tip) in [
                            ("Off", FearlessMode::Off, "No fearless locks"),
                            ("Hard", FearlessMode::Hard, "A champion picked in an earlier game can't be banned or picked by anyone"),
                            ("Soft", FearlessMode::Soft, "A champion can't be picked again by the player who picked it"),
                        ] {
                            button {
                                key: "{label}",
                                class: if r.fearless == mode { "seg-btn active" } else { "seg-btn" },
                                disabled: r.games == 1 && mode != FearlessMode::Off,
                                title: tip,
                                onclick: move |_| room.write().fearless = mode,
                                "{label}"
                            }
                        }
                    }
                }
                div { class: "vs-row",
                    label { class: "menu-check",
                        input {
                            r#type: "checkbox",
                            checked: r.timers,
                            onchange: move |e| room.write().timers = e.checked(),
                        }
                        "Timers"
                    }
                    if r.timers {
                        label { class: "vs-num",
                            "bans"
                            input {
                                r#type: "number", min: "10", max: "120",
                                value: "{r.ban_seconds}",
                                onchange: move |e| room.write().ban_seconds = e.value().parse::<u32>().unwrap_or(30).clamp(10, 120),
                            }
                            "s"
                        }
                        label { class: "vs-num",
                            "picks"
                            input {
                                r#type: "number", min: "10", max: "120",
                                value: "{r.pick_seconds}",
                                onchange: move |e| room.write().pick_seconds = e.value().parse::<u32>().unwrap_or(30).clamp(10, 120),
                            }
                            "s"
                        }
                    }
                }
                div { class: "vs-row",
                    label { class: "menu-check",
                        title: "After the last pick, each player gives each of their champions a role",
                        input {
                            r#type: "checkbox",
                            checked: r.roles,
                            onchange: move |e| room.write().roles = e.checked(),
                        }
                        "Role selection after the draft"
                    }
                    if r.roles && r.timers {
                        label { class: "vs-num",
                            input {
                                r#type: "number", min: "10", max: "300",
                                value: "{r.roles_seconds}",
                                onchange: move |e| room.write().roles_seconds = e.value().parse::<u32>().unwrap_or(60).clamp(10, 300),
                            }
                            "s"
                        }
                    }
                }
                button {
                    class: "btn primary",
                    disabled: versus_busy(),
                    title: "Create the room; share its join link with your opponent",
                    onclick: move |_| act.versus_create.call(room()),
                    if versus_busy() { "Creating…" } else { "Create room" }
                }
            }
            div { class: "vs-section",
                h3 { "Join or watch" }
                div { class: "vs-row",
                    input {
                        class: "vs-link",
                        r#type: "text",
                        spellcheck: "false",
                        placeholder: "Paste a join or watch link",
                        value: "{versus_link}",
                        oninput: move |e| versus_link.set(e.value()),
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Enter {
                                act.versus_join.call(versus_link());
                            }
                        },
                    }
                    button {
                        class: "btn primary",
                        disabled: versus_link.read().trim().is_empty(),
                        onclick: move |_| act.versus_join.call(versus_link()),
                        "Join"
                    }
                }
            }
            details { class: "vs-section vs-server",
                summary { "Server" }
                div { class: "vs-row",
                    input {
                        class: "vs-link",
                        r#type: "text",
                        spellcheck: "false",
                        value: "{server_text}",
                        oninput: move |e| server_text.set(e.value()),
                    }
                    button {
                        class: "btn small",
                        onclick: move |_| match crate::versus::server_origin(&server_text()) {
                            Ok(origin) => {
                                server_text.set(origin.clone());
                                ui_settings.write().versus_server = origin;
                                server_error.set(None);
                                act.save_settings.call(());
                            }
                            Err(e) => server_error.set(Some(e)),
                        },
                        "Save"
                    }
                    button {
                        class: "btn small",
                        disabled: settings.versus_server == crate::versus::DEFAULT_SERVER,
                        onclick: move |_| {
                            server_text.set(crate::versus::DEFAULT_SERVER.to_string());
                            ui_settings.write().versus_server = crate::versus::DEFAULT_SERVER.to_string();
                            server_error.set(None);
                            act.save_settings.call(());
                        },
                        "Default"
                    }
                }
                if let Some(e) = server_error() {
                    p { class: "vs-error", "{e}" }
                }
                p { class: "vs-hint", "Rooms and links work only on the server they were made on. Default: {crate::versus::DEFAULT_SERVER}." }
            }
        },
    };
    rsx! {
        div { class: "modal-backdrop", onclick: close,
            div {
                class: "modal versus-window",
                onclick: move |e| e.stop_propagation(),
                button { class: "modal-close", title: "Close", onclick: close, "×" }
                h2 { class: "help-title", "Versus" }
                {body}
            }
        }
    }
}

/// The room: links to share, players and sides, and what the room waits for.
#[component]
fn RoomView(session: Session) -> Element {
    let ctx = use_context::<Ctx>();
    let act = ctx.act;
    let s = &session;
    let me = s.seat();
    let state = s.state.as_ref();
    let can_swap = me == Some(Seat::Host)
        && s.live()
        && state.is_some_and(|st| matches!(st.phase, Phase::Lobby | Phase::Done));
    let copy = |id: &'static str| {
        move |_| {
            document::eval(&format!(
                "const el = document.getElementById('{id}'); if (el) {{ el.select(); document.execCommand('copy'); }}"
            ));
        }
    };
    rsx! {
        p { class: "modal-text", "{phase_text(s)}" }
        if let Some((join, watch)) = &s.links {
            div { class: "vs-section",
                label { class: "vs-field",
                    span { "Opponent's link" }
                    div { class: "vs-row",
                        input { id: "vs-join-link", class: "vs-link", readonly: true, value: "{join}" }
                        button { class: "btn small", onclick: copy("vs-join-link"), "Copy" }
                    }
                }
                label { class: "vs-field",
                    span { "Spectators' link" }
                    div { class: "vs-row",
                        input { id: "vs-watch-link", class: "vs-link", readonly: true, value: "{watch}" }
                        button { class: "btn small", onclick: copy("vs-watch-link"), "Copy" }
                    }
                }
                p { class: "vs-hint", "The opponent's link works once: share it only with your opponent." }
            }
        }
        if let Some(st) = state {
            div { class: "vs-section vs-sides",
                for (side, seat) in [("Blue", st.sides.blue), ("Red", st.sides.red)] {
                    div { key: "{side}", class: "vs-side {side.to_lowercase()}",
                        span { class: "vs-side-label", "{side}" }
                        span { class: "vs-side-name",
                            "{s.name_of(seat)}"
                            if Some(seat) == me { " (you)" }
                        }
                        span { class: "vs-side-state",
                            match st.players.get(seat) {
                                None => "not joined yet",
                                Some(p) if !p.online => "not connected",
                                Some(p) if p.ready => "ready",
                                Some(_) => "connected",
                            }
                        }
                    }
                }
            }
            if !st.history.is_empty() {
                p { class: "vs-hint", "Finished games: {st.history.len()} (their lines are in the tree)." }
            }
        }
        div { class: "modal-buttons",
            if can_swap {
                button {
                    class: "btn",
                    title: "Swap sides for the next game",
                    onclick: move |_| act.versus_send.call(ClientMsg::Swap),
                    "Swap sides"
                }
            }
            button {
                class: "btn",
                onclick: move |_| act.versus_leave.call(()),
                if s.live() { "Leave room" } else { "Close room" }
            }
        }
    }
}

/// The other player asks to take back the last action, or to go back to an earlier step.
#[component]
fn TakebackPrompt() -> Element {
    let ctx = use_context::<Ctx>();
    let act = ctx.act;
    let session = ctx.versus.read();
    let Some(s) = session.as_ref() else {
        return rsx! {};
    };
    let Some(st) = s.live_state() else {
        return rsx! {};
    };
    let who = s.seat().map(|me| s.name_of(me.other())).unwrap_or_default();
    let n = st.actions.len();
    let to = st.takeback_target().unwrap_or(n.saturating_sub(1));
    let ask = if to + 1 >= n {
        let last = n
            .checked_sub(1)
            .map(|i| format!(" ({})", action_text(&st.actions, i)));
        format!(
            "{who} asks to take back the last action{}.",
            last.unwrap_or_default()
        )
    } else {
        format!(
            "{who} asks to go back to {}, taking back the last {} actions (from {}).",
            step_label(to),
            n - to,
            action_text(&st.actions, to)
        )
    };
    rsx! {
        div { class: "modal-backdrop",
            div { class: "modal",
                h2 { class: "help-title", "Takeback" }
                p { class: "modal-text", "{ask}" }
                p { class: "modal-text muted",
                    "The tree keeps every node; both drafts go on from there, branching only where a later pick differs."
                }
                div { class: "modal-buttons",
                    button {
                        class: "btn primary",
                        onclick: move |_| act.versus_send.call(ClientMsg::Answer { accept: true }),
                        "Accept"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| act.versus_send.call(ClientMsg::Answer { accept: false }),
                        "Decline"
                    }
                }
            }
        }
    }
}

/// The role phase: a role for each of this player's picks, each role once.
#[component]
fn RolesPrompt() -> Element {
    let ctx = use_context::<Ctx>();
    let act = ctx.act;
    // Per pick (in pick order), its role; starts in order.
    let mut chosen = use_signal(|| Role::ALL.to_vec());
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            tick += 1;
        }
    });
    let _ = tick();
    let session = ctx.versus.read();
    let Some(s) = session.as_ref() else {
        return rsx! {};
    };
    let (Some(seat), Some(st)) = (s.seat(), s.live_state()) else {
        return rsx! {};
    };
    let game = crate::versus::protocol::GameRecord {
        sides: st.sides,
        actions: st.actions.clone(),
        roles: None,
    };
    let picks: Vec<&'static champions::ChampionInfo> = State::picks_of(&game, seat)
        .iter()
        .filter_map(|k| crate::versus::value_of_key(k).and_then(champions::by_value))
        .collect();
    let roles = chosen();
    let left = s.remaining().map(clock);
    rsx! {
        div { class: "modal-backdrop",
            div { class: "modal versus-roles",
                h2 { class: "help-title", "Roles" }
                p { class: "modal-text",
                    "Give each of your champions a role."
                    if let Some(t) = left { " Time left: {t}." }
                }
                for (i, champ) in picks.iter().enumerate() {
                    div { key: "{champ.key}", class: "vs-role-row",
                        img { class: "vs-role-icon", src: "{icon_url(champ)}", alt: "{champ.name}" }
                        span { class: "vs-role-name", "{champ.name}" }
                        div { class: "seg",
                            for role in Role::ALL {
                                button {
                                    key: "{role.app().key()}",
                                    class: if roles.get(i) == Some(&role) { "seg-btn active" } else { "seg-btn" },
                                    // Taking a role another pick has swaps the two.
                                    onclick: move |_| {
                                        let mut r = chosen.write();
                                        if let Some(j) = r.iter().position(|&x| x == role) {
                                            r.swap(i, j);
                                        }
                                    },
                                    "{role.app().label()}"
                                }
                            }
                        }
                    }
                }
                div { class: "modal-buttons",
                    button {
                        class: "btn primary",
                        onclick: move |_| act.versus_send.call(ClientMsg::Roles { roles: chosen() }),
                        "Confirm roles"
                    }
                }
            }
        }
    }
}
