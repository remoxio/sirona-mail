// Account pictures: a site's own icon, or a file, as a small PNG.
use std::io::Cursor;
use std::time::Duration;

use image::imageops::FilterType;
use reqwest::{Client, Url};

const MOST: usize = 2 << 20;
const SIDE: u32 = 64;

// Any picture the decoder knows, fitted into 64 × 64 as PNG.
pub fn icon_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let picture = image::load_from_memory(bytes).ok()?;
    let picture = picture.resize(SIDE, SIDE, FilterType::Lanczos3);
    let mut png = Vec::new();
    picture.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

// The icon in one colour, as an SVG whose opacity is the shape: drawn in any colour, on dark or light.
// A tile (opaque edges) gives what stands out from it; a shape on its own gives its outline,
// with a white or black detail on it cut out (a letter on a disc).
pub fn icon_mark(png: &[u8]) -> Option<String> {
    let picture = image::load_from_memory(png).ok()?.to_rgba8();
    let (width, height) = picture.dimensions();
    let solid = |pixel: &image::Rgba<u8>| pixel[3] > 128;
    let edge: Vec<_> = picture
        .enumerate_pixels()
        .filter(|(x, y, _)| *x == 0 || *y == 0 || *x + 1 == width || *y + 1 == height)
        .map(|(.., pixel)| pixel)
        .collect();
    let tile = edge.iter().filter(|pixel| solid(pixel)).count() * 2 > edge.len();
    let average = |pixels: &mut dyn Iterator<Item = &image::Rgba<u8>>| {
        let (mut sum, mut count) = ([0f32; 3], 0.);
        for pixel in pixels.filter(|pixel| solid(pixel)) {
            (0..3).for_each(|at| sum[at] += pixel[at] as f32);
            count += 1.;
        }
        (count > 0.).then(|| sum.map(|part| part / count))
    };
    let light = |pixel: &[f32]| 0.3 * pixel[0] + 0.59 * pixel[1] + 0.11 * pixel[2];
    let spread = |pixel: &image::Rgba<u8>| {
        let rgb = &pixel.0[..3];
        (rgb.iter().max().unwrap() - rgb.iter().min().unwrap()) as f32
    };
    let grey = |pixel: &image::Rgba<u8>| spread(pixel) < 48.;
    // How much of a pixel shows, 0 to 1, past a margin for shading and gradients.
    let step = |difference: f32, from: f32| ((difference - from) / 48.).clamp(0., 1.);
    let detail = |pixel: &image::Rgba<u8>, fill: f32| match grey(pixel) {
        true => step((light(&pixel.0.map(f32::from)) - fill).abs(), 64.),
        false => 0.,
    };
    // A tile's colour; or, for a shape, the lightness its white or black details are cut out from,
    // or that it is mostly white or grey under a coloured mark (a letter on a white disc).
    let (back, cut, colourful) = if tile {
        (Some(average(&mut edge.iter().copied())?), None, false)
    } else {
        let fill = light(&average(&mut picture.pixels())?);
        let solids = picture.pixels().filter(|pixel| solid(pixel)).count().max(1);
        let share = |test: &dyn Fn(&image::Rgba<u8>) -> bool| {
            picture.pixels().filter(|pixel| solid(pixel) && test(pixel)).count() * 100 / solids
        };
        let details = share(&|pixel| detail(pixel, fill) >= 1.);
        let greys = share(&|pixel| grey(pixel));
        (None, (3..50).contains(&details).then_some(fill), (50..97).contains(&greys))
    };
    let shown = |pixel: &image::Rgba<u8>| match (back, cut) {
        (Some(back), _) => step((0..3).map(|at| (pixel[at] as f32 - back[at]).powi(2)).sum::<f32>().sqrt(), 40.),
        _ if colourful => step(spread(pixel), 32.),
        (_, Some(fill)) => 1. - detail(pixel, fill),
        _ => 1.,
    };
    let coverage = |pixel: &image::Rgba<u8>| pixel[3] as f32 / 255. * shown(pixel);
    // One path per opacity step, each row's runs as rectangles.
    let mut steps = vec![String::new(); 16];
    for y in 0..height {
        let mut x = 0;
        while x < width {
            let step = (coverage(picture.get_pixel(x, y)) * 15.).round() as usize;
            let start = x;
            while x < width && (coverage(picture.get_pixel(x, y)) * 15.).round() as usize == step {
                x += 1;
            }
            if step > 0 {
                steps[step] += &format!("M{start} {y}h{}v1h-{}z", x - start, x - start);
            }
        }
    }
    if steps.iter().all(String::is_empty) {
        return None;
    }
    let paths: String = steps
        .iter()
        .enumerate()
        .filter(|(_, path)| !path.is_empty())
        .map(|(step, path)| format!("<path fill-opacity=\"{:.2}\" d=\"{path}\"/>", step as f32 / 15.))
        .collect();
    Some(format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {height}\">{paths}</svg>"))
}

