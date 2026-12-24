//! Undo and redo for pose and animation edits.

use std::collections::HashSet;

use crate::animation::{Animation, FrameNumber, KeyId};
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

/// The animation as a step knew it. Anything published since is still on Roblox, though.
fn swap(now: &Animation, step: &Animation) -> Animation {
    let mut animation = step.clone();
    animation.keep_published(now);
    animation
}

pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// How many steps to keep. The oldest ones drop off.
    pub limit: usize,
    /// The keys picked when the step just undone or redone was made, for the timeline.
    restored_keys: Option<HashSet<KeyId>>,
    /// Goes up with every step made, undone or redone.
    revision: u64,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: 256,
            restored_keys: None,
            revision: 0,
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

    /// Tells one state of the history from another, for whoever wants to know if it's moved on.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Changes what the newest step did to the animation, for a slider that's still moving.
    pub fn amend(&mut self, animation: &Animation, keys: &HashSet<KeyId>) {
        let Some(step) = self.undo.last_mut() else {
            return;
        };
        if let Some(pair) = &mut step.animation {
            pair.1 = animation.clone();
        }
        if let Some(pair) = &mut step.keys {
            pair.1 = keys.clone();
        }
    }

    /// Has the newest step leave the animation ending here too, so undoing it puts back the end
    /// along with the keys that moved it.
    pub fn end_newest_on(&mut self, end: FrameNumber) {
        if let Some(pair) = self.undo.last_mut().and_then(|s| s.animation.as_mut()) {
            pair.1.end = end;
        }
    }

    pub fn newest_changed_keys(&self) -> bool {
        self.undo.last().is_some_and(|s| s.animation.is_some())
    }

    /// Undoes the newest step for good, as if it had never been made.
    pub fn take_back(&mut self, scene: &mut Scene, animation: &mut Animation) {
        if self.undo(scene, animation).is_some() {
            self.redo.pop();
        }
    }

    fn add(&mut self, step: Step) {
        self.revision += 1;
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
        self.revision += 1;
        for c in step.changes.iter().rev() {
            scene.bones[c.bone].pose = c.before;
        }
        if let Some(pair) = &step.animation {
            *animation = swap(animation, &pair.0);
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
        self.revision += 1;
        for c in &step.changes {
            scene.bones[c.bone].pose = c.after;
        }
        if let Some(pair) = &step.animation {
            *animation = swap(animation, &pair.1);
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
        self.revision += 1;
        self.restored_keys = None;
        self.trim();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_can_be_changed_or_taken_back_while_its_the_newest() {
        let (mut scene, mut animation) = (Scene::default(), Animation::default());
        let mut history = History::default();
        let long = |end: i32| Animation { end, ..Animation::default() };
        history.push_edit("Longer", Vec::new(), animation.clone(), long(50));
        let made = history.revision();
        history.amend(&long(80), &HashSet::new());
        assert_eq!(history.revision(), made, "still the same step");
        history.undo(&mut scene, &mut animation);
        assert_eq!(animation, Animation::default());
        assert_ne!(history.revision(), made);
        history.redo(&mut scene, &mut animation);
        assert_eq!(animation, long(80));
        history.take_back(&mut scene, &mut animation);
        assert_eq!(animation, Animation::default());
        assert!(!history.can_undo() && !history.can_redo());
    }
}
