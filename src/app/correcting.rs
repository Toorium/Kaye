//! Correct Animation: goes through what Autocorrect found, one at a time. The rig stays as it's
//! keyed, with a see-through copy of it corrected, and the keys are marked on the timeline.
//! Nothing changes until something's accepted, which is one undo step each time.
//!
//! With Autocorrect While Animating on, the same thing starts out as a small card that only
//! says there's something to look at.

use std::collections::{HashMap, HashSet};

use egui::{Align2, Area, Checkbox, Id, Order, RichText, Slider, Ui, vec2};

use super::rig_mode::Mode;
use super::{KayeApp, ToastKind, chrome, theme};
use crate::animation::{Animation, FrameNumber, KeyId};
use crate::autocorrect::{self, Fix, Settings};
use crate::onion::{Ghost, Side};
use crate::scene::{BoneId, RigId};
use crate::settings::Action;

/// More keys changed at once than this were pasted, recorded or brought in, not animated.
const BY_HAND: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    All,
    Bones,
    Keys,
    /// Keys set since Autocorrect While Animating began watching.
    Fresh,
}

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Scope::All => "Whole Animation",
            Scope::Bones => "Picked Bones",
            Scope::Keys => "Picked Keys",
            Scope::Fresh => "New Keys",
        }
    }
}

pub struct Correcting {
    rig: RigId,
    scope: Scope,
    /// The keys it may change.
    keys: HashSet<KeyId>,
    skipped: HashSet<KeyId>,
    /// Being put right once is enough, even when the ones beside it change later.
    corrected: HashSet<KeyId>,
    pub fixes: Vec<Fix>,
    at: usize,
    /// Still only the small card.
    quiet: bool,
    /// What `fixes` was worked out from.
    seen: (u64, Settings),
    copy: Option<Copy>,
}

/// The rig as it would be, kept until the frame or the suggestion changes.
struct Copy {
    of: (Fix, i32, u64),
    ghosts: Vec<Ghost>,
}

/// What Autocorrect While Animating has seen so far.
#[derive(Default)]
pub struct Watching {
    before: Option<Animation>,
    fresh: HashSet<KeyId>,
    skipped: HashSet<KeyId>,
}

impl Correcting {
    fn fix(&self) -> Option<&Fix> {
        self.fixes.get(self.at)
    }

    pub fn ghosts(&self) -> &[Ghost] {
        self.copy.as_ref().filter(|_| !self.quiet).map_or(&[], |c| &c.ghosts)
    }

    /// The frames to mark for each bone, with where the key would go when it's its time that's
    /// off. The one being looked at is true.
    pub fn marks(&self) -> HashMap<BoneId, Vec<(FrameNumber, Option<FrameNumber>, bool)>> {
        let mut marks: HashMap<BoneId, Vec<_>> = HashMap::new();
        for (index, fix) in self.fixes.iter().enumerate() {
            let to = if let Fix::Timing { to, .. } = fix { Some(*to) } else { None };
            for (bone, frame) in fix.keys() {
                marks.entry(bone).or_default().push((frame, to, index == self.at && !self.quiet));
            }
        }
        marks
    }
}

impl KayeApp {
    fn keys_of(&self, rig: RigId, of: impl Fn(BoneId) -> bool) -> HashSet<KeyId> {
        let tracks = self.animation.tracks.iter().filter(|(b, _)| self.scene.bones[**b].rig == rig && of(**b));
        tracks.flat_map(|(b, track)| track.keys.iter().map(move |k| (*b, k.frame))).collect()
    }

