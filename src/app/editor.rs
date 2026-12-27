use super::*;
use settings::{
    Setting,
    assist::{COUNTS, Layout as AssistLayout},
    guide,
};

const CAUTION: Color32 = Color32::from_rgb(153, 72, 15);

fn hint(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).size(13.).color(MUTED));
}

pub(super) fn display_levels(
    ui: &mut Ui,
    live: Option<u8>,
    saved: Option<u8>,
    manual: &mut Option<u8>,
) {
    if let Some(count) = live.or(saved) {
        let source = if live.is_some() {
            "Last display read"
        } else {
            "Saved display reading"
        };
        ui.label(
            RichText::new(format!("{source}  ·  {count} assist levels"))
                .strong()
                .color(TEAL),
        );
        if AssistLayout(Some(count)).slots().is_empty() {
            hint(
                ui,
                "Unknown display mapping. Controller slots are available in Advanced for inspection only.",
            );
        } else if let (Some(current), Some(stored)) = (live, saved)
            && current != stored
        {
            hint(
                ui,
                format!("The profile recorded {stored} levels. Rows follow the last display read."),
            );
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Display levels");
            for count in COUNTS {
                ui.selectable_value(manual, Some(count), format!("  {count}  "));
            }
            if manual.is_some() {
                hint(ui, "Manual preview · profile only");
            } else {
                hint(
                    ui,
                    "No display count recorded. Choose your display’s level count to preview.",
                );
            }
        });
    }
    ui.add_space(6.);
}

fn advanced(ui: &mut Ui, d: &Component, layout: AssistLayout) {
    let Some(bytes) = d.blocks.get(&settings::MAIN) else {
        return;
    };
    egui::CollapsingHeader::new("Advanced · controller slots (read-only)")
        .id_salt(("assist slots", &d.id.serial, layout.0))
        .show(ui, |ui| {
            let estimates = matches!(layout.0, Some(3..=5));
            if estimates {
                hint(
                    ui,
                    "Estimates use the neighboring levels, counting Off as zero and rounding down.",
                );
                hint(
                    ui,
                    if settings::restricted_m820(d) && layout.0 == Some(5) {
                        "Benchlink checks all intermediate values after applying. Only the slot 3 current change has been verified on the bike."
                    } else {
                        "Firmware behavior is unconfirmed. Estimates stay in this view."
                    },
                );
                hint(ui, "* The estimate differs from the stored profile value.");
            } else if layout.0 == Some(9) {
                hint(
                    ui,
                    "All nine slots are selectable. There are no intermediate levels.",
                );
            } else {
                hint(
                    ui,
                    "Showing the nine stored slots. Display mapping unavailable.",
                );
            }
            ui.add_space(6.);
            egui::ScrollArea::horizontal()
                .id_salt("slot table")
                .show(ui, |ui| {
                    assist_table(ui, bytes, layout, estimates);
                });
        });
}

fn assist_table(ui: &mut Ui, bytes: &[u8], layout: AssistLayout, estimates: bool) {
    egui::Grid::new("assist mapping")
        .striped(true)
        .spacing([16., 7.])
        .show(ui, |ui| {
            ui.strong("Slot");
            ui.strong("Display");
            ui.strong("Current");
            if estimates {
                ui.strong("Est. current");
            }
            ui.strong("Speed");
            if estimates {
                ui.strong("Est. speed");
            }
            ui.end_row();
            for slot in 1..=9 {
                ui.monospace(slot.to_string());
                match layout.level(slot) {
                    Some(n) => {
                        ui.label(RichText::new(format!("Level {n}")).color(TEAL));
                    }
                    None => hint(ui, if estimates { "Intermediate" } else { "Unknown" }),
                }
                for values in [&bytes[40..49], &bytes[49..58]] {
                    let stored = values[slot - 1];
                    if stored <= 100 {
                        ui.monospace(format!("{stored}%"));
                    } else {
                        hint(ui, "Unknown");
                    }
                    if estimates {
                        match layout.estimate(values, slot) {
                            Some(v) if v != stored => {
                                let text = RichText::new(format!("{v}% *")).color(CAUTION).strong();
                                ui.label(text)
                                    .on_hover_text("Estimate differs from the stored profile");
                            }
                            Some(v) => {
                                ui.monospace(format!("{v}%"));
                            }
                            None => hint(ui, "—"),
                        }
                    }
                }
                ui.end_row();
            }
        });
}

