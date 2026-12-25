use std::sync::atomic::AtomicBool;

use jpeg_encoder::{ColorType, Encoder};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use pdfsqueeze::{Control, Error, Level, output, squeeze};

const FULL_PAGE: &str = "q 612 0 0 792 0 0 cm /I Do Q";

/// Busy enough that lossless packing doesn't help, like a photo.
fn pixels(width: usize, height: usize, channels: usize) -> Vec<u8> {
    let mut seed = 7u32;
    (0..width * height * channels)
        .map(|i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((i / channels % width * 200 / width) as u32 + (seed >> 27)) as u8
        })
        .collect()
}

fn jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![];
    let data = pixels(width.into(), height.into(), 3);
    Encoder::new(&mut out, 95).encode(&data, width, height, ColorType::Rgb).unwrap();
    out
}

fn image(width: i64, height: i64, space: &str, filter: Option<&str>, data: Vec<u8>) -> Stream {
    let mut dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Image", "Width" => width, "Height" => height,
        "ColorSpace" => space, "BitsPerComponent" => 8,
    };
    if let Some(filter) = filter {
        dict.set("Filter", filter);
    }
    Stream::new(dict, data)
}

/// One page per entry: what it draws, and the image it calls /I.
fn pdf(doc: &mut Document, pages: &[(&str, ObjectId)]) -> Vec<u8> {
    let tree = doc.new_object_id();
    let kids: Vec<Object> = pages
        .iter()
        .map(|(content, image)| {
            let content = doc.add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));
            let page = dictionary! {
                "Type" => "Page", "Parent" => tree, "Contents" => content,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "I" => *image } },
            };
            doc.add_object(page).into()
        })
        .collect();
    let count = kids.len() as i64;
    doc.set_object(tree, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count });
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    doc.trailer.set("Root", catalog);
    let mut out = vec![];
    doc.save_to(&mut out).unwrap();
    out
}

fn photo_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.4");
    let id = doc.add_object(image(1700, 2200, "DeviceRGB", Some("DCTDecode"), jpeg(1700, 2200)));
    pdf(&mut doc, &[(FULL_PAGE, id)])
}

fn run(data: &[u8], level: Level) -> Result<pdfsqueeze::Squeezed, Error> {
    squeeze(data, level, &Control::default())
}

fn images(data: &[u8]) -> Vec<Stream> {
    let doc = Document::load_mem(data).unwrap();
    let streams = doc.objects.values().filter_map(|o| o.as_stream().ok());
    streams.filter(|s| s.dict.get(b"Subtype").and_then(|t| t.as_name()).ok() == Some(b"Image")).cloned().collect()
}

fn width(stream: &Stream) -> i64 {
    stream.dict.get(b"Width").unwrap().as_i64().unwrap()
}

#[test]
fn each_level_is_smaller_than_the_one_before() {
    let input = photo_pdf();
    let sizes = [Level::Best, Level::Balanced, Level::Smallest].map(|l| run(&input, l).unwrap().data.len());
    assert!(input.len() > sizes[0] && sizes[0] > sizes[1] && sizes[1] > sizes[2], "{} {sizes:?}", input.len());
}

#[test]
fn images_match_the_size_they_are_shown_at() {
    let result = run(&photo_pdf(), Level::Balanced).unwrap();
    assert_eq!((result.pages, result.images, result.images_changed), (1, 1, 1));
    assert_eq!(width(&images(&result.data)[0]), 1275); // 8.5 inches at 150 dpi
}

#[test]
fn the_largest_use_of_an_image_decides() {
    let mut doc = Document::with_version("1.4");
    let id = doc.add_object(image(1700, 2200, "DeviceRGB", Some("DCTDecode"), jpeg(1700, 2200)));
    let input = pdf(&mut doc, &[("q 30 0 0 40 0 0 cm /I Do Q", id), (FULL_PAGE, id)]);
    assert_eq!(width(&images(&run(&input, Level::Balanced).unwrap().data)[0]), 1275);
}

#[test]
fn images_of_unknown_size_keep_their_pixels() {
    let mut doc = Document::with_version("1.4");
    let id = doc.add_object(image(1700, 2200, "DeviceRGB", Some("DCTDecode"), jpeg(1700, 2200)));
    let resources = dictionary! { "XObject" => dictionary! { "I" => id } };
    let form = dictionary! { "Type" => "XObject", "Subtype" => "Form", "Resources" => resources };
    let form = doc.add_object(Stream::new(form, b"/I Do".to_vec()));
    // Only reachable the way a stamp on the page would be.
    let input = pdf(&mut doc, &[("q 30 0 0 40 0 0 cm /I Do Q", id)]);
    let mut doc = Document::load_mem(&input).unwrap();
    let page = doc.page_iter().next().unwrap();
    doc.get_dictionary_mut(page).unwrap().set("Annots", vec![dictionary! { "AP" => dictionary! { "N" => form } }.into()]);
    let mut input = vec![];
    doc.save_to(&mut input).unwrap();
    assert_eq!(width(&images(&run(&input, Level::Smallest).unwrap().data)[0]), 1700);
}

#[test]
fn uncompressed_photos_become_jpeg() {
    let mut doc = Document::with_version("1.4");
    let id = doc.add_object(image(800, 1000, "DeviceGray", None, pixels(800, 1000, 1)));
    let input = pdf(&mut doc, &[(FULL_PAGE, id)]);
    let result = run(&input, Level::Balanced).unwrap();
    assert_eq!(images(&result.data)[0].filters().unwrap(), [b"DCTDecode"]);
}

