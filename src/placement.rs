//! Works out how large each image is shown, which decides how many pixels it needs.

use std::collections::{HashMap, HashSet};

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use rayon::prelude::*;

use crate::engine::{MAX_STREAM, inflate, is_image, name};

/// Largest width and height in points (1/72 inch).
pub type Size = (f64, f64);

type Matrix = [f64; 6];

const MAX_DEPTH: usize = 12;
const MAX_FORMS_PER_PAGE: usize = 5_000;

#[derive(Default)]
struct Walk {
    sizes: HashMap<ObjectId, Size>,
    forms: HashSet<ObjectId>,
    form_count: usize,
}

/// Images whose size can't be told for sure are left out, so nobody scales them down.
pub fn displayed_sizes(doc: &Document) -> HashMap<ObjectId, Size> {
    let pages: Vec<ObjectId> = doc.page_iter().collect();
    let walks: Option<Vec<Walk>> = pages.par_iter().map(|page| walk_page(doc, *page)).collect();
    // One unreadable page could show any image larger than the pages that were read.
    let Some(walks) = walks else { return HashMap::new() };

    let mut sizes = HashMap::new();
    let mut read = HashSet::new();
    for walk in walks {
        for (id, size) in walk.sizes {
            grow(&mut sizes, id, size);
        }
        read.extend(walk.forms);
    }
    // Patterns, stamps, form fields and the like also show images, at sizes not worked out here.
    for (id, object) in &doc.objects {
        let dict = match object {
            Object::Stream(s) if !read.contains(id) => &s.dict,
            Object::Dictionary(d) if name(d, b"Subtype") == Some(b"Type3") => d,
            _ => continue,
        };
        for id in dict.get_deref(b"Resources", doc).and_then(|r| r.as_dict()).map(|r| xobjects(doc, r)).unwrap_or_default()
        {
            sizes.remove(&id);
        }
    }
    // A mask is stretched over its image.
    let masks: Vec<(ObjectId, Option<Size>)> = doc
        .objects
        .iter()
        .filter(|(_, o)| is_image(o))
        .filter_map(|(id, o)| {
            let mask = o.as_stream().ok()?.dict.get(b"SMask").ok()?.as_reference().ok()?;
            Some((mask, sizes.get(id).copied()))
        })
        .collect();
    let unknown: Vec<ObjectId> = masks.iter().filter(|m| m.1.is_none()).map(|m| m.0).collect();
    for (id, size) in masks {
        if let Some(size) = size {
            grow(&mut sizes, id, size);
        }
    }
    for id in unknown {
        sizes.remove(&id);
    }
    sizes
}

fn grow(sizes: &mut HashMap<ObjectId, Size>, id: ObjectId, size: Size) {
    let known = sizes.entry(id).or_default();
    *known = (known.0.max(size.0), known.1.max(size.1));
}

fn xobjects(doc: &Document, resources: &Dictionary) -> Vec<ObjectId> {
    resources
        .get_deref(b"XObject", doc)
        .and_then(|x| x.as_dict())
        .map(|x| x.iter().filter_map(|(_, v)| v.as_reference().ok()).collect())
        .unwrap_or_default()
}

fn walk_page(doc: &Document, page: ObjectId) -> Option<Walk> {
    let dict = doc.get_dictionary(page).ok()?;
    let unit = dict.get_deref(b"UserUnit", doc).and_then(|u| u.as_float_f64()).unwrap_or(1.0);
    let mut walk = Walk::default();
    // lopdf passes over content it can't read, which may be what draws an image large.
    for id in doc.get_page_contents(page) {
        readable(doc.get_object(id).ok()?.as_stream().ok()?)?;
    }
    let content = doc.get_page_content(page);
    let empty = Dictionary::new();
    let resources = inherited_resources(doc, dict).unwrap_or(&empty);
    walk_content(doc, &content, resources, [unit, 0.0, 0.0, unit, 0.0, 0.0], 0, &mut walk)?;
    Some(walk)
}

fn readable(stream: &Stream) -> Option<()> {
    match stream.filters() {
        Ok(filters) if filters.first() == Some(&b"FlateDecode".as_slice()) => inflate(&stream.content).map(|_| ()),
        Ok(_) => stream.get_plain_content_with_limit(MAX_STREAM).ok().map(|_| ()),
        Err(_) => Some(()),
    }
}

fn inherited_resources<'a>(doc: &'a Document, page: &'a Dictionary) -> Option<&'a Dictionary> {
    let mut node = page;
    for _ in 0..64 {
        if let Ok(resources) = node.get_deref(b"Resources", doc) {
            return resources.as_dict().ok();
        }
        node = node.get_deref(b"Parent", doc).ok()?.as_dict().ok()?;
    }
    None
}

fn walk_content(
    doc: &Document,
    content: &[u8],
    resources: &Dictionary,
    start: Matrix,
    depth: usize,
    walk: &mut Walk,
) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    let content = Content::decode(content).ok()?;
    let named = resources.get_deref(b"XObject", doc).and_then(|x| x.as_dict()).ok();
    let mut matrix = start;
    let mut saved = vec![];
    for op in &content.operations {
        match op.operator.as_str() {
            "q" => saved.push(matrix),
            "Q" => matrix = saved.pop().unwrap_or(matrix),
            "cm" => matrix = multiply(numbers(&op.operands)?, matrix),
            "Do" => {
                let Some(id) = op
                    .operands
                    .first()
                    .and_then(|n| n.as_name().ok())
                    .and_then(|n| named?.get(n).ok()?.as_reference().ok())
                else {
                    continue;
                };
                let Ok(stream) = doc.get_object(id).and_then(|o| o.as_stream()) else { continue };
                match name(&stream.dict, b"Subtype") {
                    Some(b"Image") => {
                        let [a, b, c, d, ..] = matrix;
                        grow(&mut walk.sizes, id, (a.hypot(b), c.hypot(d)));
                    }
                    Some(b"Form") => {
                        walk.form_count += 1;
                        if walk.form_count > MAX_FORMS_PER_PAGE {
                            return None;
                        }
                        walk.forms.insert(id);
                        let own = match stream.dict.get_deref(b"Matrix", doc) {
                            Ok(m) => numbers(m.as_array().ok()?)?,
                            Err(_) => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                        };
                        let inner =
                            stream.dict.get_deref(b"Resources", doc).and_then(|r| r.as_dict()).unwrap_or(resources);
                        readable(stream)?;
                        let content = stream.get_plain_content_with_limit(MAX_STREAM).ok()?;
                        walk_content(doc, &content, inner, multiply(own, matrix), depth + 1, walk)?;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Some(())
}

fn numbers(operands: &[Object]) -> Option<Matrix> {
    let values: Vec<f64> = operands.iter().map(|o| o.as_float_f64().ok()).collect::<Option<_>>()?;
    values.try_into().ok()
}

fn multiply(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}