    /// Opens the box. `picked` starts it on the picked keys instead of everything.
    pub fn correct_animation(&mut self, picked: bool) {
        self.commit_open_edits();
        let rig = if picked { self.timeline.selected.iter().next().map(|(b, _)| self.scene.bones[*b].rig) } else { self.focused_rig() };
        let Some(rig) = rig.filter(|r| !self.keys_of(*r, |_| true).is_empty()) else {
            self.toast(ToastKind::Warning, "There are no keys to correct.");
            return;
        };
        self.clean_up = None;
        let scope = if picked { Scope::Keys } else { Scope::All };
        self.correcting = Some(Correcting {
            rig,
            scope,
            keys: self.scope_keys(rig, scope),
            skipped: HashSet::new(),
            corrected: HashSet::new(),
            fixes: Vec::new(),
            at: 0,
            quiet: false,
            seen: (0, self.settings.animation.correct),
            copy: None,
        });
        self.look_again();
        self.show_fix();
    }

    fn scope_keys(&self, rig: RigId, scope: Scope) -> HashSet<KeyId> {
        match scope {
            Scope::All => self.keys_of(rig, |_| true),
            Scope::Bones => self.keys_of(rig, |b| self.is_bone_selected(b)),
            Scope::Keys => self.timeline.selected.iter().filter(|(b, _)| self.scene.bones[*b].rig == rig).copied().collect(),
            Scope::Fresh => self.watching.fresh.clone(),
        }
    }

    /// Works the suggestions out from the animation as it is now.
    fn look_again(&mut self) {
        let settings = self.settings.animation.correct;
        let Some(mut now) = self.correcting.take() else { return };
        if matches!(now.scope, Scope::All | Scope::Bones) {
            // Keys made meanwhile count too.
            let bones: HashSet<BoneId> = now.keys.iter().map(|(b, _)| *b).collect();
            now.keys = self.keys_of(now.rig, |b| now.scope == Scope::All || bones.contains(&b));
        }
        now.fixes = autocorrect::look(&self.scene, &self.animation, Some(&now.keys), settings, &(&now.skipped | &now.corrected));
        now.at = now.at.min(now.fixes.len().saturating_sub(1));
        now.seen = (self.history.revision(), settings);
        self.correcting = Some(now);
    }

    /// Goes to the frame of the one being looked at.
    fn show_fix(&mut self) {
        let frame = self.correcting.as_ref().and_then(Correcting::fix).map(|f| if let Fix::Timing { to, .. } = f { *to } else { f.frame() });
        if let Some(frame) = frame {
            self.pause();
            self.set_frame(frame as f32);
        }
    }

    fn accept_fix(&mut self) {
        let Some(now) = &mut self.correcting else { return };
        let Some(fix) = now.fixes.get(now.at).cloned() else { return };
        carry(&mut now.keys, &fix);
        carry(&mut self.watching.fresh, &fix);
        if !fix.is_timing() {
            now.corrected.extend(fix.keys());
        }
        self.edit_animation(if fix.is_timing() { "Correct Timing" } else { "Correct Pose" }, |a| autocorrect::accept(a, &fix));
        self.look_again();
        self.show_fix();
    }

    fn accept_all_fixes(&mut self) {
        let Some(now) = &self.correcting else { return };
        let (keys, skipped, settings) = (now.keys.clone(), &now.skipped | &now.corrected, self.settings.animation.correct);
        let mut corrected = self.animation.clone();
        let done = autocorrect::accept_all(&self.scene, &mut corrected, Some(&keys), settings, &skipped);
        if let Some(now) = &mut self.correcting {
            for fix in &done {
                carry(&mut now.keys, fix);
                carry(&mut self.watching.fresh, fix);
                if !fix.is_timing() {
                    now.corrected.extend(fix.keys());
                }
            }
        }
        self.edit_animation("Correct Animation", |a| *a = corrected);
        self.look_again();
    }

    fn skip_fix(&mut self) {
        let Some(now) = &mut self.correcting else { return };
        if let Some(fix) = now.fixes.get(now.at) {
            now.skipped.extend(fix.keys());
            self.watching.skipped.extend(fix.keys());
        }
        self.look_again();
        self.show_fix();
    }

    fn step_fix(&mut self, by: isize) {
        if let Some(now) = &mut self.correcting {
            let count = now.fixes.len().max(1) as isize;
            now.at = (now.at as isize + by).rem_euclid(count) as usize;
        }
        self.show_fix();
    }

