//! Audio sources of the tree, on an audio that only renders into memory.

use te_audio::{Audio, Sound};
use te_scene::{AudioSource, Camera3D, DVec3, Node3D, Speakers, Stage};

#[test]
fn sources_start_stop_end_and_are_heard_from_their_side() {
    let audio = Audio::offline(8000);
    let tone = Sound::from_samples(8000, 1, &[0.5; 800]).expect("a tenth of a second");
    let mut stage = Stage::default();
    let camera = stage.add_root("camera", Camera3D::default());
    let holder = stage.add_root("holder", Node3D);
    stage.tree.transform3_mut(holder).unwrap().position = DVec3::new(5.0, 0.0, 0.0);
    let mut source = AudioSource::new("tone");
    source.spatial = true;
    let source = stage.add(holder, "source", source);
    let mut speakers = Speakers::default();
    let update = |stage: &mut Stage, speakers: &mut Speakers| {
        speakers.update(&mut stage.tree, &audio, |name| {
            (name == "tone").then(|| tone.clone())
        });
    };
    let render = |frames: usize| {
        let mut out = vec![0.0f32; frames * 2];
        assert!(audio.render(&mut out));
        out.chunks(2).fold((0.0f32, 0.0f32), |a, s| {
            (a.0.max(s[0].abs()), a.1.max(s[1].abs()))
        })
    };

    update(&mut stage, &mut speakers);
    assert!(speakers.voice(source).is_none());
    stage.tree.get_mut::<AudioSource>(source).unwrap().play();
    update(&mut stage, &mut speakers);
    // To the right of the listener: the right side only.
    let (left, right) = render(100);
    assert!(left < 0.01 && right > 0.2, "{left} {right}");
    // It ends, and the node knows.
    render(2000);
    update(&mut stage, &mut speakers);
    assert!(speakers.voice(source).is_none());
    assert!(!stage.tree.get::<AudioSource>(source).unwrap().is_playing());
    // Playing again, and stopping by freeing the node.
    stage.tree.get_mut::<AudioSource>(source).unwrap().play();
    update(&mut stage, &mut speakers);
    let voice = speakers.voice(source).expect("playing").clone();
    stage.tree.free(holder);
    update(&mut stage, &mut speakers);
    assert!(!voice.is_playing());
    assert!(stage.tree.contains(camera));
}
