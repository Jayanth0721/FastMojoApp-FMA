//! Shared Calendar / Date-Time Picker sheet matching FastMojoApp's dark rounded reference UI.
//! Reuse anywhere a date or date/time picker is needed (media date filter, Adjust capture time,
//! Vault notes, file modified filter).

use dioxus::prelude::*;

#[derive(Clone, PartialEq, Debug)]
pub struct DateTimeSelection {
    pub year: i32,
    pub month: u32, // 1..=12
    pub day: u32,   // 1..=31
    pub hour: u32,  // 0..=23
    pub minute: u32,
    pub note: String,
}

fn month_name(month: u32) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "January",
    }
}

fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Sakamoto's algorithm: 0 = Sunday, 1 = Monday, ..., 6 = Saturday.
fn day_of_week(y: i32, m: u32, d: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y_adj = if m < 3 { y - 1 } else { y };
    let idx = (m.saturating_sub(1).min(11)) as usize;
    ((y_adj + y_adj / 4 - y_adj / 100 + y_adj / 400 + T[idx] + d as i32).rem_euclid(7)) as u32
}

fn format_time_12h(hour: u32, minute: u32) -> String {
    let suffix = if hour >= 12 { "pm" } else { "am" };
    let h12 = match hour % 12 {
        0 => 12,
        x => x,
    };
    format!("{h12}:{minute:02} {suffix}")
}

fn prev_month(y: i32, m: u32) -> (i32, u32) {
    if m <= 1 {
        (y - 1, 12)
    } else {
        (y, m - 1)
    }
}

fn next_month(y: i32, m: u32) -> (i32, u32) {
    if m >= 12 {
        (y + 1, 1)
    } else {
        (y, m + 1)
    }
}

#[derive(Clone, Copy, PartialEq)]
struct CalendarCell {
    year: i32,
    month: u32,
    day: u32,
    in_current_month: bool,
}

fn build_calendar_cells(view_year: i32, view_month: u32) -> Vec<CalendarCell> {
    let first_dow = day_of_week(view_year, view_month, 1);
    let dim = days_in_month(view_year, view_month);
    let (py, pm) = prev_month(view_year, view_month);
    let prev_dim = days_in_month(py, pm);
    let (ny, nm) = next_month(view_year, view_month);

    let mut cells = Vec::with_capacity(42);
    for i in 0..first_dow {
        let d = prev_dim - (first_dow - 1 - i);
        cells.push(CalendarCell {
            year: py,
            month: pm,
            day: d,
            in_current_month: false,
        });
    }
    for d in 1..=dim {
        cells.push(CalendarCell {
            year: view_year,
            month: view_month,
            day: d,
            in_current_month: true,
        });
    }
    let mut nd = 1u32;
    while cells.len() < 42 {
        cells.push(CalendarCell {
            year: ny,
            month: nm,
            day: nd,
            in_current_month: false,
        });
        nd += 1;
    }
    cells
}

