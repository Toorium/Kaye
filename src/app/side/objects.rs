//! Properties for Attachments, lights and effects, with the editors for colors and sizes that
//! change over a particle's life.

use egui::{Color32, Mesh, Pos2, Shape as Drawn, pos2};

use super::*;
use crate::instances::{self, FlipbookMode, Holder, InOut, Kind, Look, Object, Orientation, Point, Shape, ShapeStyle, TextureMode};
use crate::scene::Face;

const SEQUENCE_HEIGHT: f32 = 44.0;
/// The most points Roblox takes in one sequence.
const MOST_POINTS: usize = 20;

pub(super) fn instance_section(app: &mut KayeApp, ui: &mut Ui, id: BoneId, kind: Kind) {
    if kind.is_light() && app.settings.viewport.shading != Shading::Accustomed {
        prop_row(ui, "Shows in", |ui| {
            if wide_button(ui, "Switch to Accustomed").clicked() {
                app.settings.viewport.shading = Shading::Accustomed;
            }
        });
    }
    let held_by = instances::holder(&app.scene, id);
    let follow = match app.scene.bones[id].link {
        BoneLink::Free { follow, .. } => follow,
        _ => None,
    };
    prop_row(ui, if held_by.is_some() { "In" } else { "Follow" }, |ui| match held_by {
        Some(Holder::Part(part)) => _ = ui.add(Label::new(app.scene.parts[part].name.as_str()).truncate()),
        Some(Holder::Bone(bone)) => _ = ui.add(Label::new(app.scene.bones[bone].name.as_str()).truncate()),
        None => {
            let choices = (0..app.scene.bones.len()).filter(|b| app.scene.bones[*b].kind.is_joint() && !app.scene.bones[*b].removed).collect();
            if let Some(choice) = follow_combo(app, ui, id, follow, choices, "World") {
                app.edit_rig("Change follow", |scene, _| modifiers::set_follow(scene, id, choice));
            }
        }
    });
    LABEL_ROOM.set(30.0);
    if !instances::effects_in(&app.scene, id).is_empty() {
        section(ui, "Timeline", |ui| timeline_buttons(app, ui, id));
    }
    if kind != Kind::Attachment {
        section(ui, kind.label(), |ui| {
            for prop in kind.props() {
                setting(app, ui, id, *prop);
                if *prop == Prop::Color || (*prop == Prop::Enabled && !kind.is_light()) {
                    face_row(app, ui, id, kind);
                }
            }
        });
    }
    if kind.has_ends() {
        section(ui, "Attachments", |ui| ends_rows(app, ui, id));
    }
    if kind.is_effect() {
        look_sections(app, ui, id, kind);
    }
    LABEL_ROOM.set(0.0);
}

/// Buttons that key it to play, stop or burst on this frame. On an Attachment they're for
/// everything in it.
fn timeline_buttons(app: &mut KayeApp, ui: &mut Ui, id: BoneId) {
    let effects = instances::effects_in(&app.scene, id);
    let frame = app.whole_frame();
    prop_row(ui, "On this frame", |ui| {
        let width = (ui.available_width() - 4.0) * 0.5;
        for (text, on) in [("Play", true), ("Stop", false)] {
            if ui.add_sized([width, FIELD_HEIGHT], egui::Button::new(text)).clicked() {
                app.pause();
                app.edit_effects(if on { "Play effect" } else { "Stop effect" }, |scene, animation| {
                    effects.iter().for_each(|e| instances::play(scene, animation, *e, frame, on));
                });
            }
        }
    });
    if effects.iter().any(|e| instances::kind_of(&app.scene, *e) == Some(Kind::Emitter)) {
        prop_row(ui, "", |ui| {
            if wide_button(ui, "Burst").on_hover_text("Lets out as many particles as Burst says, all at once").clicked() {
                app.pause();
                app.edit_effects("Burst effect", |scene, animation| effects.iter().for_each(|e| instances::burst(scene, animation, *e, frame)));
            }
        });
    }
    if instances::kind_of(&app.scene, id) == Some(Kind::Emitter) {
        let object = app.scene.bones[id].object.as_deref().cloned().unwrap_or_default();
        for (label, value, which) in [("Burst Delay", object.delay, 0), ("Burst Lasts", object.duration, 1)] {
            let mut seconds = value;
            prop_row(ui, label, |ui| {
                if wide_number(ui, channel_field(&mut seconds, 0.01).range(0.0..=60.0).suffix(" s")).changed() {
                    app.touch_rig("Change effect", |scene| instances::change(scene, id, |o| *[&mut o.delay, &mut o.duration][which] = seconds));
                }
            });
        }
    }
}

