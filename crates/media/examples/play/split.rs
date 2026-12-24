//! Splits test clips into access units. Trusts its input, so it is not for network data.

pub struct AccessUnit {
    pub data: Vec<u8>,
    pub keyframe: bool,
}

/// Splits raw HEVC (Annex B).
pub fn hevc(stream: &[u8]) -> Vec<AccessUnit> {
    let mut units: Vec<AccessUnit> = Vec::new();
    let mut start = 0;
    let mut has_picture = false;
    let mut keyframe = false;
    for nal in start_codes(stream) {
        let Some(&[header, _, slice, ..]) = stream.get(nal + 3..) else {
            break;
        };
        let kind = (header >> 1) & 0x3f;
        let is_slice = kind < 32;
        // A new unit starts at a picture's first slice, or at the headers in front of it.
        let first_slice = is_slice && slice & 0x80 != 0;
        let leading_header = matches!(kind, 32..=35 | 39);
        if has_picture && (first_slice || leading_header) {
            // A 4-byte start code belongs to the unit it begins.
            let end = if stream[nal - 1] == 0 { nal - 1 } else { nal };
            units.push(AccessUnit {
                data: stream[start..end].to_vec(),
                keyframe,
            });
            start = end;
            has_picture = false;
            keyframe = false;
        }
        has_picture |= is_slice;
        keyframe |= (16..=21).contains(&kind);
    }
    if has_picture {
        units.push(AccessUnit {
            data: stream[start..].to_vec(),
            keyframe,
        });
    }
    units
}

/// Offsets of every `00 00 01`.
fn start_codes(stream: &[u8]) -> impl Iterator<Item = usize> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        while let Some(window) = stream.get(at..at + 3) {
            at += 1;
            if window == [0, 0, 1] {
                return Some(at - 1);
            }
        }
        None
    })
}

/// Splits AV1 in an IVF container, which stores one temporal unit per entry.
pub fn ivf(file: &[u8]) -> Vec<AccessUnit> {
    let mut units = Vec::new();
    let mut rest = file.get(32..).unwrap_or_default();
    while let Some((header, body)) = rest.split_at_checked(12) {
        let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let Some((data, next)) = body.split_at_checked(len) else {
            break;
        };
        units.push(AccessUnit {
            data: data.to_vec(),
            keyframe: has_sequence_header(data),
        });
        rest = next;
    }
    units
}

/// Encoders repeat the sequence header at every keyframe.
fn has_sequence_header(mut unit: &[u8]) -> bool {
    while let Some((&header, mut rest)) = unit.split_first() {
        if (header >> 3) & 0xf == 1 {
            return true;
        }
        if header & 4 != 0 {
            rest = rest.get(1..).unwrap_or_default();
        }
        if header & 2 == 0 {
            return false; // No size field: this is the last unit.
        }
        let mut size = 0usize;
        for shift in (0..56).step_by(7) {
            let Some((&byte, next)) = rest.split_first() else {
                return false;
            };
            rest = next;
            size |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
        }
        unit = rest.get(size..).unwrap_or_default();
    }
    false
}
