//! Undo and redo for pose and animation edits.

use std::collections::HashSet;

use crate::animation::{Animation, KeyId};
use crate::math::Xf;
use crate::scene::{BoneId, RigState, Scene};
use crate::strip::Clips;

#[derive(Clone, Debug)]
pub struct PoseChange {
    pub bone: BoneId,
    pub before: Xf,
    pub after: Xf,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub label: String,
    pub changes: Vec<PoseChange>,
    /// The whole animation before and after, when the edit touched it. Copies share
    /// the keys of every bone the edit left alone, so this stays small.
    pub animation: Option<Box<(Animation, Animation)>>,
    /// Modifiers and added objects before and after, when the edit touched them.
    pub rig: Option<Box<(RigState, RigState)>>,
    /// The references and sounds before and after, when the edit touched them.
    pub clips: Option<Box<(Clips, Clips)>>,
    /// The keys picked on the timeline before and after, so undo and redo pick the
    /// same keys again rather than whatever now sits on those frames.
    pub keys: Option<Box<(HashSet<KeyId>, HashSet<KeyId>)>>,
}

impl Step {
    fn new(label: impl Into<String>, changes: Vec<PoseChange>) -> Self {
        Self { label: label.into(), changes, animation: None, rig: None, clips: None, keys: None }
    }
}

pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// How many steps to keep. The oldest ones drop off.
    pub limit: usize,
    /// The keys picked when the step just undone or redone was made, for the timeline.
    restored_keys: Option<HashSet<KeyId>>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: 256,
            restored_keys: None,
        }
    }
}

impl History {
    pub fn push(&mut self, label: impl Into<String>, changes: Vec<PoseChange>) {
        if changes.is_empty() {
            return;
        }
        self.add(Step::new(label, changes));
    }

    pub fn push_edit(&mut self, label: impl Into<String>, changes: Vec<PoseChange>, before: Animation, after: Animation) {
        self.add(Step { animation: Some(Box::new((before, after))), ..Step::new(label, changes) });
    }

    /// For edits to modifiers and added objects, which can touch keys as well.
    pub fn push_rig(&mut self, label: impl Into<String>, before: (RigState, Animation), after: (RigState, Animation)) {
        self.push_all(label, Vec::new(), before, after);
    }

    /// For edits that change poses, keys and modifiers together, as a switch does.
    pub fn push_all(&mut self, label: impl Into<String>, changes: Vec<PoseChange>, before: (RigState, Animation), after: (RigState, Animation)) {
        self.add(Step {
            animation: Some(Box::new((before.1, after.1))),
            rig: Some(Box::new((before.0, after.0))),
            ..Step::new(label, changes)
        });
    }

    /// For edits to the references and sounds on the timeline.
    pub fn push_clips(&mut self, label: impl Into<String>, before: Clips, after: Clips) {
        self.add(Step { clips: Some(Box::new((before, after))), ..Step::new(label, Vec::new()) });
    }

    fn add(&mut self, step: Step) {
        self.undo.push(step);
        self.redo.clear();
        self.trim();
    }

    /// Notes which keys were picked before and after the newest step, unless it already
    /// knows. Returns true when the step took them.
    pub fn tag_keys(&mut self, before: &HashSet<KeyId>, after: &HashSet<KeyId>) -> bool {
        match self.undo.last_mut() {
            Some(step) if step.keys.is_none() => {
                step.keys = Some(Box::new((before.clone(), after.clone())));
                true
            }
            _ => false,
        }
    }

    /// Whether the newest step still needs to know which keys were picked.
    pub fn needs_keys(&self) -> bool {
        self.undo.last().is_some_and(|s| s.keys.is_none())
    }

    /// The keys that were picked as the step just undone or redone left them, once.
    pub fn take_restored_keys(&mut self) -> Option<HashSet<KeyId>> {
        self.restored_keys.take()
    }

    pub fn undo(&mut self, scene: &mut Scene, animation: &mut Animation) -> Option<String> {
        let step = self.undo.pop()?;
        for c in step.changes.iter().rev() {
            scene.bones[c.bone].pose = c.before;
        }
        if let Some(pair) = &step.animation {
            *animation = pair.0.clone();
        }
        if let Some(pair) = &step.rig {
            scene.restore_rig_state(&pair.0);
        }
        if let Some(pair) = &step.clips {
            scene.set_clips(pair.0.clone());
        }
        scene.evaluate();
        self.restored_keys = step.keys.as_ref().map(|k| k.0.clone());
        let label = step.label.clone();
        self.redo.push(step);
        Some(label)
    }

    pub fn redo(&mut self, scene: &mut Scene, animation: &mut Animation) -> Option<String> {
        let step = self.redo.pop()?;
        for c in &step.changes {
            scene.bones[c.bone].pose = c.after;
        }
        if let Some(pair) = &step.animation {
            *animation = pair.1.clone();
        }
        if let Some(pair) = &step.rig {
            scene.restore_rig_state(&pair.1);
        }
        if let Some(pair) = &step.clips {
            scene.set_clips(pair.1.clone());
        }
        scene.evaluate();
        self.restored_keys = step.keys.as_ref().map(|k| k.1.clone());
        let label = step.label.clone();
        self.undo.push(step);
        Some(label)
    }

    fn trim(&mut self) {
        if self.undo.len() > self.limit {
            let extra = self.undo.len() - self.limit;
            self.undo.drain(..extra);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.restored_keys = None;
        self.trim();
    }
}
