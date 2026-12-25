use std::collections::HashMap;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use lopdf::xref::XrefEntry;
use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId, SaveOptions, Stream};
use rayon::prelude::*;

use crate::{images, placement};

/// No single stream may unpack to more than this, so a hostile file can't exhaust memory.
pub(crate) const MAX_STREAM: usize = 1 << 30;

/// A result has to save at least this share of the file to be worth keeping.
const MIN_SAVING: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Best,
    Balanced,
    Smallest,
}

impl Level {
    /// Images are brought down to this many pixels per inch of page.
    pub(crate) fn dpi(self) -> f64 {
        match self {
            Level::Best => 225.0,
            Level::Balanced => 150.0,
            Level::Smallest => 100.0,
        }
    }

    pub(crate) fn jpeg_quality(self) -> u8 {
        match self {
            Level::Best => 85,
            Level::Balanced => 72,
            Level::Smallest => 50,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    NotPdf,
    Protected,
    Signed,
    /// The file can't be read reliably enough to rewrite it.
    Damaged(String),
    /// Nothing worthwhile to save: keep the original.
    AlreadySmall,
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::NotPdf => write!(f, "this isn't a PDF file"),
            Error::Protected => write!(f, "it's protected with a password or permissions"),
            Error::Signed => write!(f, "it's digitally signed, and shrinking would break the signature"),
            Error::Damaged(why) => write!(f, "the file is damaged ({why})"),
            Error::AlreadySmall => write!(f, "this level can't make it smaller"),
            Error::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl std::error::Error for Error {}

/// Lets the caller follow and stop the work.
#[derive(Default)]
pub struct Control<'a> {
    pub cancel: Option<&'a AtomicBool>,
    /// Called with the share done, from 0 to 1, from any thread.
    pub progress: Option<&'a (dyn Fn(f32) + Sync)>,
}

impl Control<'_> {
    fn check(&self) -> Result<(), Error> {
        match self.cancel {
            Some(flag) if flag.load(Ordering::Relaxed) => Err(Error::Cancelled),
            _ => Ok(()),
        }
    }

    fn report(&self, share: f32) {
        if let Some(progress) = self.progress {
            progress(share);
        }
    }
}

#[derive(Debug)]
pub struct Squeezed {
    pub data: Vec<u8>,
    pub pages: usize,
    pub images: usize,
    pub images_changed: usize,
    /// The file's index was broken and had to be rebuilt, so the result deserves a look.
    pub repaired: bool,
}

/// Shrinks one PDF. The result is only returned after it was read back and its pages checked.
pub fn squeeze(input: &[u8], level: Level, control: &Control) -> Result<Squeezed, Error> {
    // The libraries should never panic, but a strange file must not take the whole app down.
    catch_unwind(AssertUnwindSafe(|| squeeze_inner(input, level, control)))
        .unwrap_or_else(|_| Err(Error::Damaged("it has unexpected contents".into())))
}

fn squeeze_inner(input: &[u8], level: Level, control: &Control) -> Result<Squeezed, Error> {
    // Readers accept a little junk before the header.
    if !input[..input.len().min(1024)].windows(5).any(|w| w == b"%PDF-") {
        return Err(Error::NotPdf);
    }
    let mut doc = load(input)?;
    if doc.is_encrypted() || doc.was_encrypted() {
        return Err(Error::Protected);
    }
    if doc.objects.values().any(is_signature) {
        return Err(Error::Signed);
    }
    if doc.objects.values().any(|o| has_unlisted_parts(&doc, input, o)) {
        return Err(Error::Damaged("its index is incomplete".into()));
    }
    let before = page_fingerprints(&doc)?;
    control.check()?;

    let sizes = placement::displayed_sizes(&doc);
    let masks = images::soft_masks(&doc);
    drop_private_data(&mut doc, level);

    let ids: Vec<ObjectId> =
        doc.objects.iter().filter(|(_, o)| matches!(o, Object::Stream(_))).map(|(id, _)| *id).collect();
    let image_count = ids.iter().filter(|id| is_image(&doc.objects[id])).count();
    let done = AtomicUsize::new(0);
    // Big scans take hundreds of MB each while open, so don't use every core.
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).min(8);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .map_err(|e| Error::Damaged(e.to_string()))?;
    let changes: Vec<(ObjectId, Stream, bool)> = pool.install(|| {
        ids.par_iter()
            .filter_map(|id| {
                control.check().ok()?;
                let Object::Stream(stream) = &doc.objects[id] else { return None };
                let picture = images::shrink(&doc, stream, sizes.get(id), masks.contains(id), level);
                let lossy = picture.is_some();
                let new = picture.or_else(|| recompress(stream));
                control.report(done.fetch_add(1, Ordering::Relaxed) as f32 / ids.len() as f32 * 0.9);
                new.map(|s| (*id, s, lossy))
            })
            .collect()
    });
    control.check()?;
    let images_changed = changes.iter().filter(|c| c.2).count();
    for (id, stream, _) in changes {
        doc.objects.insert(id, Object::Stream(stream));
    }
    merge_duplicates(&mut doc);
    doc.prune_objects();