// A contact's picture as a JPEG of at most 256 × 256, small enough for any address book.
pub fn contact_photo(bytes: &[u8]) -> Option<Vec<u8>> {
    let picture = image::load_from_memory(bytes).ok()?;
    let picture = if picture.width().max(picture.height()) > 256 { picture.thumbnail(256, 256) } else { picture };
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(picture.to_rgb8())
        .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
        .ok()?;
    Some(jpeg)
}

// The icon links a page names, the touch icon and the larger ones first.
fn icon_links(page: &str) -> Vec<(u32, String)> {
    let attribute = |tag: &str, name: &str| {
        let lower = tag.to_ascii_lowercase();
        let at = lower.find(&format!("{name}="))? + name.len() + 1;
        let rest = &tag[at..];
        let (quote, rest) = match rest.chars().next()? {
            quote @ ('"' | '\'') => (quote, &rest[1..]),
            _ => (' ', rest),
        };
        Some(rest.split([quote, '>']).next()?.to_string())
    };
    let lower = page.to_ascii_lowercase();
    let mut links: Vec<(u32, String)> = lower
        .match_indices("<link")
        .map(|(at, _)| &page[at + 5..])
        .filter_map(|tag| {
            let tag = tag.split('>').next()?;
            let rel = attribute(tag, "rel")?.to_ascii_lowercase();
            if !rel.split_whitespace().any(|word| word == "icon" || word == "apple-touch-icon") {
                return None;
            }
            let href = attribute(tag, "href")?;
            if href.ends_with(".svg") || href.starts_with("data:") {
                return None;
            }
            let size = attribute(tag, "sizes").and_then(|sizes| sizes.split('x').next()?.parse().ok());
            let size = size.unwrap_or(if rel.contains("apple-touch-icon") { 180 } else { 16 });
            Some((size, href))
        })
        .collect();
    links.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    links
}

async fn fetch(client: &Client, url: Url) -> Option<(Url, Vec<u8>)> {
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() || response.content_length().is_some_and(|length| length as usize > MOST) {
        return None;
    }
    let url = response.url().clone();
    let bytes = response.bytes().await.ok()?;
    (bytes.len() <= MOST).then(|| (url, bytes.to_vec()))
}

// The site's own icon for `domain`, asking only that site: its page's links, then the usual names.
pub async fn site_icon(domain: &str) -> Option<Vec<u8>> {
    let client = Client::builder().timeout(Duration::from_secs(20)).build().ok()?;
    let home = Url::parse(&format!("https://{domain}/")).ok()?;
    let mut tried = Vec::new();
    if let Some((page_url, page)) = fetch(&client, home.clone()).await {
        let page = String::from_utf8_lossy(&page).into_owned();
        tried = icon_links(&page).into_iter().filter_map(|(_, href)| page_url.join(&href).ok()).collect();
    }
    tried.extend(["apple-touch-icon.png", "favicon.ico"].iter().filter_map(|name| home.join(name).ok()));
    for url in tried {
        if let Some(png) = fetch(&client, url).await.and_then(|(_, bytes)| icon_png(&bytes)) {
            return Some(png);
        }
    }
    None
}

