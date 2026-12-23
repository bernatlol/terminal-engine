//! Playing the [`AudioSource`] nodes of a tree, with the spatial ones placed around the camera.

use std::collections::BTreeMap;

use te_audio::spatial::{Listener, hear};
use te_audio::{Audio, PlayOptions, Sound, Voice};

use crate::nodes_game::AudioSource;
use crate::nodes2d::Camera2D;
use crate::nodes3d::current_camera;
use crate::tree::{NodeId, Place, Tree};

/// What is sounding for the nodes of a tree.
#[derive(Debug)]
pub struct Speakers {
    voices: BTreeMap<NodeId, (u64, Voice)>,
    /// Distance in pixels at which a spatial 2D source is no longer heard.
    pub reach_2d: f64,
    /// The same for 3D sources, in world units.
    pub reach_3d: f64,
}

impl Default for Speakers {
    fn default() -> Self {
        Self {
            voices: BTreeMap::new(),
            reach_2d: 400.0,
            reach_3d: 25.0,
        }
    }
}

/// How loud and to which side a source is heard: (factor of its volume, pan).
fn heard(tree: &Tree, id: NodeId, reach_2d: f64, reach_3d: f64) -> (f32, f32) {
    let listen = |listener: Listener, at: glam::DVec3, reach: f64| {
        let heard = hear(&listener, at.as_vec3().to_array(), reach as f32);
        (heard.volume, heard.pan)
    };
    match tree.place(id) {
        Place::D3(_) => match current_camera(tree) {
            Some(eye) => {
                let listener = Listener {
                    position: tree.global_position3(eye).as_vec3().to_array(),
                    right: tree.right(eye).as_vec3().to_array(),
                };
                listen(listener, tree.global_position3(id), reach_3d)
            }
            None => (1.0, 0.0),
        },
        Place::D2(_) => {
            // The listener is at the camera; without one, sources are not placed.
            let camera = tree.find_all::<Camera2D>(tree.root()).first().copied();
            match camera {
                Some(camera) => {
                    let listener = Listener {
                        position: tree
                            .global_position2(camera)
                            .extend(0.0)
                            .as_vec3()
                            .to_array(),
                        ..Listener::default()
                    };
                    listen(listener, tree.global_position2(id).extend(0.0), reach_2d)
                }
                None => (1.0, 0.0),
            }
        }
        Place::None => (1.0, 0.0),
    }
}

impl Speakers {
    /// Starts, stops and places the voices according to the tree. Call it once per step or frame.
    /// `sound` gives the sound of a name, or `None` if there is none.
    ///
    /// A spatial source is where its nearest ancestor with a position is; the others are heard the
    /// same everywhere.
    pub fn update(
        &mut self,
        tree: &mut Tree,
        audio: &Audio,
        mut sound: impl FnMut(&str) -> Option<Sound>,
    ) {
        // A source takes the position of the nearest ancestor that has one.
        let placed = |tree: &Tree, id: NodeId| {
            std::iter::successors(Some(id), |&id| tree.parent(id))
                .find(|&id| tree.place(id) != Place::None)
                .unwrap_or(id)
        };
        let sources = tree.find_all::<AudioSource>(tree.root());
        self.voices.retain(|id, (_, voice)| {
            let keep = sources.contains(id);
            if !keep {
                voice.stop();
            }
            keep
        });
        for id in sources {
            let Some(source) = tree.get::<AudioSource>(id) else {
                continue;
            };
            let (near, pan) = if source.spatial {
                heard(tree, placed(tree, id), self.reach_2d, self.reach_3d)
            } else {
                (1.0, 0.0)
            };
            let volume = source.volume as f32 * near;
            let starts = source.starts();
            if !source.is_playing() {
                if let Some((_, voice)) = self.voices.remove(&id) {
                    voice.stop();
                }
                continue;
            }
            match self.voices.get(&id) {
                Some((started, voice)) if *started == starts => {
                    if voice.is_playing() {
                        voice.set_volume(volume);
                        voice.set_pan(pan);
                        voice.set_pitch(source.pitch as f32);
                    } else {
                        // It has ended.
                        self.voices.remove(&id);
                        if let Some(source) = tree.get_mut::<AudioSource>(id) {
                            source.stop();
                        }
                    }
                }
                _ => {
                    let options = PlayOptions {
                        volume,
                        pitch: source.pitch as f32,
                        looping: source.looped,
                        pan,
                    };
                    let found = sound(&source.sound);
                    if let Some((_, old)) = self.voices.remove(&id) {
                        old.stop();
                    }
                    if let Some(found) = found {
                        self.voices
                            .insert(id, (starts, found.play_with(audio, options)));
                    }
                }
            }
        }
    }

    /// The voice of a node, while it sounds.
    pub fn voice(&self, id: NodeId) -> Option<&Voice> {
        self.voices.get(&id).map(|(_, voice)| voice)
    }
}
