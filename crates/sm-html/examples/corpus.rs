// Renders a corpus and lists mails that differ from the approved images:
// cargo run --release -p sm-html --example corpus -- <corpus> [--accept]
// <corpus>/mails/*.html in, <corpus>/blitz/*.png approved, <corpus>/blitz-new/*.png drawn now.
use std::path::Path;

use image::{ImageBuffer, Rgba, RgbaImage};

const WIDTH: f32 = 680.;
// Above antialiasing noise.
const TOLERANCE: u8 = 24;

fn draw(html: &str) -> RgbaImage {
    let page =
        sm_html::render(html, &sm_html::Options { width: WIDTH, scale: 1., dark: false, remote: false, zoom: 1. });
    let rgba: Vec<u8> = page.tiles.into_iter().flat_map(|tile| tile.rgba).collect();
    ImageBuffer::from_raw(page.width, page.height, rgba).expect("the tiles fill the page")
}

// Changed-pixel share; the shorter image is padded white.
fn changed(old: &RgbaImage, new: &RgbaImage) -> f64 {
    let (width, height) = (old.width().max(new.width()), old.height().max(new.height()));
    let white = Rgba([255, 255, 255, 255]);
    let pixel =
        |image: &RgbaImage, x, y| if x < image.width() && y < image.height() { *image.get_pixel(x, y) } else { white };
    let differing = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|&(x, y)| pixel(old, x, y).0.iter().zip(pixel(new, x, y).0).any(|(a, b)| a.abs_diff(b) > TOLERANCE))
        .count();
    differing as f64 / (u64::from(width) * u64::from(height)).max(1) as f64
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(corpus) = args.get(1).map(Path::new) else { return eprintln!("corpus <folder> [--accept]") };
    let accept = args.iter().any(|arg| arg == "--accept");
    let (approved, drawn) = (corpus.join("blitz"), corpus.join("blitz-new"));
    std::fs::create_dir_all(&drawn).expect("the output folder can be made");
    let mut mails: Vec<_> =
        std::fs::read_dir(corpus.join("mails")).expect("a mails folder").flatten().map(|e| e.path()).collect();
    mails.retain(|mail| mail.extension().is_some_and(|extension| extension == "html"));
    mails.sort();
    let (mut same, mut different) = (0, 0);
    for mail in &mails {
        let name = format!("{}.png", mail.file_stem().unwrap_or_default().to_string_lossy());
        let image = draw(&std::fs::read_to_string(mail).unwrap_or_default());
        image.save(drawn.join(&name)).expect("the image is written");
        match image::open(approved.join(&name)).map(|old| changed(&old.into_rgba8(), &image)) {
            Ok(0.0) => same += 1,
            Ok(share) => {
                different += 1;
                println!("changed {:>6.2}%  {name}", share * 100.);
            }
            Err(_) => {
                different += 1;
                println!("new              {name}");
            }
        }
    }
    println!("{same} the same, {different} changed or new");
    if accept {
        let _ = std::fs::remove_dir_all(&approved);
        std::fs::rename(&drawn, &approved).expect("the drawn images become the approved ones");
        println!("approved");
    }
}
