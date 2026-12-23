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
    fn shrinks_a_contact_photo_into_a_jpeg() {
        let mut big = Vec::new();
        image::RgbaImage::new(1000, 500).write_to(&mut Cursor::new(&mut big), image::ImageFormat::Png).unwrap();
        let photo = contact_photo(&big).unwrap();
        let small = image::load_from_memory(&photo).unwrap();
        assert_eq!((sm_core::preview::picture_kind(&photo), small.width(), small.height()), (Some("jpeg"), 256, 128));
    }
}
