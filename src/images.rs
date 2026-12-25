//! Re-encodes one image. Anything unusual is left exactly as it is.

use std::collections::HashSet;
use std::io::Cursor;

use image::codecs::jpeg::JpegDecoder;
use image::imageops::{FilterType, resize};
use image::{GrayImage, ImageDecoder, RgbImage};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use crate::engine::{Level, MAX_STREAM, deflate, deflate_at, inflate, name};
use crate::placement::Size;

const MAX_PIXELS: u64 = 300_000_000;
/// Scaling down by less than this costs sharpness and saves little.
const MIN_SCALING: f64 = 0.8;
/// Re-encoding always loses a little quality, so it has to pay off.
const MAX_SHARE: f64 = 0.9;
/// Losslessly packed images below this many bits per pixel are drawings or screenshots.
/// JPEG would blur them for no gain.
const GRAPHIC_BITS_PER_PIXEL: f64 = 1.5;

enum Pixels {
    Gray(GrayImage),
    Rgb(RgbImage),
}

pub fn shrink(doc: &Document, stream: &Stream, size: Option<&Size>, is_soft_mask: bool, level: Level) -> Option<Stream> {
    let dict = &stream.dict;
    if name(dict, b"Subtype") != Some(b"Image") || dict.has(b"F") || dict.has(b"Matte") {
        return None;
    }
    if dict.get_deref(b"ImageMask", doc).and_then(|m| m.as_bool()).unwrap_or(false) {
        return None;
    }
    // A colour key hides exact colours, and a matte ties the pixels to the mask's.
    if matches!(dict.get_deref(b"Mask", doc), Ok(Object::Array(_))) {
        return None;
    }
    if let Ok(mask) = dict.get_deref(b"SMask", doc)
        && mask.as_stream().map_or(true, |m| m.dict.has(b"Matte"))
    {
        return None;
    }
    let width = side(doc, dict, b"Width")?;
    let height = side(doc, dict, b"Height")?;
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return None;
    }
    if dict.get_deref(b"BitsPerComponent", doc).and_then(|b| b.as_i64()).unwrap_or(8) != 8 {
        return None;
    }
    let channels = channels(doc, dict.get_deref(b"ColorSpace", doc).ok()?)?;

    let filters = stream.filters().ok().unwrap_or_default();
    let is_jpeg = matches!(filters.last(), Some(&b"DCTDecode" | &b"DCT"));
    let pixels = if is_jpeg {
        decode_jpeg(&jpeg_data(doc, stream, &filters)?, width, height, channels)?
    } else {
        let mut data = unpack(doc, stream, &filters)?;
        let expected = width as usize * height as usize * channels;
        if data.len() < expected {
            return None;
        }
        data.truncate(expected);
        if !is_soft_mask {
            let packed = deflate_at(&data, flate2::Compression::fast())?.len().min(stream.content.len());
            if (packed * 8) as f64 / f64::from(width) / f64::from(height) < GRAPHIC_BITS_PER_PIXEL {
                return None;
            }
        }
        match channels {
            1 => Pixels::Gray(GrayImage::from_raw(width, height, data)?),
            _ => Pixels::Rgb(RgbImage::from_raw(width, height, data)?),
        }
    };

    let (pixels, width, height) = match scaled(width, height, size, level) {
        Some((w, h)) => {
            let smaller = match pixels {
                Pixels::Gray(i) => Pixels::Gray(resize(&i, w, h, FilterType::CatmullRom)),
                Pixels::Rgb(i) => Pixels::Rgb(resize(&i, w, h, FilterType::CatmullRom)),
            };
            (smaller, w, h)
        }
        None if is_soft_mask => return None,
        None => (pixels, width, height),
    };

    // Masks often have sharp edges, where JPEG leaves visible halos.
    let (data, filter) = match (&pixels, is_soft_mask && !is_jpeg) {
        (Pixels::Gray(i), true) => (deflate(i)?, "FlateDecode"),
        _ => (encode_jpeg(&pixels, width, height, level)?, "DCTDecode"),
    };
    if data.len() as f64 > stream.content.len() as f64 * MAX_SHARE {
        return None;
    }
    let mut new = Stream::new(dict.clone(), vec![]);
    new.dict.remove(b"DecodeParms");
    new.dict.remove(b"DL");
    new.dict.set("Filter", filter);
    new.dict.set("Width", i64::from(width));
    new.dict.set("Height", i64::from(height));
    new.dict.set("BitsPerComponent", 8);
    new.set_content(data);
    Some(new)
}

