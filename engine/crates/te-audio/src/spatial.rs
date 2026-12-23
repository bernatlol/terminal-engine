//! Placing a sound around a listener: simple panning and fading with distance, in 2D or 3D.

/// Who hears. In 2D, keep `z` at 0 and `right` at `[1.0, 0.0, 0.0]`; with a 3D camera, give its
/// position and its right-hand direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    /// Where the listener is.
    pub position: [f32; 3],
    /// Which way is to the right. Its length does not matter.
    pub right: [f32; 3],
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            right: [1.0, 0.0, 0.0],
        }
    }
}

/// How a sound at some place is heard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heard {
    /// Factor for the volume of the voice: 1 next to the listener, 0 at `reach` and beyond.
    pub volume: f32,
    /// Pan of the voice, from -1 to 1.
    pub pan: f32,
}

/// How a sound at `source` reaches `listener`, when it can be heard up to `reach` away.
pub fn hear(listener: &Listener, source: [f32; 3], reach: f32) -> Heard {
    let silent = Heard {
        volume: 0.0,
        pan: 0.0,
    };
    let to: [f32; 3] = std::array::from_fn(|i| source[i] - listener.position[i]);
    let length = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let distance = length(to);
    // Also false for places that are not numbers.
    if !(distance.is_finite() && reach > 0.0 && distance < reach) {
        return silent;
    }
    let along: f32 = (0..3).map(|i| to[i] * listener.right[i]).sum();
    let scale = distance * length(listener.right);
    let pan = if scale > 0.0 && scale.is_finite() {
        (along / scale).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    Heard {
        volume: 1.0 - distance / reach,
        pan,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_fade_with_distance_and_lean_to_their_side() {
        let listener = Listener::default();
        let at = |x, z| hear(&listener, [x, 0.0, z], 10.0);
        assert_eq!((at(0.0, 0.0).volume, at(0.0, 0.0).pan), (1.0, 0.0));
        assert_eq!((at(5.0, 0.0).volume, at(5.0, 0.0).pan), (0.5, 1.0));
        assert_eq!(at(-5.0, 0.0).pan, -1.0);
        assert_eq!(at(0.0, -5.0).pan, 0.0);
        assert_eq!(at(10.0, 0.0).volume, 0.0);
        assert_eq!(at(f32::NAN, 0.0).volume, 0.0);
        assert_eq!(hear(&listener, [1.0, 0.0, 0.0], 0.0).volume, 0.0);
        // Turned around, what was on the right is on the left.
        let back = Listener {
            right: [-2.0, 0.0, 0.0],
            ..listener
        };
        assert_eq!(hear(&back, [5.0, 0.0, 0.0], 10.0).pan, -1.0);
    }
}