#[component]
pub fn DateTimePicker(
    #[props(default = "Adjust".to_string())] title: String,
    initial: DateTimeSelection,
    today: (i32, u32, u32),
    #[props(default = false)] show_time: bool,
    #[props(default = None)] extra_label: Option<String>,
    on_cancel: EventHandler<()>,
    on_done: EventHandler<DateTimeSelection>,
) -> Element {
    let mut sel_year = use_signal(|| initial.year);
    let mut sel_month = use_signal(|| initial.month);
    let mut sel_day = use_signal(|| initial.day);
    let mut sel_hour = use_signal(|| initial.hour);
    let mut sel_minute = use_signal(|| initial.minute);
    let mut note_val = use_signal(|| initial.note.clone());

    let mut view_year = use_signal(|| initial.year);
    let mut view_month = use_signal(|| initial.month);
    let mut show_month_picker = use_signal(|| false);
    let mut editing_time = use_signal(|| false);

    let cells = build_calendar_cells(view_year(), view_month());
    let date_summary = format!("{} {} {}", sel_day(), month_name(sel_month()), sel_year());
    let time_summary = format_time_12h(sel_hour(), sel_minute());

    rsx! {
        div {
            class: "fma-cal-backdrop",
            onclick: move |_| on_cancel.call(()),
            div {
                class: "fma-cal-sheet",
                role: "dialog",
                aria_label: "{title}",
                onclick: move |e| e.stop_propagation(),

                // Top bar: Cancel | Title | Done
                div { class: "fma-cal-topbar",
                    button {
                        class: "fma-cal-pill",
                        r#type: "button",
                        onclick: move |_| on_cancel.call(()),
                        "Cancel"
                    }
                    strong { class: "fma-cal-title", "{title}" }
                    button {
                        class: "fma-cal-pill is-done",
                        r#type: "button",
                        onclick: move |_| {
                            on_done.call(DateTimeSelection {
                                year: sel_year(),
                                month: sel_month(),
                                day: sel_day(),
                                hour: sel_hour(),
                                minute: sel_minute(),
                                note: note_val(),
                            });
                        },
                        "Done"
                    }
                }

                // Main rounded dark card (#141416, radius 20px)
                div { class: "fma-cal-card",
                    div { class: "fma-cal-summary-row",
                        span { class: "fma-cal-summary-label", "Adjust to" }
                        button {
                            class: if !editing_time() { "fma-cal-chip is-active" } else { "fma-cal-chip" },
                            r#type: "button",
                            onclick: move |_| editing_time.set(false),
                            "{date_summary}"
                        }
                        if show_time {
                            button {
                                class: if editing_time() { "fma-cal-chip is-active" } else { "fma-cal-chip" },
                                r#type: "button",
                                onclick: move |_| editing_time.set(!editing_time()),
                                "{time_summary}"
                            }
                        }
                    }

                    if editing_time() && show_time {
                        div { class: "fma-cal-time-row",
                            label { class: "fma-cal-time-field",
                                span { "Hour" }
                                input {
                                    r#type: "number",
                                    min: "0",
                                    max: "23",
                                    value: "{sel_hour()}",
                                    oninput: move |e| {
                                        if let Ok(v) = e.value().parse::<u32>() {
                                            sel_hour.set(v.min(23));
                                        }
                                    },
                                }
                            }
                            label { class: "fma-cal-time-field",
                                span { "Minute" }
                                input {
                                    r#type: "number",
                                    min: "0",
                                    max: "59",
                                    value: "{sel_minute()}",
                                    oninput: move |e| {
                                        if let Ok(v) = e.value().parse::<u32>() {
                                            sel_minute.set(v.min(59));
                                        }
                                    },
                                }
                            }
                        }
                    } else {
                        // Month header: <  December 2026 ▾  >
                        div { class: "fma-cal-month-row",
                            button {
                                class: "fma-cal-nav",
                                r#type: "button",
                                aria_label: "Previous month",
                                onclick: move |_| {
                                    let (py, pm) = prev_month(view_year(), view_month());
                                    view_year.set(py);
                                    view_month.set(pm);
                                },
                                "‹"
                            }
                            button {
                                class: "fma-cal-month-btn",
                                r#type: "button",
                                onclick: move |_| show_month_picker.set(!show_month_picker()),
                                "{month_name(view_month())} {view_year()} ▾"
                            }
                            button {
                                class: "fma-cal-nav",
                                r#type: "button",
                                aria_label: "Next month",
                                onclick: move |_| {
                                    let (ny, nm) = next_month(view_year(), view_month());
                                    view_year.set(ny);
                                    view_month.set(nm);
                                },
                                "›"
                            }
                        }

                        if show_month_picker() {
                            div { class: "fma-cal-month-grid",
                                for m in 1u32..=12 {
                                    {
                                        let short_m = &month_name(m)[..3];
                                        rsx! {
                                            button {
                                                class: if view_month() == m { "fma-cal-chip is-active" } else { "fma-cal-chip" },
                                                r#type: "button",
                                                onclick: move |_| {
                                                    view_month.set(m);
                                                    show_month_picker.set(false);
                                                },
                                                "{short_m}"
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "fma-cal-weekdays",
                                for wd in ["S", "M", "T", "W", "T", "F", "S"] {
                                    span { "{wd}" }
                                }
                            }
                            div { class: "fma-cal-grid",
                                for cell in cells {
                                    {
                                        let is_selected = cell.year == sel_year()
                                            && cell.month == sel_month()
                                            && cell.day == sel_day();
                                        let is_today = cell.year == today.0
                                            && cell.month == today.1
                                            && cell.day == today.2;
                                        let cls = if is_selected {
                                            "fma-cal-day is-selected"
                                        } else if is_today {
                                            "fma-cal-day is-today"
                                        } else if cell.in_current_month {
                                            "fma-cal-day"
                                        } else {
                                            "fma-cal-day is-muted"
                                        };
                                        rsx! {
                                            button {
                                                class: "{cls}",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    sel_year.set(cell.year);
                                                    sel_month.set(cell.month);
                                                    sel_day.set(cell.day);
                                                    view_year.set(cell.year);
                                                    view_month.set(cell.month);
                                                },
                                                "{cell.day}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Optional bottom input card (e.g. File name / note title)
                if let Some(lbl) = extra_label {
                    div { class: "fma-cal-card fma-cal-extra",
                        span { class: "fma-cal-extra-label", "{lbl}" }
                        input {
                            class: "fma-cal-extra-input",
                            r#type: "text",
                            value: "{note_val()}",
                            oninput: move |e| note_val.set(e.value()),
                        }
                    }
                }
            }
        }
    }
}