#[test]
fn drawings_stay_exact() {
    let drawing: Vec<u8> = (0..1000 * 1000 * 3).map(|i| if i / 30_000 % 2 == 0 { 255 } else { 20 }).collect();
    let mut doc = Document::with_version("1.4");
    let id = doc.add_object(image(1000, 1000, "DeviceRGB", None, drawing.clone()));
    let input = pdf(&mut doc, &[(FULL_PAGE, id)]);
    let result = run(&input, Level::Smallest).unwrap();
    assert_eq!(images(&result.data)[0].get_plain_content().unwrap(), drawing);
}

#[test]
fn print_colours_and_colour_keys_are_left_alone() {
    let mut keyed = image(1700, 2200, "DeviceRGB", Some("DCTDecode"), jpeg(1700, 2200));
    keyed.dict.set("Mask", vec![0.into(), 9.into(), 0.into(), 9.into(), 0.into(), 9.into()]);
    let cmyk = image(1700, 2200, "DeviceCMYK", Some("DCTDecode"), jpeg(1700, 2200));
    for original in [keyed, cmyk] {
        let mut doc = Document::with_version("1.4");
        let id = doc.add_object(original);
        assert_eq!(run(&pdf(&mut doc, &[(FULL_PAGE, id)]), Level::Smallest).unwrap_err(), Error::AlreadySmall);
    }
}

#[test]
fn repeated_images_are_stored_once() {
    let mut doc = Document::with_version("1.4");
    let data = jpeg(300, 300);
    let ids: Vec<_> =
        (0..5).map(|_| doc.add_object(image(300, 300, "DeviceRGB", Some("DCTDecode"), data.clone()))).collect();
    let pages: Vec<_> = ids.iter().map(|id| ("q 144 0 0 144 0 0 cm /I Do Q", *id)).collect();
    let result = run(&pdf(&mut doc, &pages), Level::Best).unwrap();
    assert_eq!((result.pages, images(&result.data).len()), (5, 1));
}

#[test]
fn signed_files_are_refused() {
    let mut doc = Document::load_mem(&photo_pdf()).unwrap();
    doc.add_object(dictionary! { "Type" => "Sig", "ByteRange" => vec![0.into(), 1.into()] });
    let mut input = vec![];
    doc.save_to(&mut input).unwrap();
    assert_eq!(run(&input, Level::Balanced).unwrap_err(), Error::Signed);
}

#[test]
fn other_and_cut_off_files_are_refused() {
    assert_eq!(run(b"", Level::Balanced).unwrap_err(), Error::NotPdf);
    assert_eq!(run(b"just some text", Level::Balanced).unwrap_err(), Error::NotPdf);
    let input = photo_pdf();
    for share in 1..10 {
        let cut = run(&input[..input.len() * share / 10], Level::Balanced);
        assert!(matches!(cut, Err(Error::Damaged(_))), "{share}: {cut:?}");
    }
}

/// lopdf counts pages that are listed but missing, which once gave an empty PDF.
#[test]
fn missing_pages_are_noticed() {
    let mut doc = Document::load_mem(&photo_pdf()).unwrap();
    let page = doc.page_iter().next().unwrap();
    doc.objects.remove(&page);
    let mut input = vec![];
    doc.save_to(&mut input).unwrap();
    assert!(matches!(run(&input, Level::Balanced), Err(Error::Damaged(_))));
}

/// Overwrites part of a file, keeping every position the same.
fn corrupt(data: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let at = data.windows(from.len()).position(|w| w == from).expect("the text to corrupt is there");
    [&data[..at], to, &data[at + to.len()..]].concat()
}

#[test]
fn unreadable_parts_are_noticed() {
    let input = photo_pdf();
    let image_gone = corrupt(&input, b"1 0 obj\n<<", b"1 0 obj\n)(");
    assert!(matches!(run(&image_gone, Level::Balanced), Err(Error::Damaged(_))));
    let text_gone = corrupt(&input, b"/Length 28", b"/Lexgth 28");
    assert!(matches!(run(&text_gone, Level::Balanced), Err(Error::Damaged(_))));
}

#[test]
fn a_second_run_finds_nothing_to_do() {
    let once = run(&photo_pdf(), Level::Balanced).unwrap();
    assert_eq!(run(&once.data, Level::Balanced).unwrap_err(), Error::AlreadySmall);
}

#[test]
fn can_be_cancelled() {
    let cancel = AtomicBool::new(true);
    let control = Control { cancel: Some(&cancel), progress: None };
    assert_eq!(squeeze(&photo_pdf(), Level::Balanced, &control).unwrap_err(), Error::Cancelled);
}

#[test]
fn saving_never_replaces_a_file() {
    let folder = std::env::temp_dir().join(format!("pdfsqueeze-test-{}", std::process::id()));
    let original = folder.join("report.pdf");
    let first = output::save(&original, &folder, b"one").unwrap();
    let second = output::save(&original, &folder, b"two").unwrap();
    assert_eq!(first.file_name().unwrap(), "report-small.pdf");
    assert_eq!(second.file_name().unwrap(), "report-small (2).pdf");
    assert_eq!(std::fs::read(&first).unwrap(), b"one");
    std::fs::remove_dir_all(&folder).unwrap();
}