/// Images that hold the transparency of other images.
pub fn soft_masks(doc: &Document) -> HashSet<ObjectId> {
    let streams = doc.objects.values().filter_map(|o| o.as_stream().ok());
    streams.filter_map(|s| s.dict.get(b"SMask").ok()?.as_reference().ok()).collect()
}

fn side(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<u32> {
    let value = dict.get_deref(key, doc).ok()?.as_i64().ok()?;
    // JPEG can't hold more than 65535 either.
    (1..=65_535).contains(&value).then_some(value as u32)
}

/// Gray is 1 and RGB is 3. Print colours (CMYK), palettes and mixed inks aren't handled.
fn channels(doc: &Document, space: &Object) -> Option<usize> {
    match space {
        Object::Name(n) if n == b"DeviceGray" || n == b"CalGray" => Some(1),
        Object::Name(n) if n == b"DeviceRGB" || n == b"CalRGB" => Some(3),
        Object::Array(parts) => match parts.first()?.as_name().ok()? {
            b"CalGray" | b"DeviceGray" => Some(1),
            b"CalRGB" | b"DeviceRGB" => Some(3),
            // One ink: a single channel, just like gray.
            b"Separation" => Some(1),
            b"DeviceN" if doc.dereference(parts.get(1)?).ok()?.1.as_array().ok()?.len() == 1 => Some(1),
            b"ICCBased" => {
                let (_, profile) = doc.dereference(parts.get(1)?).ok()?;
                match profile.as_stream().ok()?.dict.get_deref(b"N", doc).ok()?.as_i64().ok()? {
                    1 => Some(1),
                    3 => Some(3),
                    _ => None,
                }
            }
            _ => None,
        },
        _ => None,
    }
}

/// Undoes lossless filters, or gives up if the data is damaged.
fn unpack(doc: &Document, stream: &Stream, filters: &[&[u8]]) -> Option<Vec<u8>> {
    if filters.is_empty() {
        return Some(stream.content.clone());
    }
    if filters[0] == b"FlateDecode" {
        inflate(&stream.content)?; // lopdf would hand back the readable part as if it were whole.
    }
    // lopdf applies one set of parameters to every filter, and doesn't follow references in it.
    let mut plain = Stream::new(Dictionary::new(), stream.content.clone());
    plain.dict.set("Filter", filters.iter().map(|f| Object::Name(f.to_vec())).collect::<Vec<_>>());
    let parms = match stream.dict.get_deref(b"DecodeParms", doc) {
        Ok(Object::Array(all)) => all.iter().take(filters.len()).map(|p| resolve(doc, p)).collect::<Option<Vec<_>>>()?,
        Ok(one @ Object::Dictionary(_)) if filters.len() == 1 => vec![resolve(doc, one)?],
        Ok(Object::Null) | Err(_) => vec![],
        _ => return None,
    };
    plain.dict.set("DecodeParms", parms);
    plain.decompressed_content_with_limit(MAX_STREAM).ok()
}

fn resolve(doc: &Document, parms: &Object) -> Option<Object> {
    match doc.dereference(parms).ok()?.1 {
        Object::Null => Some(Object::Null),
        Object::Dictionary(d) => {
            let mut out = Dictionary::new();
            for (key, value) in d.iter() {
                out.set(key.clone(), doc.dereference(value).ok()?.1.clone());
            }
            Some(Object::Dictionary(out))
        }
        _ => None,
    }
}

fn jpeg_data(doc: &Document, stream: &Stream, filters: &[&[u8]]) -> Option<Vec<u8>> {
    let (_, before) = filters.split_last()?;
    // An explicit colour transform overrides what the JPEG says about itself.
    let overrides = |o: &Object| match doc.dereference(o) {
        Ok((_, Object::Dictionary(d))) => d.has(b"ColorTransform"),
        _ => false,
    };
    match stream.dict.get_deref(b"DecodeParms", doc) {
        Ok(Object::Array(all)) if all.iter().any(overrides) => return None,
        Ok(one) if overrides(one) => return None,
        _ => {}
    }
    unpack(doc, stream, before)
}

fn decode_jpeg(data: &[u8], width: u32, height: u32, channels: usize) -> Option<Pixels> {
    let header = JpegHeader::read(data)?;
    if (header.width, header.height, header.components.len()) != (width, height, channels) || header.bits != 8 {
        return None;
    }
    // Programs disagree on the colours of these.
    if header.components == *b"RGB" {
        return None;
    }
    // Without its end marker the picture was cut short.
    if !data[data.len().saturating_sub(1024)..].windows(2).any(|w| w == [0xFF, 0xD9]) {
        return None;
    }
    let decoder = JpegDecoder::new(Cursor::new(data)).ok()?;
    let mut buffer = vec![0; decoder.total_bytes() as usize];
    if buffer.len() != width as usize * height as usize * channels {
        return None;
    }
    decoder.read_image(&mut buffer).ok()?;
    match channels {
        1 => Some(Pixels::Gray(GrayImage::from_raw(width, height, buffer)?)),
        _ => Some(Pixels::Rgb(RgbImage::from_raw(width, height, buffer)?)),
    }
}

struct JpegHeader {
    width: u32,
    height: u32,
    bits: u8,
    components: Vec<u8>,
}

impl JpegHeader {
    fn read(data: &[u8]) -> Option<Self> {
        if !data.starts_with(&[0xFF, 0xD8]) {
            return None;
        }
        let mut at = 2;
        loop {
            while *data.get(at)? != 0xFF {
                at += 1;
            }
            while *data.get(at)? == 0xFF {
                at += 1;
            }
            let marker = data[at];
            at += 1;
            if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD8) {
                continue;
            }
            let length = usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
            let segment = data.get(at + 2..at + length)?;
            match marker {
                // Baseline, extended and progressive frames.
                0xC0..=0xC2 => {
                    let count = usize::from(*segment.get(5)?);
                    return Some(Self {
                        bits: segment[0],
                        height: u32::from(u16::from_be_bytes([segment[1], segment[2]])),
                        width: u32::from(u16::from_be_bytes([segment[3], segment[4]])),
                        components: segment.get(6..6 + count * 3)?.chunks(3).map(|c| c[0]).collect(),
                    });
                }
                0xD9 | 0xDA => return None,
                _ => at += length,
            }
        }
    }
}

