use anyhow::{ensure, Result};
use std::io::{BufRead, BufReader, Read};

pub(super) struct Image {
    pub(super) size: (u32, u32),
    pub(super) opaque_rgb: bool,
}

// Check the downloaded bytes without allocating from chunk lengths or decoding
// pixels. Xcode and the screenshot workflow handle the actual image decode.
// https://www.w3.org/TR/png-3/#5Chunk-layout
pub(super) fn inspect(input: impl Read) -> Result<Image> {
    let mut input = BufReader::new(input);
    let mut header = [0; 33];
    input.read_exact(&mut header)?;
    ensure!(
        &header[..16] == b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"
            && crc32fast::hash(&header[12..29]).to_be_bytes() == header[29..],
        "Invalid PNG header"
    );
    let width = u32::from_be_bytes(header[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(header[20..24].try_into().unwrap());
    let valid_depth = match header[25] {
        0 => matches!(header[24], 1 | 2 | 4 | 8 | 16),
        3 => matches!(header[24], 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(header[24], 8 | 16),
        _ => false,
    };
    ensure!(
        width > 0 && height > 0 && valid_depth && header[26..28] == [0, 0] && header[28] <= 1,
        "Invalid PNG image parameters"
    );
    let mut opaque_rgb = header[25] == 2;
    let mut has_data = false;
    loop {
        let mut chunk = [0; 8];
        input.read_exact(&mut chunk)?;
        let size = u32::from_be_bytes(chunk[..4].try_into().unwrap());
        let kind = &chunk[4..];
        ensure!(size <= 0x7fff_ffff && kind != b"IHDR", "Invalid PNG chunk");
        let mut crc = crc32fast::Hasher::new();
        crc.update(kind);
        let mut remaining = size as usize;
        while remaining != 0 {
            let buffer = input.fill_buf()?;
            ensure!(!buffer.is_empty(), "Truncated PNG chunk");
            let count = buffer.len().min(remaining);
            crc.update(&buffer[..count]);
            input.consume(count);
            remaining -= count;
        }
        let mut checksum = [0; 4];
        input.read_exact(&mut checksum)?;
        ensure!(
            crc.finalize().to_be_bytes() == checksum,
            "Corrupt PNG chunk"
        );
        match kind {
            b"IDAT" => has_data |= size != 0,
            b"tRNS" => opaque_rgb = false,
            b"IEND" => {
                ensure!(
                    size == 0 && has_data && input.fill_buf()?.is_empty(),
                    "Invalid end of PNG"
                );
                return Ok(Image {
                    size: (width, height),
                    opaque_rgb,
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICON: &[u8] = include_bytes!("../../templates/demo/AppIcon.png");

    #[test]
    fn truecolor_with_transparent_pixels_is_not_an_opaque_icon() {
        let mut png = ICON[..33].to_vec();
        let data = b"tRNS\0\0\0\0\0\0";
        png.extend_from_slice(&6u32.to_be_bytes());
        png.extend_from_slice(data);
        png.extend_from_slice(&crc32fast::hash(data).to_be_bytes());
        png.extend_from_slice(&ICON[33..]);
        let image = inspect(png.as_slice()).unwrap();
        assert_eq!(image.size, (1024, 1024));
        assert!(!image.opaque_rgb);
    }

    #[test]
    fn intact_dimensions_and_end_marker_are_insufficient() {
        let mut png = ICON.to_vec();
        png[100] ^= 1;
        assert!(inspect(png.as_slice()).is_err());
        let mut missing = ICON[..33].to_vec();
        missing.extend_from_slice(&ICON[ICON.len() - 12..]);
        assert!(inspect(missing.as_slice()).is_err());
        missing[33..37].copy_from_slice(&0x7fff_ffffu32.to_be_bytes());
        assert!(inspect(missing.as_slice()).is_err());
        let mut extra = ICON.to_vec();
        extra.push(0);
        assert!(inspect(extra.as_slice()).is_err());
    }
}