    /// Keeps up with the animation, and with Autocorrect While Animating on, looks at the keys
    /// that were just set. Goes once a frame.
    pub(super) fn follow_corrections(&mut self) {
        if self.live_edit.is_some() || self.session.is_some() {
            return;
        }
        if self.mode != Mode::Animation {
            self.correcting = None;
            return;
        }
        self.watch_new_keys();
        let state = (self.history.revision(), self.settings.animation.correct);
        if self.correcting.as_ref().is_some_and(|c| c.seen != state) {
            if self.correcting.as_ref().is_some_and(|c| self.scene.rigs.get(c.rig).is_none_or(|r| r.removed)) {
                self.correcting = None;
                return;
            }
            // Undone, say, which leaves it out of line again.
            if let Some(now) = self.correcting.as_mut().filter(|c| c.seen.0 != state.0) {
                now.corrected.clear();
            }
            self.look_again();
        }
        self.correcting.take_if(|c| c.quiet && c.fixes.is_empty());
        self.copy_corrected();
    }

    fn watch_new_keys(&mut self) {
        if !self.settings.animation.correct_while_animating {
            self.watching = Watching::default();
            self.correcting.take_if(|c| c.quiet);
            return;
        }
        let before = match &self.watching.before {
            Some(before) if *before == self.animation => return,
            // Another animation has nothing to do with this one's keys.
            Some(before) if before.shown == self.animation.shown => self.watching.before.replace(self.animation.clone()).unwrap(),
            _ => {
                self.watching = Watching { before: Some(self.animation.clone()), ..Default::default() };
                self.correcting.take_if(|c| c.quiet);
                return;
            }
        };
        let mut set: Vec<KeyId> = Vec::new();
        for (bone, track) in self.animation.tracks.iter().filter(|(b, t)| before.tracks.get(b) != Some(t)) {
            let old = before.tracks.get(bone);
            set.extend(track.keys.iter().filter(|k| old.and_then(|t| t.key_at(k.frame)).is_none_or(|o| o.pose != k.pose)).map(|k| (*bone, k.frame)));
        }
        let fits = |(bone, frame): &KeyId| self.animation.key_at(*bone, *frame).is_some();
        self.watching.fresh.retain(fits);
        if set.is_empty() || set.len() > BY_HAND || self.correcting.as_ref().is_some_and(|c| !c.quiet) {
            return;
        }
        // One that's been changed again can be looked at again.
        self.watching.skipped.retain(|k| !set.contains(k));
        let rig = self.scene.bones[set[0].0].rig;
        self.watching.fresh.extend(set);
        self.correcting = Some(Correcting {
            rig,
            scope: Scope::Fresh,
            keys: self.watching.fresh.clone(),
            skipped: self.watching.skipped.clone(),
            corrected: HashSet::new(),
            fixes: Vec::new(),
            at: 0,
            quiet: true,
            seen: (0, self.settings.animation.correct),
            copy: None,
        });
        self.look_again();
    }

    /// Stands the copy the way the rig would be on this frame.
    fn copy_corrected(&mut self) {
        let (frame, playing) = (self.whole_frame(), self.playing);
        let Some(now) = &mut self.correcting else { return };
        let Some(fix) = now.fixes.get(now.at).filter(|_| !now.quiet && !playing) else {
            now.copy = None;
            return;
        };
        let of = (fix.clone(), frame, now.seen.0);
        if now.copy.as_ref().is_some_and(|c| c.of == of) {
            return;
        }
        let (mut corrected, mut world) = (self.animation.clone(), self.scene.clone());
        autocorrect::accept(&mut corrected, fix);
        corrected.apply(&mut world, frame as f32);
        let details = &world.rigs[now.rig];
        let ghost = Ghost {
            rig: now.rig,
            frame,
            side: Side::After,
            strength: 1.0,
            parts: details.parts.iter().map(|p| world.parts[*p].world).collect(),
            bones: details.bones.iter().map(|b| world.bones[*b].frame).collect(),
        };
        now.copy = Some(Copy { of, ghosts: vec![ghost] });
    }
}