    let repaired = doc.xref_recovery.is_some();
    let data = save(&mut doc)?;
    control.check()?;
    if data.len() as f64 > input.len() as f64 * (1.0 - MIN_SAVING) {
        return Err(Error::AlreadySmall);
    }

    let after = load(&data).and_then(|d| page_fingerprints(&d));
    if after.as_ref() != Ok(&before) {
        return Err(Error::Damaged("its pages couldn't be copied faithfully".into()));
    }
    control.report(1.0);
    Ok(Squeezed { data, pages: before.len(), images: image_count, images_changed, repaired })
}

fn load(data: &[u8]) -> Result<Document, Error> {
    let options = LoadOptions { max_decompressed_size: Some(MAX_STREAM), ..Default::default() };
    Document::load_mem_with_options(data, options).map_err(|e| match e {
        lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_) | lopdf::Error::UnsupportedSecurityHandler(_) => {
            Error::Protected
        }
        e => Error::Damaged(e.to_string()),
    })
}

/// What each page draws, to prove that rewriting changed no text or layout.
fn page_fingerprints(doc: &Document) -> Result<Vec<u64>, Error> {
    let pages: Vec<ObjectId> = doc.page_iter().collect();
    if pages.is_empty() {
        return Err(Error::Damaged("no pages were found".into()));
    }
    let declared = doc
        .catalog()
        .and_then(|c| c.get_deref(b"Pages", doc))
        .and_then(|p| p.as_dict())
        .and_then(|p| p.get_deref(b"Count", doc))
        .and_then(|c| c.as_i64());
    if let Ok(count) = declared
        && count > pages.len() as i64
    {
        return Err(Error::Damaged(format!("only {} of its {count} pages can be read", pages.len())));
    }
    // A page can be listed without being there, for example when a download was cut short.
    let present = pages.iter().filter(|id| page_is_present(doc, **id)).count();
    if present < pages.len() {
        return Err(Error::Damaged(format!("only {present} of its {} pages can be read", pages.len())));
    }
    // Otherwise pictures, fonts or text would quietly vanish from the copy.
    if doc.objects.values().any(|o| has_missing_parts(doc, o) || lost_its_data(doc, o)) {
        return Err(Error::Damaged("parts of it can't be read".into()));
    }
    Ok(pages
        .iter()
        .map(|id| {
            let mut hasher = DefaultHasher::new();
            doc.get_page_content(*id).hash(&mut hasher);
            hasher.finish()
        })
        .collect())
}

fn page_is_present(doc: &Document, id: ObjectId) -> bool {
    doc.get_dictionary(id).is_ok()
        && doc.get_page_contents(id).iter().all(|c| matches!(doc.get_object(*c), Ok(Object::Stream(_))))
}

/// Pointing at something that never existed is allowed. Pointing at something that is listed in
/// the file's index but couldn't be read isn't, and a rebuilt index can't tell the two apart.
fn has_missing_parts(doc: &Document, object: &Object) -> bool {
    match object {
        Object::Reference(id) => {
            let listed = matches!(
                doc.reference_table.entries.get(&id.0),
                Some(XrefEntry::Normal { .. } | XrefEntry::Compressed { .. })
            );
            !doc.has_object(*id) && (listed || doc.xref_recovery.is_some())
        }
        Object::Array(items) => items.iter().any(|o| has_missing_parts(doc, o)),
        Object::Dictionary(d) => d.iter().any(|(_, o)| has_missing_parts(doc, o)),
        Object::Stream(s) => s.dict.iter().any(|(_, o)| has_missing_parts(doc, o)),
        _ => false,
    }
}

/// Whether something needed is in the file, but the file's index doesn't mention it.
fn has_unlisted_parts(doc: &Document, input: &[u8], object: &Object) -> bool {
    match object {
        Object::Reference(id) if !doc.has_object(*id) && !doc.reference_table.entries.contains_key(&id.0) => {
            let header = format!("{} {} obj", id.0, id.1).into_bytes();
            let mut found = input.windows(header.len()).enumerate().filter(|(_, w)| *w == header);
            found.any(|(at, _)| at == 0 || !input[at - 1].is_ascii_digit())
        }
        Object::Array(items) => items.iter().any(|o| has_unlisted_parts(doc, input, o)),
        Object::Dictionary(d) => d.iter().any(|(_, o)| has_unlisted_parts(doc, input, o)),
        Object::Stream(s) => s.dict.iter().any(|(_, o)| has_unlisted_parts(doc, input, o)),
        _ => false,
    }
}

fn lost_its_data(doc: &Document, object: &Object) -> bool {
    let Object::Stream(stream) = object else { return false };
    let length = stream.dict.get_deref(b"Length", doc).and_then(|l| l.as_i64());
    stream.content.is_empty() && !matches!(length, Ok(0)) && !stream.dict.has(b"F")
}

