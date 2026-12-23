//! The text of OBJ and MTL files.
//!
//! Only what a [`crate::Mesh`] uses is read; other statements are passed over. Files made by many
//! programs must load, so the reader is forgiving: a byte order mark, comments after the numbers, lines
//! that go on with `\` and material lines that cannot be understood are all accepted. What would give a
//! wrong shape (a bad number, a face that uses a vertex that does not exist) is an error.

use std::collections::HashMap;
use std::io::BufRead;

use glam::{Vec2, Vec3};

/// Most corners of a face whose notches are looked for. A longer one is split as if it had none: the
/// work grows with the square of the corners.
const NOTCH_LIMIT: usize = 512;

/// Most triangles of a model. A file needs only a few bytes for each, while the mesh and the pictures
/// drawn from it need over a thousand: without a limit a file of 100 MB could take all the memory.
const TRIANGLE_LIMIT: usize = 2_000_000;

/// One corner of a face: indices into the lists of the [`Geometry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Corner {
    pub(crate) position: usize,
    pub(crate) uv: Option<usize>,
    pub(crate) normal: Option<usize>,
}

/// What an OBJ file holds. Every index of every corner is inside its list.
#[derive(Debug, Default)]
pub(crate) struct Geometry {
    /// In double precision, so that a model drawn far from the origin can be moved there before it is
    /// rounded.
    pub(crate) positions: Vec<[f64; 3]>,
    /// Empty, or one color per position (`None` where the file gives none).
    pub(crate) colors: Vec<Option<Vec3>>,
    pub(crate) uvs: Vec<Vec2>,
    pub(crate) normals: Vec<Vec3>,
    /// Three per triangle.
    pub(crate) corners: Vec<Corner>,
    /// Where each run of triangles with one material starts, and the name of the material.
    pub(crate) runs: Vec<(usize, Option<String>)>,
    /// The material files the model names, as written.
    pub(crate) libraries: Vec<String>,
}

/// What a material of an MTL file says.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Definition {
    pub(crate) color: Option<Vec3>,
    pub(crate) emissive: Option<Vec3>,
    /// The diffuse texture: a file name, possibly with options before it.
    pub(crate) texture: Option<String>,
}

/// `true` for the statements whose value is a name, in which `#` and `\` may stand for themselves.
fn takes_a_name(keyword: &str) -> bool {
    matches!(
        keyword,
        "o" | "g" | "usemtl" | "newmtl" | "mtllib" | "bump" | "disp" | "decal" | "refl"
    ) || keyword.starts_with("map_")
}