/// Has a set of keys follow ones that go to another frame.
fn carry(keys: &mut HashSet<KeyId>, fix: &Fix) {
    if let Fix::Timing { bones, frame, to } = fix {
        for bone in bones {
            if keys.remove(&(*bone, *frame)) {
                keys.insert((*bone, *to));
            }
        }
    }
}

/// Enter accepts and Esc closes. Returns whether it took one.
pub fn keys(app: &mut KayeApp, ctx: &egui::Context) -> bool {
    let Some(now) = app.correcting.as_ref().filter(|c| !c.quiet) else {
        return false;
    };
    let any = now.fix().is_some();
    if app.pressed(ctx, Action::Cancel) {
        app.correcting = None;
    } else if app.pressed(ctx, Action::Confirm) {
        if any { app.accept_fix() } else { app.correcting = None }
    } else {
        return false;
    }
    true
}

enum Said {
    Accept,
    Skip,
    AcceptAll,
    Close,
    Step(isize),
    Scope(Scope),
    Review,
    Dismiss,
}

/// The box or the card, in the bottom right of the 3D view.
pub fn window(app: &mut KayeApp, ctx: &egui::Context, view: egui::Rect) {
    let Some(quiet) = app.correcting.as_ref().map(|c| c.quiet) else {
        return;
    };
    let place = view.right_bottom() - vec2(12.0, 12.0);
    let said = if quiet {
        let area = Area::new(Id::unique("autocorrect_card")).order(Order::Foreground).pivot(Align2::RIGHT_BOTTOM).fixed_pos(place);
        area.show(ctx, |ui| chrome::dialog_frame(ctx).inner_margin(8).show(ui, |ui| card(app, ui)).inner).inner
    } else {
        let area = Area::new(Id::unique("correct_animation")).order(Order::Foreground).movable(true).pivot(Align2::RIGHT_BOTTOM).default_pos(place);
        area.show(ctx, |ui| chrome::dialog_frame(ctx).show(ui, |ui| contents(app, ui)).inner).inner
    };
    match said {
        None => {}
        Some(Said::Accept) => app.accept_fix(),
        Some(Said::Skip) => app.skip_fix(),
        Some(Said::AcceptAll) => app.accept_all_fixes(),
        Some(Said::Close) => app.correcting = None,
        Some(Said::Step(by)) => app.step_fix(by),
        Some(Said::Scope(scope)) => {
            if let Some(rig) = app.correcting.as_ref().map(|c| c.rig) {
                let keys = app.scope_keys(rig, scope);
                if let Some(now) = &mut app.correcting {
                    (now.scope, now.keys, now.at) = (scope, keys, 0);
                }
                app.look_again();
                app.show_fix();
            }
        }
        Some(Said::Review) => {
            if let Some(now) = &mut app.correcting {
                now.quiet = false;
            }
            app.show_fix();
        }
        Some(Said::Dismiss) => {
            if let Some(now) = app.correcting.take() {
                app.watching.skipped.extend(now.fixes.iter().flat_map(Fix::keys));
            }
        }
    }
}

fn card(app: &KayeApp, ui: &mut Ui) -> Option<Said> {
    let count = app.correcting.as_ref()?.fixes.len();
    ui.horizontal(|ui| {
        theme::raised(ui);
        let text = if count == 1 { "1 key looks out of line".to_string() } else { format!("{count} keys look out of line") };
        ui.label(text);
        ui.add_space(4.0);
        if ui.button("Review").clicked() {
            return Some(Said::Review);
        }
        ui.button("Skip").clicked().then_some(Said::Dismiss)
    })
    .inner
}

