//! Scaling what's picked, with S or the Scale tool's handles. Each step is worked out from how
//! things were when it began, since a rig scaled a little at a time would drift.

use egui::Pos2;

use super::{KayeApp, OpKind, Selection, Session, ToastKind};
use crate::animation::Animation;
use crate::gizmo::{AxisLock, Moving};
use crate::scale::{self, Scaled};
use crate::scene::{AtRest, RigId, RigKind, Scene};

pub(super) struct Scaling {
    what: Vec<Scaled>,
    scene: Scene,
    animation: Animation,
    shown: glam::Vec3,
}

impl KayeApp {
    /// What a scale would change, and where its handles go. Bones and cameras have no size.
    pub(super) fn scalable(&self) -> Option<(Moving, Vec<Scaled>)> {
        let rigs = || self.extra_rigs.iter().copied();
        let whole = |rig: &RigId| !self.scene.rigs[*rig].removed && self.scene.rigs[*rig].visible && self.scene.rigs[*rig].kind != RigKind::Camera;
        let mut what = Vec::new();
        let moving = match self.selection {
            Selection::Rig(rig) if whole(&rig) => {
                what.push(Scaled::Rig(rig));
                what.extend(rigs().filter(|r| *r != rig).filter(whole).map(Scaled::Rig));
                Moving::Rig(rig)
            }
            Selection::Part(part) if self.scene.part_is_visible(part) => {
                what.push(Scaled::Part(part));
                what.extend(self.rigging.picks.iter().copied().filter(|p| *p != part).map(Scaled::Part));
                Moving::Part(part)
            }
            Selection::Bone(bone) => {
                let part = self.scene.bones[bone].part.filter(|_| self.scene.bone_is_visible(bone))?;
                what.push(Scaled::Part(part));
                what.extend(self.extra_bones.iter().filter(|b| **b != bone).filter_map(|b| self.scene.bones[*b].part).map(Scaled::Part));
                Moving::Bone(bone)
            }
            _ => return None,
        };
        Some((moving, what))
    }

    pub(super) fn begin_scale(&mut self, ctx: &egui::Context) {
        let mouse = ctx.input(|i| i.pointer.latest_pos()).unwrap_or(self.viewport_rect.center());
        if !self.start_scale(None, true, mouse) && matches!(self.selection, Selection::Bone(_)) {
            self.toast(ToastKind::Warning, "Bones can't be scaled, since a Roblox animation can't hold a size. Pick the whole rig in the Workspace, or one of its parts.".to_string());
        }
    }

    pub(super) fn start_scale(&mut self, lock: Option<AxisLock>, modal: bool, mouse: Pos2) -> bool {
        let Some((moving, what)) = self.scalable() else {
            return false;
        };
        self.pause();
        self.commit_open_edits();
        self.stop_placing_point();
        let uniform = matches!(moving, Moving::Rig(_));
        let lock = lock.filter(|_| !uniform || !modal);
        self.session = Some(Session::for_scale(moving, moving.frame(&self.scene), uniform, lock, modal, mouse));
        // The one kept is the real one, since a copy forgets a few things that are never saved.
        let copy = self.copy_of_scene();
        let scene = std::mem::replace(&mut self.scene, copy);
        self.scaling = Some(Box::new(Scaling { what, scene, animation: self.animation.clone(), shown: glam::Vec3::ONE }));
        true
    }

    fn copy_of_scene(&self) -> Scene {
        Scene { at_rest: AtRest(self.scene.at_rest.0, None), ..self.scene.clone() }
    }

    /// Shows the scale the mouse has it at.
    pub(super) fn follow_scale(&mut self) {
        let Some(session) = self.session.as_ref().filter(|s| s.op == OpKind::Scale) else {
            return;
        };
        let factor = session.factor;
        let Some(scaling) = self.scaling.as_mut().filter(|s| s.shown != factor) else {
            return;
        };
        scaling.shown = factor;
        let mut scene = Scene { at_rest: AtRest(scaling.scene.at_rest.0, None), ..scaling.scene.clone() };
        let mut animation = scaling.animation.clone();
        for what in &scaling.what {
            scale::scale(&mut scene, &mut animation, *what, factor);
        }
        (self.scene, self.animation) = (scene, animation);
        self.scene.evaluate();
        // Skinned meshes bend from how the rig rests, which is what just changed.
        self.rest_pose.take();
    }

    /// Ends a scale, keeping it or putting everything back. Returns whether there was one.
    pub(super) fn end_scale(&mut self, keep: bool) -> bool {
        if self.session.as_ref().is_none_or(|s| s.op != OpKind::Scale) {
            return false;
        }
        self.session = None;
        let Some(scaling) = self.scaling.take() else {
            return true;
        };
        let Scaling { what, scene, animation, shown } = *scaling;
        (self.scene, self.animation) = (scene, animation);
        self.scene.evaluate();
        self.rest_pose.take();
        if keep && shown != glam::Vec3::ONE {
            let label = match what[0] {
                Scaled::Rig(_) => "Scale rig",
                Scaled::Part(_) => "Scale part",
            };
            self.edit_rig(label, |scene, animation| what.iter().for_each(|what| scale::scale(scene, animation, *what, shown)));
        }
        true
    }

    /// Sets how big a rig is next to how it came in, from a field being dragged or typed in.
    pub(super) fn touch_scale(&mut self, rig: RigId, scale: f32) {
        self.start_live_edit("Scale rig");
        let poses = self.poses();
        if let Some(edit) = &mut self.live_edit {
            edit.poses.get_or_insert(poses);
        }
        let by = scale / self.scene.rigs[rig].scale;
        scale::scale_rig(&mut self.scene, &mut self.animation, rig, by);
        // Exactly what was asked for, however many steps it took.
        self.scene.rigs[rig].scale = scale;
        self.rest_pose.take();
    }
}
