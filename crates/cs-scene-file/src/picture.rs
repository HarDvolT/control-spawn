//! Says whether bytes are a PNG or a JPEG and how large it is, without decoding it.

use crate::{Error, MAX_SIDE, shown};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
}

impl Format {
    /// By the ending of the name. The bytes must agree.
    pub(crate) fn of_name(path: &str) -> Option<Format> {
        let (_, ending) = path.rsplit_once('.')?;
        match ending.to_ascii_lowercase().as_str() {
            "png" => Some(Format::Png),
            "jpg" | "jpeg" => Some(Format::Jpeg),
            _ => None,
        }
    }
}

/// A picture as it was in the case, still packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

impl Picture {
    /// An `led_map` has a light's number in each pixel, so every decoder must get the very same values out of it.
    pub(crate) fn check(path: &str, bytes: Vec<u8>, led_map: bool) -> Result<Picture, Error> {
        let wrong = |why| Error::Picture { name: shown(path), why };
        let format = Format::of_name(path).ok_or_else(|| Error::OtherFile(shown(path)))?;
        let found = match format {
            Format::Png => png(&bytes),
            Format::Jpeg => jpeg(&bytes).map(|size| (size, false)),
        };
        let ((width, height), exact) = found.ok_or_else(|| wrong("it is damaged, or not what its name says"))?;
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(wrong("a side is empty or longer than 4096"));
        }
        if led_map && !exact {
            return Err(wrong(
                "an LED map must be an 8-bit grey or RGB PNG without transparency, animation or colour correction",
            ));
        }
        Ok(Picture { format, width, height, bytes })
    }
}

/// Every chunk must be whole, with one header first and the end mark last. Also says whether the pixel values are safe
/// from a decoder: it may scale other bit depths, look up a palette, multiply by the transparency or correct colours.
fn png(bytes: &[u8]) -> Option<((u32, u32), bool)> {
    let mut rest = bytes.strip_prefix(PNG)?;
    let mut size = None;
    let mut data = false;
    let mut exact = false;
    loop {
        let (length, after) = rest.split_first_chunk::<4>()?;
        let (kind, after) = after.split_first_chunk::<4>()?;
        let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
        let (body, after) = after.split_at_checked(length)?;
        // The chunk's checksum is left to the decoder.
        rest = after.split_first_chunk::<4>()?.1;
        match (kind, size) {
            (b"IHDR", None) if length == 13 => {
                let (width, body) = body.split_first_chunk::<4>()?;
                let (height, body) = body.split_first_chunk::<4>()?;
                // Bit depth, then colour type: 0 is grey, 2 is RGB.
                exact = matches!(body, [8, 0 | 2, ..]);
                size = Some((u32::from_be_bytes(*width), u32::from_be_bytes(*height)));
            }
            (b"IHDR", _) | (_, None) => return None,
            (b"IDAT", _) => data = true,
            (b"IEND", _) => return size.filter(|_| data && rest.is_empty()).map(|size| (size, exact)),
            (b"tRNS" | b"acTL" | b"gAMA" | b"cHRM" | b"iCCP" | b"cICP", _) => exact = false,
            _ => {}
        }
    }
}

/// Walks the parts up to the first picture data. There must be exactly one size before it.
fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.ends_with(&[0xFF, 0xD9]) {
        return None;
    }
    let mut rest = bytes.strip_prefix(&[0xFF, 0xD8])?;
    let mut size = None;
    loop {
        rest = rest.strip_prefix(&[0xFF])?;
        while let Some(more) = rest.strip_prefix(&[0xFF]) {
            rest = more;
        }
        let (&marker, after) = rest.split_first()?;
        // Marks that can't stand before the data, and the kind of JPEG that has several sizes.
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD9 | 0xDE) {
            return None;
        }
        let length = usize::from(u16::from_be_bytes(*after.first_chunk::<2>()?));
        let body = after.get(2..length)?;
        rest = after.get(length..)?;
        match marker {
            0xDA => return size,
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                if size.is_some() {
                    return None;
                }
                let [_, h1, h2, w1, w2] = *body.first_chunk::<5>()?;
                size = Some((u32::from(u16::from_be_bytes([w1, w2])), u32::from(u16::from_be_bytes([h1, h2]))));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{jpeg as a_jpeg, png as a_png};
    use proptest::prelude::*;

    fn check(path: &str, bytes: &[u8]) -> Result<(u32, u32), Error> {
        Picture::check(path, bytes.to_vec(), false).map(|p| (p.width, p.height))
    }

    #[test]
    fn sizes_are_read_and_limited() {
        assert_eq!(check("a.PNG", &a_png(4096, 7)), Ok((4096, 7)));
        assert_eq!(check("a.jpeg", &a_jpeg(9, 4096)), Ok((9, 4096)));
        for (w, h) in [(0, 1), (1, 0), (4097, 1), (1, 4097), (u32::MAX, u32::MAX)] {
            assert!(check("a.png", &a_png(w, h)).is_err(), "{w}x{h}");
        }
        assert!(check("a.jpg", &a_jpeg(4097, 1)).is_err());
        assert!(check("a.jpg", &a_jpeg(0, 1)).is_err());
    }

    #[test]
    fn a_cut_or_false_picture_is_refused() {
        for (path, good) in [("a.png", a_png(2, 2)), ("a.jpg", a_jpeg(2, 2))] {
            for len in 0..good.len() {
                assert!(check(path, &good[..len]).is_err(), "{path} {len}");
            }
        }
        assert!(check("a.png", &a_jpeg(1, 1)).is_err());
        assert!(check("a.jpg", &a_png(1, 1)).is_err());
        assert!(check("a.png", b"GIF89a").is_err());
        assert!(check("a.png", &[&a_png(1, 1)[..], b"x"].concat()).is_err());
    }

    proptest! {
        #[test]
        fn any_bytes_are_survived(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
            let _ = check("a.png", &bytes);
            let _ = check("a.png", &[PNG, &bytes].concat());
            let _ = check("a.jpg", &[&[0xFF, 0xD8][..], &bytes, &[0xFF, 0xD9]].concat());
        }
    }
}