/// Calls `each` with the number, the keyword and the rest of every statement.
fn statements(
    mut reader: impl BufRead,
    mut each: impl FnMut(usize, &str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let mut bytes = Vec::new();
    // Never starts with a space, so that a long one is not searched again and again.
    let mut statement = String::new();
    // Whether a `\` joins the next line, known from the first line that has something in it.
    let mut joins = None;
    let mut number = 0;
    loop {
        bytes.clear();
        let read = reader
            .read_until(b'\n', &mut bytes)
            .map_err(|e| e.to_string())?;
        number += 1;
        let text = String::from_utf8_lossy(&bytes);
        let mut line = text.trim_end();
        if number == 1 {
            line = line.trim_start_matches('\u{feff}');
        }
        if statement.is_empty() {
            line = line.trim_start();
        }
        statement.push_str(line);
        if read > 0 && statement.ends_with('\\') {
            let joined = joins.unwrap_or_else(|| {
                let keyword = statement.split_whitespace().next().unwrap_or("");
                let joined = !keyword.starts_with('#') && !takes_a_name(keyword);
                // The word is whole once something follows it.
                if keyword.len() < statement.len() {
                    joins = Some(joined);
                }
                joined
            });
            if joined {
                statement.pop();
                if !statement.is_empty() {
                    statement.push(' ');
                }
                continue;
            }
        }
        let keyword = statement.split_whitespace().next().unwrap_or("");
        if !keyword.is_empty() && !keyword.starts_with('#') {
            let mut rest = statement[keyword.len()..].trim();
            if !takes_a_name(keyword) {
                rest = rest.split('#').next().unwrap_or("").trim_end();
            }
            each(number, keyword, rest)?;
        }
        statement.clear();
        joins = None;
        if read == 0 {
            return Ok(());
        }
    }
}

/// The numbers at the start of `text`, or `None` if one of the words is not a number.
fn numbers(text: &str) -> Option<Vec<f64>> {
    text.split_whitespace().map(|w| w.parse().ok()).collect()
}

/// The first three numbers of `text`.
fn three(text: &str) -> Option<Vec3> {
    let mut words = text.split_whitespace().map(|w| w.parse::<f32>().ok());
    Some(Vec3::new(words.next()??, words.next()??, words.next()??))
}

/// An index as written in a face: from 1, or negative to count back from the last one so far. `None`
/// if it cannot name anything.
fn index(text: &str, so_far: usize) -> Option<usize> {
    let written: i64 = text.parse().ok()?;
    let index = match written {
        0 => return None,
        1.. => written - 1,
        _ => written.checked_add(i64::try_from(so_far).ok()?)?,
    };
    usize::try_from(index).ok()
}

impl Geometry {
    /// Reads the text of an OBJ file. The error says what is wrong and on which line.
    pub(crate) fn read(reader: impl BufRead) -> Result<Self, String> {
        Self::read_up_to(reader, TRIANGLE_LIMIT)
    }

    /// The same, for a model of at most `limit` triangles.
    fn read_up_to(reader: impl BufRead, limit: usize) -> Result<Self, String> {
        let mut out = Self::default();
        let mut material: Option<String> = None;
        // Set by `usemtl`: only then are names compared, not for every face.
        let mut named = false;
        // The corners of the face being read, kept from one face to the next.
        let mut face = Vec::new();
        // First triangle and corners of the faces with more than three.
        let mut long_faces = Vec::new();
        statements(reader, |number, keyword, rest| {
            let fail = |what: &str| Err(format!("line {number}: {what}"));
            let too_many = || fail(&format!("more than {limit} triangles"));
            match keyword {
                "v" => {
                    let Some(values) = numbers(rest).filter(|v| v.len() >= 3) else {
                        return fail("a vertex needs three numbers");
                    };
                    let mut position = [values[0], values[1], values[2]];
                    // A fourth number divides the others; six give a color after the position.
                    if values.len() == 4 {
                        if values[3] == 0.0 {
                            return fail("a vertex is divided by zero");
                        }
                        position = position.map(|c| c / values[3]);
                    }
                    if position.iter().any(|c| !c.is_finite()) {
                        return fail("a vertex is not a number");
                    }
                    if values.len() >= 6 {
                        out.colors.resize(out.positions.len(), None);
                        let color = Vec3::new(values[3] as f32, values[4] as f32, values[5] as f32);
                        out.colors.push(Some(color));
                    }
                    out.positions.push(position);
                }
                "vt" => {
                    let Some(values) = numbers(rest).filter(|v| !v.is_empty()) else {
                        return fail("texture coordinates must be numbers");
                    };
                    let v = values.get(1).copied().unwrap_or(0.0);
                    out.uvs.push(Vec2::new(values[0] as f32, v as f32));
                }
                "vn" => {
                    let Some(normal) = three(rest) else {
                        return fail("a normal needs three numbers");
                    };
                    out.normals.push(normal);
                }
                "f" => {
                    face.clear();
                    for word in rest.split_whitespace() {
                        let mut parts = word.split('/');
                        let mut next = |so_far: usize| match parts.next() {
                            // Some programs write 0 for "none" after the vertex.
                            None | Some("" | "0") => Ok(None),
                            Some(text) => index(text, so_far).map(Some).ok_or(()),
                        };
                        let corner = (
                            next(out.positions.len()),
                            next(out.uvs.len()),
                            next(out.normals.len()),
                        );
                        let (Ok(Some(position)), Ok(uv), Ok(normal)) = corner else {
                            return fail("a face has a vertex number that names nothing");
                        };
                        // Stopped here already: one line may hold millions of corners.
                        if face.len() >= limit.saturating_add(2) {
                            return too_many();
                        }
                        face.push(Corner {
                            position,
                            uv,
                            normal,
                        });
                    }
                    if face.len() < 3 {
                        return Ok(());
                    }
                    if face.len() - 2 > limit - out.corners.len() / 3 {
                        return too_many();
                    }
                    let changed = std::mem::take(&mut named);
                    if out
                        .runs
                        .last()
                        .is_none_or(|run| changed && run.1 != material)
                    {
                        out.runs.push((out.corners.len() / 3, material.clone()));
                    }
                    if (4..=NOTCH_LIMIT).contains(&face.len()) {
                        long_faces.push((out.corners.len() / 3, face.len()));
                    }
                    for i in 1..face.len() - 1 {
                        out.corners.extend([face[0], face[i], face[i + 1]]);
                    }
                }
                "usemtl" => {
                    material = (!rest.is_empty()).then(|| rest.to_string());
                    named = true;
                }
                "mtllib" => out.libraries.push(rest.to_string()),
                _ => {}
            }
            Ok(())
        })?;
        out.check()?;
        for (first, count) in long_faces {
            out.cut_around_notches(first, count);
        }
        Ok(out)
    }

    /// Faces may name what comes later in the file, so the indices are checked at the end. A file with
    /// no texture coordinates or no normals at all may still number them: those numbers are dropped.
    fn check(&mut self) -> Result<(), String> {
        if !self.colors.is_empty() {
            self.colors.resize(self.positions.len(), None);
        }
        for corner in &mut self.corners {
            if corner.position >= self.positions.len() {
                return Err("a face uses a vertex that does not exist".to_string());
            }
            for (index, count, what) in [
                (&mut corner.uv, self.uvs.len(), "texture coordinate"),
                (&mut corner.normal, self.normals.len(), "normal"),
            ] {
                if count == 0 {
                    *index = None;
                } else if index.is_some_and(|i| i >= count) {
                    return Err(format!("a face uses a {what} that does not exist"));
                }
            }
        }
        Ok(())
    }

    /// A face of `count` corners was split in a fan from its first corner, starting at triangle
    /// `first`. That fills the notches of a face that is not convex: such a face is split again.
    fn cut_around_notches(&mut self, first: usize, count: usize) {
        let fan = &self.corners[first * 3..(first + count - 2) * 3];
        let mut face = vec![fan[0], fan[1]];
        face.extend(fan.chunks_exact(3).map(|t| t[2]));
        let points: Vec<[f64; 3]> = face.iter().map(|c| self.positions[c.position]).collect();
        if let Some(triangles) = ears(&flatten(&points)) {
            let corners = triangles.iter().flatten().map(|&i| face[i]);
            for (slot, corner) in self.corners[first * 3..].iter_mut().zip(corners) {
                *slot = corner;
            }
        }
    }
}

/// The corners of a face on its own plane, going counter-clockwise. In double precision, counted from
/// the first corner, so that a face far from the origin keeps its shape.
fn flatten(points: &[[f64; 3]]) -> Vec<[f64; 2]> {
    let from_first: Vec<[f64; 3]> = points
        .iter()
        .map(|p| [0, 1, 2].map(|k| p[k] - points[0][k]))
        .collect();
    // Newell's method: each part is twice the area of the shadow of the face along one axis.
    let mut normal = [0.0; 3];
    for (i, a) in from_first.iter().enumerate() {
        let b = &from_first[(i + 1) % from_first.len()];
        for (k, part) in normal.iter_mut().enumerate() {
            let (u, v) = ((k + 1) % 3, (k + 2) % 3);
            *part += a[u] * b[v] - a[v] * b[u];
        }
    }
    let size = normal.map(f64::abs);
    let axis = if size[0] >= size[1] && size[0] >= size[2] {
        0
    } else if size[1] >= size[2] {
        1
    } else {
        2
    };
    let mirror = if normal[axis] < 0.0 { -1.0 } else { 1.0 };
    from_first
        .iter()
        .map(|p| [p[(axis + 1) % 3] * mirror, p[(axis + 2) % 3]])
        .collect()
}

/// The triangles of a counter-clockwise polygon that is not convex, cut off one corner at a time, or
/// `None` if it is convex. There are always two triangles fewer than corners.
fn ears(points: &[[f64; 2]]) -> Option<Vec<[usize; 3]>> {
    // Positive where the way from `a` over `b` to `c` turns left.
    let turn = |a: usize, b: usize, c: usize| {
        let (a, b, c) = (points[a], points[b], points[c]);
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let count = points.len();
    if (0..count).all(|i| turn(i, (i + 1) % count, (i + 2) % count) >= 0.0) {
        return None;
    }
    let mut left: Vec<usize> = (0..count).collect();
    let mut triangles = Vec::with_capacity(count - 2);
    let (mut at, mut failed) = (0, 0);
    // With no ear left (the outline crosses itself or is a line) the rest is split in a fan.
    while left.len() > 3 && failed < left.len() {
        let n = left.len();
        at %= n;
        let (a, b, c) = (left[(at + n - 1) % n], left[at], left[(at + 1) % n]);
        let repeated = points[b] == points[a] || points[b] == points[c];
        let ear = repeated
            || (turn(a, b, c) > 0.0
                && left.iter().all(|&p| {
                    [a, b, c].iter().any(|&i| points[i] == points[p])
                        || turn(a, b, p) < 0.0
                        || turn(b, c, p) < 0.0
                        || turn(c, a, p) < 0.0
                }));
        if ear {
            triangles.push([a, b, c]);
            left.remove(at);
            failed = 0;
        } else {
            at += 1;
            failed += 1;
        }
    }
    triangles.extend((1..left.len() - 1).map(|i| [left[0], left[i], left[i + 1]]));
    Some(triangles)
}

/// One number for a gray, or three; `None` for anything else (such as a spectral curve).
fn color(text: &str) -> Option<Vec3> {
    match numbers(text)?[..] {
        [gray] => Some(Vec3::splat(gray as f32)),
        [r, g, b, ..] => Some(Vec3::new(r as f32, g as f32, b as f32)),
        _ => None,
    }
}

/// Reads the text of an MTL file into `materials`; a later definition of a name replaces the earlier
/// one. Lines that cannot be understood are left out.
pub(crate) fn read_materials(
    reader: impl BufRead,
    materials: &mut HashMap<String, Definition>,
) -> Result<(), String> {
    // The material being described goes into the map when the next one starts: looking it up there
    // for every line would take longer the longer its name is.
    let mut current: Option<(String, Definition)> = None;
    let result = statements(reader, |_, keyword, rest| {
        if keyword == "newmtl" {
            materials.extend(current.take());
            current = (!rest.is_empty()).then(|| (rest.to_string(), Definition::default()));
            return Ok(());
        }
        let Some((_, material)) = &mut current else {
            return Ok(());
        };
        match keyword {
            "Kd" => material.color = color(rest).or(material.color),
            "Ke" => material.emissive = color(rest).or(material.emissive),
            "map_Kd" if !rest.is_empty() => material.texture = Some(rest.to_string()),
            _ => {}
        }
        Ok(())
    });
    // Also what was read before a file that turns out to be too long.
    materials.extend(current);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_triangles_of_all_faces_count_towards_the_limit() {
        let read = |faces: &str| {
            let obj = format!("v 0 0 0\nv 1 0 0\nv 0 1 0\n{faces}");
            Geometry::read_up_to(obj.as_bytes(), 4).map(|g| g.corners.len() / 3)
        };
        for faces in [
            "f 1 2 3\nf 1 2 3\nf 1 2 3\nf 1 2 3\n",
            "f 1 2 3 1 2 3\n",
            "f 1 2 3 1\nf 1 2 3 1\nf 1 2\n",
        ] {
            assert_eq!(read(faces), Ok(4), "{faces:?}");
        }
        for (faces, line) in [
            ("f 1 2 3\nf 1 2 3\nf 1 2 3\nf 1 2 3\nf 1 2 3\n", 8),
            ("f 1 2 3 1 2 3 1\n", 4),
            ("f 1 2 3 1\nf 1 2 3 1 2\n", 5),
        ] {
            let wanted = format!("line {line}: more than 4 triangles");
            assert_eq!(read(faces), Err(wanted), "{faces:?}");
        }
    }
}