fn legend(ui: &mut Ui, group: &str, d: &Component) {
    let message = guide::intro(group);
    let context = match group {
        "Assist current" => format!(
            "0–100% of {} A  ·  Estimated current ceiling",
            d.blocks[&settings::MAIN][1]
        ),
        "Assist speed" => d
            .blocks
            .get(&settings::WHEEL)
            .map(|w| {
                format!(
                    "0–100% of {:.2} km/h  ·  Estimated assist cutoff",
                    settings::word(w, 0) as f64 / 100.
                )
            })
            .unwrap_or_else(|| "0–100%  ·  No speed reference in profile".into()),
        "Wheel" => {
            "Wheel · Verify measured rollout and speed limit before applying".into()
        }
        "Torque" => "Six profiles · Stored ranges describe the file format. Operating limits depend on the motor.".into(),
        "Electrical" | "Motor & sensors" | "Response" => {
            "Check hardware specifications · Storage ranges may exceed operating limits"
                .into()
        }
        _ => "Search results · Select a group above to review or restore its settings".into(),
    };
    Frame::new()
        .fill(PAPER)
        .corner_radius(7)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(context).color(TEAL).strong().size(14.));
            ui.label(RichText::new(message).color(INK).size(14.));
        });
}

// A display label must never be converted back into a wire code by parsing text.
// Only deliberate selections or edits modify the profile.
fn control(ui: &mut Ui, f: &Setting, bytes: &mut [u8], wide: bool) {
    let current = f.raw(bytes);
    let choices = f.choices();
    if !choices.is_empty() {
        let mut choice = current;
        egui::ComboBox::from_id_salt("value")
            .width(132.)
            .selected_text(f.format(bytes))
            .show_ui(ui, |ui| {
                for &(code, label) in choices {
                    ui.selectable_value(&mut choice, code, label);
                }
            });
        if choice != current {
            f.write(bytes, choice as f64);
        }
    } else if current > f.max {
        ui.label(f.format(bytes));
    } else {
        let mut value = f.value(bytes);
        let suffix = if f.unit.is_empty() {
            String::new()
        } else {
            format!(" {}", f.unit)
        };
        let response = if wide && f.unit == "%" {
            ui.add(
                egui::Slider::new(&mut value, 0.0..=100.)
                    .integer()
                    .suffix(suffix),
            )
        } else {
            ui.add(
                egui::DragValue::new(&mut value)
                    .speed(f.step)
                    .range(0.0..=f.max as f64 * f.step)
                    .max_decimals(2)
                    .suffix(suffix),
            )
        };
        if response.changed() {
            f.write(bytes, value);
        }
    }
}