fn is_signature(object: &Object) -> bool {
    matches!(object, Object::Dictionary(d) if holds_signature(d))
}

fn holds_signature(dict: &Dictionary) -> bool {
    dict.has(b"ByteRange") || dict.iter().any(|(_, v)| matches!(v, Object::Dictionary(d) if holds_signature(d)))
}

pub(crate) fn is_image(object: &Object) -> bool {
    matches!(object, Object::Stream(s) if name(&s.dict, b"Subtype") == Some(b"Image"))
}

pub(crate) fn name<'a>(dict: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    dict.get(key).ok()?.as_name().ok()
}

/// Removes data that only the program that made the file uses. It never shows on the page.
fn drop_private_data(doc: &mut Document, level: Level) {
    for object in doc.objects.values_mut() {
        let dict = match object {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &mut s.dict,
            _ => continue,
        };
        if dict.has_type(b"Page") {
            dict.remove(b"Thumb");
        }
        if level != Level::Best {
            dict.remove(b"PieceInfo");
        }
    }
}

pub(crate) fn deflate(data: &[u8]) -> Option<Vec<u8>> {
    deflate_at(data, flate2::Compression::best())
}

pub(crate) fn deflate_at(data: &[u8], effort: flate2::Compression) -> Option<Vec<u8>> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), effort);
    encoder.write_all(data).ok()?;
    encoder.finish().ok()
}

/// Unlike lopdf, fails on damaged data instead of returning the part that could be read.
pub(crate) fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(MAX_STREAM as u64 + 1).read_to_end(&mut out).ok()?;
    (out.len() <= MAX_STREAM).then_some(out)
}

/// Packs a stream tighter without changing what it holds.
pub(crate) fn recompress(stream: &Stream) -> Option<Stream> {
    if stream.dict.has(b"F") || stream.dict.has_type(b"Metadata") {
        return None; // Kept in another file, or meant to be readable without unpacking.
    }
    let packed = match stream.filters() {
        Ok(filters) if filters == [b"FlateDecode".as_slice()] => deflate(&inflate(&stream.content)?)?,
        Err(_) if !stream.dict.has(b"Filter") => deflate(&stream.content)?,
        _ => return None,
    };
    if packed.len() + 20 >= stream.content.len() {
        return None;
    }
    let mut new = stream.clone();
    new.dict.set("Filter", "FlateDecode");
    new.set_content(packed);
    Some(new)
}

/// Keeps one copy of streams that are exactly the same, such as a logo stored once per page.
fn merge_duplicates(doc: &mut Document) {
    // Merging masks can make the images that use them equal, so go round again.
    for _ in 0..3 {
        let mut seen: HashMap<u64, Vec<ObjectId>> = HashMap::new();
        let mut same: HashMap<ObjectId, ObjectId> = HashMap::new();
        for (id, object) in &doc.objects {
            let Object::Stream(stream) = object else { continue };
            if name(&stream.dict, b"Subtype") == Some(b"Form") {
                continue; // Form fields may be edited one by one.
            }
            let mut hasher = DefaultHasher::new();
            stream.content.hash(&mut hasher);
            let twins = seen.entry(hasher.finish()).or_default();
            let twin = twins.iter().find(|other| {
                matches!(&doc.objects[other], Object::Stream(o) if o.dict == stream.dict && o.content == stream.content)
            });
            match twin {
                Some(twin) => _ = same.insert(*id, *twin),
                None => twins.push(*id),
            }
        }
        if same.is_empty() {
            return;
        }
        doc.traverse_objects(|object| {
            if let Object::Reference(id) = object
                && let Some(twin) = same.get(id)
            {
                *id = *twin;
            }
        });
        doc.objects.retain(|id, _| !same.contains_key(id));
    }
}

fn save(doc: &mut Document) -> Result<Vec<u8>, Error> {
    // The oldest archive format, PDF/A-1, doesn't allow the compact file layout.
    let compact = !is_pdfa1(doc);
    if compact && doc.version.as_str() < "1.5" {
        doc.version = "1.5".into();
    }
    let options = SaveOptions { use_object_streams: compact, use_xref_streams: compact, ..Default::default() };
    let mut data = Vec::new();
    doc.save_with_options(&mut data, options).map_err(|e| Error::Damaged(e.to_string()))?;
    Ok(data)
}

fn is_pdfa1(doc: &Document) -> bool {
    let metadata = doc.catalog().and_then(|c| c.get_deref(b"Metadata", doc)).and_then(|m| m.as_stream());
    let Ok(xmp) = metadata.and_then(|s| s.get_plain_content_with_limit(1 << 24)) else { return false };
    let xmp = String::from_utf8_lossy(&xmp);
    ["pdfaid:part>1<", "pdfaid:part=\"1\"", "pdfaid:part='1'"].iter().any(|mark| xmp.contains(mark))
}