// Google names the picture in its user info (the `profile` scope); Microsoft serves it.
pub async fn account_photo(provider: sm_auth::Provider, token: &str) -> Option<Vec<u8>> {
    let client = Client::builder().timeout(Duration::from_secs(20)).build().ok()?;
    let ask = |url: &str| client.get(url).bearer_auth(token).send();
    let bytes = match provider {
        sm_auth::Provider::Microsoft => {
            let response = ask("https://graph.microsoft.com/v1.0/me/photo/$value").await.ok()?;
            response.error_for_status().ok()?.bytes().await.ok()?.to_vec()
        }
        sm_auth::Provider::Google => {
            let response = ask("https://openidconnect.googleapis.com/v1/userinfo").await.ok()?;
            let info: serde_json::Value =
                serde_json::from_slice(&response.error_for_status().ok()?.bytes().await.ok()?).ok()?;
            // A public address: the token stays with Google's API.
            fetch(&client, Url::parse(info["picture"].as_str()?).ok()?).await?.1
        }
    };
    (bytes.len() <= MOST).then(|| icon_png(&bytes))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_icon_links_the_largest_first() {
        let page = r#"<head><link rel="stylesheet" href="a.css"><LINK REL="icon" href="/f16.png" sizes="16x16">
<link rel=apple-touch-icon href=/touch.png><link rel="shortcut icon" href='/fav.ico'><link rel="icon" href="/logo.svg"></head>"#;
        let links: Vec<String> = icon_links(page).into_iter().map(|(_, href)| href).collect();
        assert_eq!(links, ["/touch.png", "/f16.png", "/fav.ico"]);
    }

    #[test]
    fn fits_a_picture_into_a_small_png() {
        let mut big = Vec::new();
        image::RgbaImage::new(300, 150).write_to(&mut Cursor::new(&mut big), image::ImageFormat::Png).unwrap();
        let small = image::load_from_memory(&icon_png(&big).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (64, 32));
    }

    #[test]
    fn makes_a_one_colour_mark_of_what_stands_out_from_a_tile() {
        let navy = image::Rgba([20, 20, 60, 255]);
        let mut tile = image::RgbaImage::from_pixel(8, 8, navy);
        tile.put_pixel(3, 4, image::Rgba([240, 60, 160, 255]));
        let mut png = Vec::new();
        tile.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mark = icon_mark(&png).unwrap();
        assert!(mark.ends_with(r#"<path fill-opacity="1.00" d="M3 4h1v1h-1z"/></svg>"#), "{mark}");
        let mut disc = image::RgbaImage::new(8, 8);
        for (x, y) in [(2, 2), (2, 3), (3, 2), (3, 3), (4, 3)] {
            disc.put_pixel(x, y, if (x, y) == (3, 3) { image::Rgba([255, 255, 255, 255]) } else { navy });
        }
        png.clear();
        disc.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mark = icon_mark(&png).unwrap();
        assert!(mark.contains(r#"d="M2 2h2v1h-2zM2 3h1v1h-1zM4 3h1v1h-1z""#), "the white is cut out: {mark}");
    }

    #[test]
    fn shrinks_a_contact_photo_into_a_jpeg() {
        let mut big = Vec::new();
        image::RgbaImage::new(1000, 500).write_to(&mut Cursor::new(&mut big), image::ImageFormat::Png).unwrap();
        let photo = contact_photo(&big).unwrap();
        let small = image::load_from_memory(&photo).unwrap();
        assert_eq!((sm_core::preview::picture_kind(&photo), small.width(), small.height()), (Some("jpeg"), 256, 128));
    }
}