fn face_row(app: &mut KayeApp, ui: &mut Ui, id: BoneId, kind: Kind) {
    if !matches!(kind, Kind::SpotLight | Kind::SurfaceLight | Kind::Emitter) {
        return;
    }
    let now = app.scene.bones[id].object.as_ref().map_or(Face::Front, |o| o.face);
    let label = if kind == Kind::Emitter { "Direction" } else { "Face" };
    choice(app, ui, id, label, now, &Face::ALL, Face::label, |o, face| o.face = face);
}

/// A drop-down for something that can't have keys.
#[allow(clippy::too_many_arguments)]
fn choice<T: Copy + PartialEq>(app: &mut KayeApp, ui: &mut Ui, id: BoneId, label: &str, now: T, all: &[T], name: fn(T) -> &'static str, set: impl FnOnce(&mut Object, T)) {
    let mut picked = now;
    prop_row(ui, label, |ui| {
        theme::sunken(ui);
        chrome::dropdown(("instance", label)).selected_text(name(now)).truncate().width(ui.available_width()).show_ui(ui, |ui| {
            for option in all {
                ui.selectable_value(&mut picked, *option, name(*option));
            }
        });
    });
    if picked != now {
        app.edit_rig(&format!("Change {}", label.to_lowercase()), |scene, _| instances::change(scene, id, |o| set(o, picked)));
    }
}

fn ends_rows(app: &mut KayeApp, ui: &mut Ui, id: BoneId) {
    let ends = app.scene.bones[id].object.as_ref().map_or([None; 2], |o| o.ends);
    for (at, label) in ["Attachment 0", "Attachment 1"].into_iter().enumerate() {
        prop_row(ui, label, |ui| {
            let choices = (0..app.scene.bones.len()).filter(|b| !app.scene.bones[*b].removed && app.scene.bones[*b].kind == BoneKind::Instance(Kind::Attachment)).collect();
            let picked = ui.push_id(at, |ui| follow_combo(app, ui, id, ends[at], choices, "None")).inner;
            if let Some(choice) = picked {
                app.edit_rig("Change attachment", |scene, _| instances::change(scene, id, |o| o.ends[at] = choice));
            }
        });
    }
}

/// One setting, whether or not it has a control to keep keys on. It gets one once it's keyed.
fn setting(app: &mut KayeApp, ui: &mut Ui, id: BoneId, prop: Prop) {
    match instances::control_of(&app.scene, id, prop) {
        Some(control) => setting_rows(app, ui, control, prop),
        None => {
            let mut now = instances::number(&app.scene, id, prop);
            let (changed, toggled) = setting_fields(ui, prop, &mut now, [KeyMark::Still; 3]);
            if changed && !app.settings.animation.auto_key {
                app.touch_rig("Change setting", |scene| instances::set_number(scene, id, prop, now));
            } else if changed || toggled.is_some() {
                // It starts as things already are, so having one is no change of its own to undo.
                let control = instances::add_control(&mut app.scene, id, prop);
                if changed {
                    pose_numbers(app, control, now);
                }
                if let Some(channel) = toggled {
                    toggle_setting(app, control, prop, channel);
                }
            }
        }
    }
}

fn pose_numbers(app: &mut KayeApp, control: BoneId, to: Vec3) {
    for channel in 0..3 {
        if app.scene.bones[control].pose.pos[channel] != to[channel] {
            pose_number(app, control, channel, to[channel]);
        }
    }
}

fn toggle_setting(app: &mut KayeApp, control: BoneId, prop: Prop, channel: usize) {
    if prop.width() > 1 && prop.holds() != props::Holds::Vector { app.toggle_key(control) } else { app.toggle_channel_key(control, channel) }
}

/// One of the settings in `props.rs` that has a control, by what it holds.
pub(super) fn setting_rows(app: &mut KayeApp, ui: &mut Ui, control: BoneId, prop: Prop) {
    let marks = [0, 1, 2].map(|c| channel_mark(app, control, c));
    let mut now = app.scene.bones[control].pose.pos;
    let (changed, toggled) = setting_fields(ui, prop, &mut now, marks);
    if changed {
        pose_numbers(app, control, now);
    }
    if let Some(channel) = toggled {
        toggle_setting(app, control, prop, channel);
    }
    settle_number(app, ui, control);
}

