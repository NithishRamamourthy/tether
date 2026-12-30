//! Pictures as Windows' programs exchange them: a bitmap file without its first 14 bytes.

const FILE_HEADER: usize = 14;

/// Where the pixels begin, if it is a plain picture that is all there. Others will trust the
/// sizes in its header.
pub fn pixels_at(bytes: &[u8]) -> Option<usize> {
    let number = |at: usize| {
        let bytes = bytes.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let half = |at: usize| Some(number(at)? & 0xffff);
    let header = u64::from(number(0)?);
    let width = u64::from(number(4)?);
    let height = u64::from((number(8)? as i32).unsigned_abs());
    let (bits, compression) = (u64::from(half(14)?), number(16)?);
    let colors = u64::from(number(32)?);
    // Only plain ones: BI_RGB and BI_BITFIELDS.
    let known = (40..=124).contains(&header)
        && matches!(bits, 1 | 4 | 8 | 16 | 24 | 32)
        && matches!(compression, 0 | 3)
        && (1..=65_535).contains(&width)
        && (1..=65_535).contains(&height)
        && colors <= 256;
    if !known {
        return None;
    }
    let palette = match (bits, colors) {
        (1..=8, 0) => 4 << bits,
        _ => colors * 4,
    };
    let masks = if compression == 3 && header == 40 {
        12
    } else {
        0
    };
    let start = header + masks + palette;
    let row = (width * bits).div_ceil(32) * 4;
    (start + row * height <= bytes.len() as u64).then_some(start as usize)
}

/// The same picture as a `.bmp` file, which other systems can read.
pub fn to_file(picture: &[u8]) -> Option<Vec<u8>> {
    let start = u32::try_from(FILE_HEADER + pixels_at(picture)?).ok()?;
    let len = u32::try_from(FILE_HEADER + picture.len()).ok()?;
    let mut file = Vec::with_capacity(FILE_HEADER + picture.len());
    file.extend(b"BM");
    file.extend(len.to_le_bytes());
    file.extend([0; 4]);
    file.extend(start.to_le_bytes());
    file.extend(picture);
    Some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_becomes_a_file() {
        let mut picture = Vec::new();
        for number in [40u32, 2, 2, 1 | 24 << 16, 0, 0, 0, 0, 0, 0] {
            picture.extend(number.to_le_bytes());
        }
        picture.extend([7; 16]);
        let file = to_file(&picture).unwrap();
        assert_eq!(file.len(), 70);
        assert_eq!((&file[..2], file[2], file[10]), (&b"BM"[..], 70, 54));
        assert_eq!(file[54..], [7; 16]);
        // A row is missing, or the header.
        assert!(to_file(&picture[..52]).is_none());
        assert!(to_file(&picture[..20]).is_none());
    }
}
