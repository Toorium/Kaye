//! Smart Timeline: the animation ends on its last key.

use std::collections::HashSet;
use std::path::Path;

use kaye::animation::Animation;
use kaye::history::History;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::scene::Scene;

fn rig() -> (Scene, Animation) {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/R6Rig.rbxm")).unwrap().scene;
    scene.evaluate();
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    animation.shown = Some(0);
    (scene, animation)
}

#[test]
fn the_end_follows_the_last_key_both_ways() {
    let (scene, mut animation) = rig();
    assert!(!animation.end_on_last_key(&scene), "there's nothing to go by yet");
    animation.set_key(1, 0, Xf::IDENTITY);
    assert!(!animation.end_on_last_key(&scene), "one key has no length");
    assert_eq!(animation.end, 120);
    animation.set_key(2, 20, Xf::IDENTITY);
    assert!(animation.end_on_last_key(&scene));
    assert_eq!(animation.end, 20);
    assert!(!animation.end_on_last_key(&scene), "it's there already");
    animation.set_key(1, 30, Xf::IDENTITY);
    assert!(animation.end_on_last_key(&scene));
    assert_eq!(animation.end, 30);
    animation.remove_key(1, 30);
    assert!(animation.end_on_last_key(&scene));
    assert_eq!(animation.end, 20);
}

#[test]
fn undo_puts_back_the_end_with_the_key() {
    let (mut scene, mut animation) = rig();
    animation.set_key(1, 0, Xf::IDENTITY);
    animation.set_key(1, 20, Xf::IDENTITY);
    animation.end_on_last_key(&scene);
    let before = animation.clone();
    animation.set_key(1, 30, Xf::IDENTITY);
    let mut history = History::default();
    history.push_edit("Key", Vec::new(), before, animation.clone());
    assert!(history.newest_changed_keys());
    animation.end_on_last_key(&scene);
    history.end_newest_on(animation.end);
    history.tag_keys(&HashSet::new(), &HashSet::new());
    history.undo(&mut scene, &mut animation);
    assert_eq!(animation.end, 20);
    history.redo(&mut scene, &mut animation);
    assert_eq!((animation.end, animation.key_at(1, 30).is_some()), (30, true));
}
