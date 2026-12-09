//! Reads the overlay's own logo files (`assets/overlay/*.png`): 8-bit RGBA or
//! RGB, not interlaced. Nothing else is asked of it.

/// Straight (not premultiplied) RGBA rows, top first.
pub(crate) struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// `None` for anything but 8-bit RGBA or RGB without interlacing, or a broken file.
pub(crate) fn decode(file: &[u8]) -> Option<Image> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    let mut at = file.strip_prefix(SIGNATURE)?;
    let (mut width, mut height, mut channels) = (0u32, 0u32, 0usize);
    let mut packed = Vec::new();
    while at.len() >= 12 {
        let len = u32::from_be_bytes(at[..4].try_into().ok()?) as usize;
        let kind = &at[4..8];
        let data = at.get(8..8 + len)?;
        match kind {
            b"IHDR" => {
                width = u32::from_be_bytes(data.get(..4)?.try_into().ok()?);
                height = u32::from_be_bytes(data.get(4..8)?.try_into().ok()?);
                let (depth, colour, interlace) = (*data.get(8)?, *data.get(9)?, *data.get(12)?);
                channels = match (depth, colour, interlace) {
                    (8, 6, 0) => 4,
                    (8, 2, 0) => 3,
                    _ => return None,
                };
            }
            b"IDAT" => packed.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        at = at.get(12 + len..)?;
    }
    if width == 0 || height == 0 || channels == 0 {
        return None;
    }
    let stride = width as usize * channels;
    let mut raw = vec![0u8; (stride + 1) * height as usize];
    let (out, rc) = zlib_rs::decompress_slice(&mut raw, &packed, zlib_rs::InflateConfig::default());
    if rc != zlib_rs::ReturnCode::Ok || out.len() != raw.len() {
        return None;
    }
    let mut rows = vec![0u8; stride * height as usize];
    for y in 0..height as usize {
        let filter = raw[y * (stride + 1)];
        let line = &raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
        let (done, rest) = rows.split_at_mut(y * stride);
        let up = if y == 0 { None } else { Some(&done[(y - 1) * stride..]) };
        let cur = &mut rest[..stride];
        for x in 0..stride {
            let a = if x >= channels { cur[x - channels] } else { 0 };
            let b = up.map_or(0, |u| u[x]);
            let c = if x >= channels { up.map_or(0, |u| u[x - channels]) } else { 0 };
            let add = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => paeth(a, b, c),
                _ => return None,
            };
            cur[x] = line[x].wrapping_add(add);
        }
    }
    let rgba = if channels == 4 {
        rows
    } else {
        rows.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect()
    };
    Some(Image { width, height, rgba })
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (ia, ib, ic) = (i16::from(a), i16::from(b), i16::from(c));
    let p = ia + ib - ic;
    let (pa, pb, pc) = ((p - ia).abs(), (p - ib).abs(), (p - ic).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG of our own making (as `crate::capture` writes them), read back.
    fn encode(width: u32, height: u32, rgba: &[u8], filter: u8) -> Vec<u8> {
        let stride = width as usize * 4;
        let mut raw = Vec::new();
        for y in 0..height as usize {
            raw.push(filter);
            let row = &rgba[y * stride..(y + 1) * stride];
            for x in 0..stride {
                let left = if x >= 4 { row[x - 4] } else { 0 };
                raw.push(if filter == 1 { row[x].wrapping_sub(left) } else { row[x] });
            }
        }
        let mut z = vec![0u8; zlib_rs::compress_bound(raw.len())];
        let (z, _) = zlib_rs::compress_slice(&mut z, &raw, zlib_rs::DeflateConfig::new(6));
        let chunk = |out: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            out.extend_from_slice(&[0; 4]); // the CRC is not checked
        };
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn reads_back_what_was_written() {
        let rgba: Vec<u8> = (0..3 * 2 * 4).map(|i| (i * 37 % 256) as u8).collect();
        for filter in [0, 1] {
            let img = decode(&encode(3, 2, &rgba, filter)).expect("decoded");
            assert_eq!((img.width, img.height), (3, 2));
            assert_eq!(img.rgba, rgba, "filter {filter}");
        }
    }

    #[test]
    fn reads_the_shipped_logo() {
        let img = decode(include_bytes!("../../../assets/overlay/miranda-wordmark-on-dark.png")).expect("decoded");
        assert_eq!((img.width, img.height), (449, 96));
        // The cyan m at the left, the white letters after it.
        let px = |x: u32, y: u32| &img.rgba[((y * img.width + x) * 4) as usize..][..4];
        assert!(img.rgba.chunks_exact(4).any(|p| p[3] == 255 && p[2] > 200 && p[0] < 80), "some cyan");
        assert!(img.rgba.chunks_exact(4).any(|p| p[3] == 255 && p[0] > 240 && p[1] > 240), "some white");
        assert_eq!(px(0, 0)[3], 0, "a clear corner");
    }
}