/// The fields for a setting. Says whether they changed it, and which diamond was clicked.
fn setting_fields(ui: &mut Ui, prop: Prop, now: &mut Vec3, marks: [KeyMark; 3]) -> (bool, Option<usize>) {
    let label = prop.label();
    let (changed, toggled) = match prop.holds() {
        props::Holds::Number { min, max, suffix } => line(ui, label, Some(marks[0]), |ui| {
            theme::sunken(ui);
            if min.is_finite() && max.is_finite() {
                ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
                ui.add(Slider::new(&mut now.x, min..=max).suffix(suffix).max_decimals(2).clamping(SliderClamping::Edits)).changed()
            } else {
                let speed = f64::from(now.x.abs() * 0.01).max(0.02);
                ui.add_sized(ui.available_size(), channel_field(&mut now.x, speed).range(min..=max).suffix(suffix)).changed()
            }
        }),
        props::Holds::Pair { min, max, suffix } => line(ui, label, Some(marks[0]), |ui| {
            theme::sunken(ui);
            let size = vec2((ui.available_width() - 4.0) * 0.5, FIELD_HEIGHT);
            let mut changed = false;
            for channel in 0..2 {
                let was = now[channel];
                let speed = f64::from(was.abs() * 0.01).max(0.02);
                changed |= ui.add_sized(size, channel_field(&mut now[channel], speed).range(min..=max).suffix(suffix)).changed();
                // The least pushes the most along, since Roblox won't take them the other way.
                if now[channel] != was && prop != Prop::SpreadAngle {
                    let other = 1 - channel;
                    now[other] = if channel == 0 { now[other].max(now[0]) } else { now[other].min(now[1]) };
                }
            }
            changed
        }),
        props::Holds::Vector => {
            let (mut changed, mut toggled) = (false, None);
            for (channel, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
                let field = channel_field(&mut now[channel], 0.05);
                let (response, clicked) = channel_row(ui, &format!("{label} {axis}"), field, Some(marks[channel]));
                changed |= response.changed();
                toggled = toggled.or(clicked.then_some(channel));
            }
            return (changed, toggled);
        }
        props::Holds::Color => line(ui, label, Some(marks[0]), |ui| {
            let mut color = now.to_array().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            let changed = ui.color_edit_button_srgb(&mut color).changed();
            if changed {
                *now = Vec3::from(color.map(|c| f32::from(c) / 255.0));
            }
            changed
        }),
        props::Holds::Switch => line(ui, label, Some(marks[0]), |ui| {
            let mut on = now.x > 0.5;
            let changed = ui.checkbox(&mut on, "").changed();
            if changed {
                now.x = if on { 1.0 } else { 0.0 };
            }
            changed
        }),
        props::Holds::Count => line(ui, label, Some(marks[0]), |ui| {
            theme::sunken(ui);
            ui.add_sized(ui.available_size(), DragValue::new(&mut now.x).speed(0.2).max_decimals(0).range(0.0..=1000.0)).changed()
        }),
    };
    (changed, toggled.then_some(0))
}