fn contents(app: &mut KayeApp, ui: &mut Ui) -> Option<Said> {
    let mut said = None;
    ui.set_width(330.0);
    ui.horizontal(|ui| {
        chrome::dialog_title(ui, "Correct Animation");
        ui.label(RichText::new("Experimental").font(theme::small_font()).color(theme::text_faint()));
    });
    ui.add_space(10.0);
    let bones = !app.selected_bones().is_empty();
    let picked = !app.timeline.selected.is_empty();
    let now = app.correcting.as_ref()?;
    let settings = &mut app.settings.animation.correct;
    egui::Grid::new("correct_settings").num_columns(2).spacing(vec2(12.0, 7.0)).show(ui, |ui| {
        ui.label("Check");
        chrome::dropdown("correct_scope").selected_text(now.scope.label()).width(150.0).show_ui(ui, |ui| {
            for (scope, can) in [(Scope::All, true), (Scope::Bones, bones), (Scope::Keys, picked)] {
                if ui.add_enabled(can, egui::Button::selectable(now.scope == scope, scope.label())).clicked() {
                    said = Some(Said::Scope(scope));
                }
            }
        });
        ui.end_row();
        ui.label("Strength");
        ui.scope(|ui| {
            theme::sunken(ui);
            ui.spacing_mut().slider_width = 150.0;
            ui.add(Slider::new(&mut settings.strength, 0.0..=1.0).max_decimals(2));
        });
        ui.end_row();
        ui.label("Correct");
        ui.horizontal(|ui| {
            ui.add(Checkbox::new(&mut settings.poses, "Poses"));
            ui.add_space(8.0);
            ui.add(Checkbox::new(&mut settings.timing, "Timing"));
        });
        ui.end_row();
    });
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
    let Some(fix) = now.fix() else {
        ui.label(RichText::new("Nothing looks out of line.").color(theme::text_dim()));
        ui.add_space(12.0);
        return chrome::dialog_buttons(ui, |ui| ui.add(chrome::main_button("Done")).clicked()).then_some(Said::Close).or(said);
    };
    let (title, detail) = describe(app, fix);
    let (at, count) = (now.at, now.fixes.len());
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).color(theme::ink()));
            ui.label(RichText::new(detail).color(theme::text_dim()));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            theme::raised(ui);
            if ui.add_enabled(count > 1, egui::Button::new("\u{203A}")).clicked() {
                said = Some(Said::Step(1));
            }
            ui.label(RichText::new(format!("{} of {count}", at + 1)).color(theme::text_dim()));
            if ui.add_enabled(count > 1, egui::Button::new("\u{2039}")).clicked() {
                said = Some(Said::Step(-1));
            }
        });
    });
    ui.add_space(12.0);
    chrome::dialog_buttons(ui, |ui| {
        let buttons = [(chrome::main_button("Accept"), Said::Accept), (chrome::dialog_button("Skip"), Said::Skip), (chrome::dialog_button("Accept All"), Said::AcceptAll), (chrome::dialog_button("Close"), Said::Close)];
        for (button, says) in buttons {
            if ui.add(button).clicked() {
                said = Some(says);
            }
        }
    });
    said
}

/// What one would change, and how.
fn describe(app: &KayeApp, fix: &Fix) -> (String, String) {
    let name = |bone: BoneId| app.scene.bones[bone].name.clone();
    match fix {
        Fix::Pose { bone, frame, from, to } => {
            let (turn, along) = (from.rot.angle_between(to.rot).to_degrees(), from.pos.distance(to.pos));
            let mut how = Vec::new();
            if turn > 0.05 {
                how.push(format!("turns {turn:.1}\u{b0}"));
            }
            if along > 0.0005 {
                how.push(format!("moves {along:.2} studs"));
            }
            (format!("{} on frame {frame}", name(*bone)), format!("Pose: {}", how.join(" and ")))
        }
        Fix::Timing { bones, frame, to } => {
            let who = if bones.len() == 1 { name(bones[0]) } else { format!("{} bones", bones.len()) };
            let (by, way) = ((to - frame).abs(), if to > frame { "later" } else { "earlier" });
            (format!("{who} on frame {frame}"), format!("Timing: {by} {} {way}, on frame {to}", if by == 1 { "frame" } else { "frames" }))
        }
    }
}
