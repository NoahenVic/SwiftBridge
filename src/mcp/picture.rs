//! A picture of the simulator's screen, as it is handed to an agent.

use std::path::Path;

/// The largest picture file that is sent as it is. Anything larger is left
/// on disk and the agent is told where.
pub const LARGEST: u64 = 1536 * 1024;

pub struct Picture {
    /// The media type: `image/jpeg` or `image/png`.
    pub kind: String,
    pub data: Vec<u8>,
}

impl Picture {
    /// Reads a picture from a file, when it is one and small enough to send.
    pub fn read(path: &Path) -> Option<Picture> {
        let kind = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "png" => "image/png",
            _ => return None,
        };
        if std::fs::metadata(path).ok()?.len() > LARGEST {
            return None;
        }
        let picture = Picture {
            kind: kind.to_string(),
            data: std::fs::read(path).ok()?,
        };
        picture.size().map(|_| picture)
    }

    /// Width and height in pixels, when the data is a JPEG or a PNG.
    pub fn size(&self) -> Option<(u32, u32)> {
        png_size(&self.data).or_else(|| jpeg_size(&self.data))
    }
}

fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if !data.starts_with(SIGNATURE) || data.get(12..16)? != b"IHDR" {
        return None;
    }
    let number = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    Some((number(16)?, number(20)?))
}

/// Walks the JPEG's segments up to the one that describes the frame.
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    loop {
        // Every segment starts with FF, which may be repeated as padding.
        if *data.get(at)? != 0xFF {
            return None;
        }
        let marker = *data.get(at + 1)?;
        match marker {
            0xFF => at += 1,
            // Markers that stand alone, without a length.
            0x01 | 0xD0..=0xD8 => at += 2,
            // The end of the picture, or the start of its data: no frame.
            0xD9 | 0xDA => return None,
            // Start of frame, in any of its encodings.
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let field = |at: usize| {
                    Some(u32::from(u16::from_be_bytes(
                        data.get(at..at + 2)?.try_into().ok()?,
                    )))
                };
                let (height, width) = (field(at + 5)?, field(at + 7)?);
                return (width > 0 && height > 0).then_some((width, height));
            }
            _ => {
                let length = u16::from_be_bytes(data.get(at + 2..at + 4)?.try_into().ok()?);
                if length < 2 {
                    return None;
                }
                at += 2 + usize::from(length);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The start of a JPEG of the given size: enough to read its size from.
    pub(crate) fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut data = vec![0xFF, 0xD8];
        // An application segment, as cameras and macOS write first.
        data.extend([0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F']);
        // A quantisation table, padded with a repeated FF before the marker.
        data.extend([0xFF, 0xFF, 0xDB, 0x00, 0x04, 0x00, 0x01]);
        data.extend([0xFF, 0xC0, 0x00, 0x11, 0x08]);
        data.extend(height.to_be_bytes());
        data.extend(width.to_be_bytes());
        data.extend([0x03; 10]);
        data
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        data.extend(width.to_be_bytes());
        data.extend(height.to_be_bytes());
        data
    }

    fn picture(kind: &str, data: Vec<u8>) -> Picture {
        Picture {
            kind: kind.to_string(),
            data,
        }
    }

    #[test]
    fn a_jpeg_and_a_png_give_their_size() {
        assert_eq!(
            picture("image/jpeg", jpeg(456, 972)).size(),
            Some((456, 972))
        );
        assert_eq!(
            picture("image/png", png(1206, 2622)).size(),
            Some((1206, 2622))
        );
    }

    #[test]
    fn a_progressive_jpeg_gives_its_size_too() {
        let mut data = jpeg(300, 200);
        let frame = data.iter().rposition(|byte| *byte == 0xC0).unwrap();
        data[frame] = 0xC2;
        assert_eq!(picture("image/jpeg", data).size(), Some((300, 200)));
    }

    #[test]
    fn anything_else_has_no_size() {
        assert_eq!(picture("image/jpeg", Vec::new()).size(), None);
        assert_eq!(
            picture("image/jpeg", b"not a picture".to_vec()).size(),
            None
        );
        // Cut off before the frame, or with a segment that runs past the end.
        assert_eq!(
            picture("image/jpeg", jpeg(456, 972)[..20].to_vec()).size(),
            None
        );
        assert_eq!(
            picture("image/jpeg", vec![0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xFF]).size(),
            None
        );
        assert_eq!(picture("image/png", png(1, 1)[..18].to_vec()).size(), None);
    }
}