fn look_sections(app: &mut KayeApp, ui: &mut Ui, id: BoneId, kind: Kind) {
    let Some(before) = app.scene.bones[id].object.as_ref().and_then(|o| o.look.clone()) else {
        return;
    };
    let mut look = before.clone();
    section(ui, "Look", |ui| {
        texture_row(ui, id, &mut look);
        let key = |name: &str| egui::Id::unique(("sequence", id, name));
        color_sequence(ui, key("color"), &mut look.color);
        number_sequence(ui, key("transparency"), "Transparency", &mut look.transparency, 0.0..=1.0);
        match kind {
            Kind::Emitter => {
                number_sequence(ui, key("size"), "Size", &mut look.size, 0.0..=f32::INFINITY);
                number_sequence(ui, key("squash"), "Squash", &mut look.squash, -3.0..=3.0);
                combo(ui, "Orientation", &mut look.orientation, Orientation::ALL, Orientation::label);
                tick(ui, "Locked to Part", &mut look.locked_to_part);
            }
            Kind::Trail => number_sequence(ui, key("width"), "Width Scale", &mut look.size, 0.0..=10.0),
            _ => {}
        }
        if kind.has_ends() {
            combo(ui, "Texture Mode", &mut look.texture_mode, TextureMode::ALL, TextureMode::label);
            tick(ui, "Face Camera", &mut look.face_camera);
        }
        if kind == Kind::Beam {
            prop_row(ui, "Segments", |ui| _ = wide_number(ui, DragValue::new(&mut look.segments).range(1..=1000).speed(0.1)));
        }
    });
    if kind == Kind::Emitter {
        section(ui, "Emitter Shape", |ui| {
            combo(ui, "Shape", &mut look.shape, Shape::ALL, Shape::label);
            combo(ui, "Style", &mut look.shape_style, ShapeStyle::ALL, ShapeStyle::label);
            combo(ui, "In Out", &mut look.shape_in_out, InOut::ALL, InOut::label);
            prop_row(ui, "Partial", |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
                theme::sunken(ui);
                ui.add(Slider::new(&mut look.shape_partial, 0.0..=1.0).max_decimals(2).clamping(SliderClamping::Edits));
            });
        });
        section(ui, "Flipbook", |ui| {
            let book = &mut look.flipbook;
            let square = |n: u32| if n == 1 { "None".to_string() } else { format!("{n} x {n}") };
            prop_row(ui, "Layout", |ui| {
                let shown = if book.columns == book.rows { square(book.columns) } else { format!("{} x {}", book.columns, book.rows) };
                theme::sunken(ui);
                chrome::dropdown("flipbook_layout").selected_text(shown).width(ui.available_width()).show_ui(ui, |ui| {
                    for n in [1, 2, 4, 8] {
                        if ui.selectable_label((book.columns, book.rows) == (n, n), square(n)).clicked() {
                            (book.columns, book.rows) = (n, n);
                        }
                    }
                });
            });
            if book.count() > 1 {
                combo(ui, "Mode", &mut book.mode, FlipbookMode::ALL, FlipbookMode::label);
                prop_row(ui, "Frame Rate", |ui| {
                    theme::sunken(ui);
                    let size = vec2((ui.available_width() - 4.0) * 0.5, FIELD_HEIGHT);
                    for speed in &mut book.speed {
                        ui.add_sized(size, channel_field(speed, 0.1).range(0.0..=30.0));
                    }
                    book.speed[1] = book.speed[1].max(book.speed[0]);
                });
                tick(ui, "Random Start", &mut book.random_start);
                tick(ui, "Blend Frames", &mut book.blend);
            }
        });
    }
    if look != before {
        app.touch_rig("Change effect", |scene| instances::change(scene, id, |o| o.look = Some(look)));
    }
}

fn combo<T: Copy + PartialEq>(ui: &mut Ui, label: &str, value: &mut T, all: &[T], name: fn(T) -> &'static str) {
    prop_row(ui, label, |ui| {
        theme::sunken(ui);
        chrome::dropdown(("look", label)).selected_text(name(*value)).truncate().width(ui.available_width()).show_ui(ui, |ui| {
            for option in all {
                ui.selectable_value(value, *option, name(*option));
            }
        });
    });
}

fn tick(ui: &mut Ui, label: &str, value: &mut bool) {
    prop_row(ui, label, |ui| _ = ui.checkbox(value, ""));
}

/// The picture's asset ID, kept once typing it is done, so half of one is never fetched.
fn texture_row(ui: &mut Ui, id: BoneId, look: &mut Look) {
    prop_row(ui, "Texture", |ui| {
        let key = egui::Id::unique(("texture", id));
        let shown = match look.texture.as_deref() {
            None => String::new(),
            Some(own) if own.starts_with("rbxasset://") => own.to_string(),
            some => asset_label(some).to_string(),
        };
        let mut text = ui.data(|d| d.get_temp::<String>(key)).unwrap_or_else(|| shown.clone());
        theme::sunken(ui);
        let field = ui.add_sized(ui.available_size(), TextEdit::singleline(&mut text).hint_text("Asset ID"));
        if field.has_focus() {
            ui.data_mut(|d| d.insert_temp(key, text));
        } else if field.lost_focus() {
            ui.data_mut(|d| d.remove::<String>(key));
            let text = text.trim();
            if text != shown && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                look.texture = match text {
                    "" => None,
                    _ if text.bytes().all(|b| b.is_ascii_digit()) => Some(format!("rbxassetid://{text}")),
                    _ => Some(text.to_string()),
                };
            }
        }
    });
}

