// A PDF of pictures on A4 pages: a printed mail's slices, or a picture to print.
use std::io::Write;

const A4: (f32, f32) = (595.28, 841.89);
// Half an inch round a picture that is fitted.
const MARGIN: f32 = 36.;

pub struct Picture {
    pub width: u32,
    pub height: u32,
    // 8-bit RGB, rows top down.
    pub rgb: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    // As wide as the page, from its top: a page of a laid-out mail.
    Top,
    // As large as fits inside the margins, centred.
    Fit,
}

pub fn of_pictures(pictures: &[Picture], place: Place) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        let _ = writeln!(out, "{} 0 obj", offsets.len());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    // 1 catalog, 2 pages, then a page, its content and its picture for each.
    let kids: Vec<String> = (0..pictures.len()).map(|at| format!("{} 0 R", 3 + at * 3)).collect();
    object(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    let pages = format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pictures.len());
    object(&mut out, pages.as_bytes());
    for (at, picture) in pictures.iter().enumerate() {
        // The page itself is object 3 + at * 3, as the kids say.
        let (content, image) = (4 + at * 3, 5 + at * 3);
        let (width, height) = (picture.width.max(1) as f32, picture.height.max(1) as f32);
        let (w, h, x, y) = match place {
            Place::Top => {
                let h = A4.0 * height / width;
                (A4.0, h, 0., A4.1 - h)
            }
            Place::Fit => {
                let scale = ((A4.0 - 2. * MARGIN) / width).min((A4.1 - 2. * MARGIN) / height);
                let (w, h) = (width * scale, height * scale);
                (w, h, (A4.0 - w) / 2., (A4.1 - h) / 2.)
            }
        };
        let header = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /XObject << /Im0 {image} 0 R >> >> /Contents {content} 0 R >>",
            A4.0, A4.1
        );
        object(&mut out, header.as_bytes());
        let draw = format!("q {w:.2} 0 0 {h:.2} {x:.2} {y:.2} cm /Im0 Do Q");
        object(&mut out, format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()).as_bytes());
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let _ = packed.write_all(&picture.rgb);
        let packed = packed.finish().unwrap_or_default();
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            picture.width, picture.height, packed.len()
        )
        .into_bytes();
        body.extend_from_slice(&packed);
        body.extend_from_slice(b"\nendstream");
        object(&mut out, &body);
    }
    let xref = out.len();
    let _ = write!(out, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for offset in &offsets {
        let _ = writeln!(out, "{offset:010} 00000 n ");
    }
    let _ = write!(out, "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1);
    out
}

// A tall RGBA strip cut into page-high RGB pictures, A4's shape at the strip's width.
pub fn pages_of(width: u32, rgba: &[u8]) -> Vec<Picture> {
    let width = width.max(1);
    let rows = rgba.len() / (width as usize * 4);
    let page = ((width as f32) * A4.1 / A4.0) as usize;
    (0..rows)
        .step_by(page.max(1))
        .map(|top| {
            let height = page.min(rows - top);
            let slice = &rgba[top * width as usize * 4..(top + height) * width as usize * 4];
            let rgb = slice.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect();
            Picture { width, height: height as u32, rgb }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_pages_a_reader_can_find() {
        // 10 wide: a page is 14 rows, so 30 rows make three pages, the last 2 high.
        let rgba = vec![255u8; 10 * 30 * 4];
        let pages = pages_of(10, &rgba);
        assert_eq!(pages.iter().map(|page| page.height).collect::<Vec<_>>(), [14, 14, 2]);
        assert_eq!(pages[0].rgb.len(), 10 * 14 * 3);
        let pdf = of_pictures(&pages, Place::Top);
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4") && text.ends_with("%%EOF\n"));
        assert!(text.contains("/Count 3"));
        // Every object sits where the cross-reference table says.
        let xref = pdf.windows(5).rposition(|bytes| bytes == b"xref\n").unwrap();
        let table = String::from_utf8_lossy(&pdf[xref..]).to_string();
        for (at, line) in table.lines().skip(3).take(11).enumerate() {
            let offset: usize = line[..10].parse().unwrap();
            assert!(pdf[offset..].starts_with(format!("{} 0 obj", at + 1).as_bytes()), "object {}", at + 1);
        }
    }
}
