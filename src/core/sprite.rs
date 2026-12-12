pub const MAX_VISUAL_SLOPE: f32 = 1.0;
const HEAD_PITCH_SLOPE: f32 = 0.3249197;

pub fn rotated_offset(index: usize, len: usize, advance: f32, heading: (f32, f32)) -> (f32, f32) {
    let local_x = (index as f32 - (len as f32 - 1.0) * 0.5) * advance;
    (local_x * heading.0, local_x * heading.1)
}

pub fn visual_heading(vx: f32, vy: f32, facing_left: bool) -> (f32, f32) {
    let slope = if vx.abs() < 0.001 && vy.abs() < 0.001 {
        0.0
    } else {
        (vy / vx.abs().max(0.001)).clamp(-MAX_VISUAL_SLOPE, MAX_VISUAL_SLOPE)
    };
    let magnitude = (1.0 + slope * slope).sqrt();
    (
        (if facing_left { -1.0 } else { 1.0 }) / magnitude,
        slope / magnitude,
    )
}

pub fn head_glyph(heading: (f32, f32), facing_left: bool, flat_glyph: char) -> char {
    let pitch = heading.1 / heading.0.abs();
    let filled = matches!(flat_glyph, '▶' | '◀');
    match (
        facing_left,
        pitch < -HEAD_PITCH_SLOPE,
        pitch > HEAD_PITCH_SLOPE,
    ) {
        (false, true, _) => '◥',
        (false, _, true) => '◢',
        (false, _, _) if filled => '▶',
        (false, _, _) => '❯',
        (true, true, _) => '◤',
        (true, _, true) => '◣',
        (true, _, _) if filled => '◀',
        (true, _, _) => '❮',
    }
}

pub fn mirrored_glyph(glyph: char, left: bool) -> char {
    if !left {
        return glyph;
    }
    match glyph {
        '❯' => '❮',
        '❮' => '❯',
        '▶' => '◀',
        '◀' => '▶',
        '◢' => '◣',
        '◣' => '◢',
        '>' => '<',
        '<' => '>',
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '/' => '\\',
        '\\' => '/',
        glyph if (0x2800..=0x28ff).contains(&(glyph as u32)) => {
            let bits = glyph as u32 - 0x2800;
            let mut mirrored = 0;
            for (a, b) in [(0, 3), (1, 4), (2, 5), (6, 7)] {
                mirrored |= ((bits >> a) & 1) << b;
                mirrored |= ((bits >> b) & 1) << a;
            }
            char::from_u32(0x2800 + mirrored).unwrap_or(glyph)
        }
        _ => glyph,
    }
}

pub fn wave_anchor_offset(
    index: usize,
    len: usize,
    advance: f32,
    row: f32,
    phase: f32,
    heading: (f32, f32),
) -> (f32, f32) {
    let (x, y) = rotated_offset(index, len, advance, heading);
    let local_x = (index as f32 - (len as f32 - 1.0) * 0.5) * advance;
    let tail = 1.0 + 1.4 * (1.0 - index as f32 / len.max(1) as f32);
    let wave = (phase * 8.0 - local_x * 0.17).sin() * tail;
    (x - (row + wave) * heading.1, y + (row + wave) * heading.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filled_heads_follow_pitch_and_facing() {
        for (vx, vy, left, expected) in [
            (100.0, 0.0, false, '▶'),
            (100.0, -50.0, false, '◥'),
            (100.0, 50.0, false, '◢'),
            (-100.0, 0.0, true, '◀'),
            (-100.0, -50.0, true, '◤'),
            (-100.0, 50.0, true, '◣'),
        ] {
            assert_eq!(
                head_glyph(visual_heading(vx, vy, left), left, '▶'),
                expected
            );
        }
    }
}