/// A sequence's bar with its points on it. Returns which point is picked. A double-click adds
/// one and a right click takes one out, and the first and last always stay.
fn sequence_bar(ui: &mut Ui, key: egui::Id, label: &str, times: &mut Vec<f32>, height: f32, paint: impl FnOnce(&egui::Painter, Rect), dot: impl Fn(Rect, usize, f32) -> Pos2) -> (usize, Option<Change>) {
    let mut picked = ui.data(|d| d.get_temp::<usize>(key)).unwrap_or(0).min(times.len() - 1);
    let mut change = None;
    ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let extra = LABEL_ROOM.get();
        ui.painter().text(row.left_top() + vec2(LABEL_END + extra, FIELD_HEIGHT * 0.5), Align2::RIGHT_CENTER, label, theme::font(), theme::text_dim());
        let bar = Rect::from_min_max(row.min + vec2(FIELD_START + extra, 1.0), row.max - vec2(KEY_WIDTH, 1.0));
        let response = ui.interact(bar.expand2(vec2(5.0, 0.0)), key, Sense::click_and_drag());
        paint(ui.painter(), bar);
        let mouse = response.interact_pointer_pos();
        let time_at = |at: Pos2| ((at.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
        let near = |at: Pos2| (0..times.len()).min_by(|a, b| dot(bar, *a, times[*a]).distance(at).total_cmp(&dot(bar, *b, times[*b]).distance(at)));
        let close = |at: Pos2| near(at).filter(|i| dot(bar, *i, times[*i]).distance(at) < 9.0);
        if let Some(at) = mouse {
            let last = times.len() - 1;
            if response.double_clicked() && close(at).is_none() && times.len() < MOST_POINTS {
                let time = time_at(at);
                let index = times.partition_point(|t| *t <= time).clamp(1, last);
                times.insert(index, time);
                (picked, change) = (index, Some(Change::Added(index)));
            } else if response.secondary_clicked() {
                if let Some(index) = close(at).filter(|i| *i > 0 && *i < last) {
                    times.remove(index);
                    (picked, change) = (index - 1, Some(Change::Removed(index)));
                }
            } else if response.drag_started() || response.clicked() {
                picked = near(ui.input(|i| i.pointer.press_origin()).unwrap_or(at)).unwrap_or(0);
            } else if response.dragged() {
                if picked > 0 && picked < last {
                    times[picked] = time_at(at).clamp(times[picked - 1], times[picked + 1]);
                }
                change = Some(Change::Dragged(1.0 - ((at.y - bar.top()) / bar.height()).clamp(0.0, 1.0)));
            }
        }
        for (index, time) in times.iter().enumerate() {
            let at = dot(bar, index, *time);
            ui.painter().circle(at, 4.0, if index == picked { theme::accent() } else { theme::text() }, Stroke::new(1.5, Color32::from_black_alpha(190)));
        }
        response.on_hover_text("Double-click to add a point, and right-click one to remove it");
    });
    ui.data_mut(|d| d.insert_temp(key, picked));
    (picked, change)
}

enum Change {
    Added(usize),
    Removed(usize),
    /// Held at this share of the bar's height.
    Dragged(f32),
}

fn color_sequence(ui: &mut Ui, key: egui::Id, points: &mut Vec<(f32, [f32; 3])>) {
    if points.is_empty() {
        return;
    }
    let was = points.clone();
    let shade = |c: Vec3| Color32::from_rgb((c.x * 255.0).round() as u8, (c.y * 255.0).round() as u8, (c.z * 255.0).round() as u8);
    let paint = |painter: &egui::Painter, bar: Rect| {
        let mut mesh = Mesh::default();
        for (time, color) in &was {
            let x = bar.left() + bar.width() * time;
            let at = mesh.vertices.len() as u32;
            let color = shade(Vec3::from(*color).clamp(Vec3::ZERO, Vec3::ONE));
            mesh.colored_vertex(pos2(x, bar.top()), color);
            mesh.colored_vertex(pos2(x, bar.bottom()), color);
            if at > 0 {
                mesh.add_triangle(at - 2, at - 1, at);
                mesh.add_triangle(at - 1, at, at + 1);
            }
        }
        painter.add(Drawn::mesh(mesh));
        painter.rect_stroke(bar, 0.0, Stroke::new(1.0, theme::border()), egui::StrokeKind::Outside);
    };
    let mut times: Vec<f32> = points.iter().map(|p| p.0).collect();
    let (picked, change) = sequence_bar(ui, key, "Color", &mut times, FIELD_HEIGHT, paint, |bar, _, time| pos2(bar.left() + bar.width() * time, bar.center().y));
    match change {
        Some(Change::Added(at)) => points.insert(at, (times[at], instances::color_along(&was, times[at]).into())),
        Some(Change::Removed(at)) => _ = points.remove(at),
        _ => points.iter_mut().zip(&times).for_each(|(p, t)| p.0 = *t),
    }
    let last = points.len() - 1;
    prop_row(ui, "", |ui| {
        let point = &mut points[picked];
        let mut color = point.1.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        if ui.color_edit_button_srgb(&mut color).changed() {
            point.1 = color.map(|c| f32::from(c) / 255.0);
        }
        time_field(ui, &mut point.0, picked == 0 || picked == last, &times, picked);
    });
}