/// The size to bring an image down to, if it has clearly more pixels than the page can show.
fn scaled(width: u32, height: u32, size: Option<&Size>, level: Level) -> Option<(u32, u32)> {
    let (shown_w, shown_h) = *size?;
    if shown_w <= 0.0 || shown_h <= 0.0 {
        return None;
    }
    let pixels = |points: f64| points / 72.0 * level.dpi();
    let scale = (pixels(shown_w) / f64::from(width)).max(pixels(shown_h) / f64::from(height));
    let side = |s: u32| ((f64::from(s) * scale).round() as u32).max(1);
    (scale < MIN_SCALING).then(|| (side(width), side(height)))
}

fn encode_jpeg(pixels: &Pixels, width: u32, height: u32, level: Level) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, level.jpeg_quality());
    encoder.set_optimized_huffman_tables(true);
    encoder.set_sampling_factor(match level {
        Level::Best => SamplingFactor::R_4_4_4,
        _ => SamplingFactor::R_4_2_0,
    });
    let (data, color) = match pixels {
        Pixels::Gray(i) => (i.as_raw(), ColorType::Luma),
        Pixels::Rgb(i) => (i.as_raw(), ColorType::Rgb),
    };
    encoder.encode(data, width as u16, height as u16, color).ok()?;
    Some(out)
}