pub(super) fn rows(
    ui: &mut Ui,
    d: &mut Component,
    reference: &Component,
    connected: bool,
    fields: Vec<Setting>,
    (group, filter): (&str, &str),
    layout: AssistLayout,
) {
    let query = filter.trim().to_lowercase();
    let search = !query.is_empty();
    let category = if search { "" } else { group };
    let assist = matches!(category, "Assist current" | "Assist speed");
    if assist && layout.slots().is_empty() {
        advanced(ui, d, layout);
        return;
    }
    legend(ui, category, d);
    ui.add_space(6.);
    let width = ui.available_width();
    let wide = width >= 710.;
    let name_width = if assist && wide {
        width * 0.20
    } else {
        width * 0.43
    };
    let original_width = if wide { width * 0.16 } else { 110. };
    ui.spacing_mut().slider_width = if assist { width * 0.22 } else { width * 0.13 };
    ui.spacing_mut().interact_size.y = 22.;
    let mut count = 0;
    let mut last_profile = 0;
    let mut last_group = "";
    for f in fields {
        if (search && !f.matches(&query)) || (!search && f.group != group) {
            continue;
        }
        let profile = if f.key == settings::TORQUE {
            f.profile_number()
        } else {
            0
        };
        if f.group != last_group || profile != last_profile {
            if search || profile > 0 {
                ui.add_space(4.);
                let name = if profile > 0 {
                    format!("Torque · Profile {profile}")
                } else {
                    f.group.to_owned()
                };
                ui.label(RichText::new(name).strong().size(15.).color(TEAL));
            }
            if wide {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(name_width);
                        ui.strong("Setting");
                    });
                    ui.vertical(|ui| {
                        ui.set_width(original_width);
                        ui.strong(if connected { "Device" } else { "Original" });
                    });
                    ui.strong("Profile");
                });
            }
            last_group = f.group;
            last_profile = profile;
        }
        count += 1;
        let reference_bytes = reference.blocks.get(&f.key);
        let original = reference_bytes
            .map(|b| f.format(b))
            .unwrap_or_else(|| "Unavailable".into());
        let changed = reference_bytes.is_some_and(|b| f.raw(b) != f.raw(&d.blocks[&f.key]));
        let label = f
            .label
            .split_once(" · ")
            .filter(|_| profile > 0)
            .map_or(f.label.as_str(), |(_, name)| name);
        let show_label = |ui: &mut Ui| {
            ui.label(
                RichText::new(label)
                    .color(if changed { TEAL } else { INK })
                    .strong()
                    .size(15.),
            )
            .on_hover_text(f.purpose());
            if !f.assist() {
                hint(ui, f.purpose())
            }
        };
        let equivalent = f.example(d);
        let mut show_control = |ui: &mut Ui| {
            let bytes = d.blocks.get_mut(&f.key).unwrap();
            ui.horizontal_wrapped(|ui| {
                control(ui, &f, bytes, wide);
                if let Some(value) = &equivalent {
                    hint(
                        ui,
                        if f.assist() && !assist {
                            format!("Estimated limit  {value}")
                        } else {
                            value.clone()
                        },
                    );
                }
                if let Some(b) = reference_bytes
                    && changed
                    && f.raw(b) <= f.max
                    && ui.small_button("Reset").clicked()
                {
                    f.write(bytes, f.value(b));
                }
            });
            if let Some(warning) = f.level_warning(bytes, layout) {
                ui.label(RichText::new(warning).size(13.).color(CAUTION));
            }
            if !f.assist() && f.choices().is_empty() {
                hint(ui, f.range(bytes));
            }
        };
        ui.push_id((f.key, f.position()), |ui| {
            ui.separator();
            if wide {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(name_width);
                        show_label(ui);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(original_width);
                        ui.label(RichText::new(&original).color(MUTED).size(14.));
                    });
                    ui.vertical(|ui| {
                        show_control(ui);
                    });
                });
            } else {
                show_label(ui);
                ui.horizontal_wrapped(|ui| {
                    hint(
                        ui,
                        format!(
                            "{}  {original}",
                            if connected { "Device" } else { "Original" }
                        ),
                    );
                    ui.strong("Profile");
                });
                show_control(ui);
            }
        });
    }
    if count == 0 {
        hint(ui, "No settings match your search.")
    }
    ui.add_space(10.);
    if assist {
        advanced(ui, d, layout);
        return;
    }
    hint(
        ui,
        "Named choices use a community CAN map. Unrecognized codes stay unchanged until you select a replacement.",
    );
}

pub(super) fn details(ui: &mut Ui, d: &Component, info: Vec<(String, String)>) {
    if d.node == Node::Battery {
        let cells: Vec<_> = d
            .blocks
            .range(0x6402..=0x6409)
            .flat_map(|(_, b)| b.as_chunks::<2>().0)
            .map(|b| settings::word(b, 0))
            .filter(|v| *v != 0 && *v != u16::MAX)
            .collect();
        if cells.len() > 1 {
            let min = cells.iter().min().unwrap();
            let max = cells.iter().max().unwrap();
            ui.label(
                RichText::new(format!(
                    "{} cell groups  ·  {:.3} to {:.3} V  ·  {} mV spread",
                    cells.len(),
                    *min as f64 / 1000.,
                    *max as f64 / 1000.,
                    max - min
                ))
                .strong()
                .color(TEAL),
            );
            hint(
                ui,
                "Spread is the difference between the highest and lowest reported voltages at the time of the read.",
            );
        }
    }
    for (label, value) in info {
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.strong(&label);
            ui.monospace(&value);
            if !label.starts_with("Cell ") {
                hint(ui, guide::reading(&label));
            }
        });
    }
}