fn time_field(ui: &mut Ui, time: &mut f32, fixed: bool, times: &[f32], picked: usize) {
    theme::sunken(ui);
    let range = if fixed { *time..=*time } else { times[picked - 1]..=times[picked + 1] };
    ui.add_enabled_ui(!fixed, |ui| ui.add_sized([46.0, FIELD_HEIGHT], channel_field(time, 0.005).range(range))).inner.on_hover_text("When in its life, from 0 to 1");
}

fn number_sequence(ui: &mut Ui, key: egui::Id, label: &str, points: &mut Vec<Point>, range: std::ops::RangeInclusive<f32>) {
    if points.is_empty() {
        return;
    }
    let was = points.clone();
    // Open-ended ones fit the tallest point, held while one's dragged so the bar stays put.
    let top_key = key.with("top");
    let tallest = was.iter().map(|p| p.value + p.envelope).fold(0.0, f32::max);
    let held = ui.data(|d| d.get_temp::<f32>(top_key)).filter(|_| ui.input(|i| i.pointer.any_down()));
    let fitted = if tallest > 0.0 { tallest * 1.25 } else { 1.0 };
    let (low, high) = (*range.start(), if range.end().is_finite() { *range.end() } else { held.unwrap_or(fitted) });
    ui.data_mut(|d| d.insert_temp(top_key, high));
    let y = move |bar: Rect, value: f32| bar.bottom() - bar.height() * ((value - low) / (high - low)).clamp(0.0, 1.0);
    let paint = |painter: &egui::Painter, bar: Rect| {
        painter.rect(bar, 2.0, theme::panel_deep(), Stroke::new(1.0, theme::border()), egui::StrokeKind::Inside);
        let x = |time: f32| bar.left() + bar.width() * time;
        for pair in was.windows(2) {
            let [a, b] = pair else { continue };
            if a.envelope > 0.0 || b.envelope > 0.0 {
                let corner = |p: &Point, side: f32| pos2(x(p.time), y(bar, p.value + p.envelope * side));
                painter.add(Drawn::convex_polygon(vec![corner(a, 1.0), corner(b, 1.0), corner(b, -1.0), corner(a, -1.0)], theme::accent().gamma_multiply(0.2), Stroke::NONE));
            }
        }
        let line: Vec<Pos2> = was.iter().map(|p| pos2(x(p.time), y(bar, p.value))).collect();
        painter.add(Drawn::line(line, Stroke::new(1.5, theme::accent_soft())));
    };
    let mut times: Vec<f32> = points.iter().map(|p| p.time).collect();
    let values: Vec<f32> = points.iter().map(|p| p.value).collect();
    let dot = |bar: Rect, index: usize, time: f32| pos2(bar.left() + bar.width() * time, y(bar, values.get(index).copied().unwrap_or(low)));
    let (picked, change) = sequence_bar(ui, key, label, &mut times, SEQUENCE_HEIGHT, paint, dot);
    match change {
        Some(Change::Added(at)) => {
            let time = times[at];
            let value = instances::along(&was, time, 0.0);
            points.insert(at, Point { time, value, envelope: instances::along(&was, time, 1.0) - value });
        }
        Some(Change::Removed(at)) => _ = points.remove(at),
        Some(Change::Dragged(share)) => {
            points[picked].time = times[picked];
            points[picked].value = low + (high - low) * share;
        }
        None => {}
    }
    let last = points.len() - 1;
    prop_row(ui, "", |ui| {
        let point = &mut points[picked];
        theme::sunken(ui);
        let speed = f64::from(high - low) * 0.004;
        ui.add_sized([50.0, FIELD_HEIGHT], channel_field(&mut point.value, speed).range(range.clone())).on_hover_text("Value");
        ui.add_sized([46.0, FIELD_HEIGHT], channel_field(&mut point.envelope, speed).range(0.0..=f32::INFINITY).prefix("\u{b1}")).on_hover_text("How much each one differs");
        time_field(ui, &mut point.time, picked == 0 || picked == last, &times, picked);
    });
}
