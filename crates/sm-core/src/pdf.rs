// A PDF of one picture, to print it.
use std::io::Write;

const A4: (f32, f32) = (595.28, 841.89);
// Half an inch.
const MARGIN: f32 = 36.;

pub struct Picture {
    pub width: u32,
    pub height: u32,
    // 8-bit RGB, rows top down.
    pub rgb: Vec<u8>,
}

// On an A4 page, centred, as large as fits inside the margins.
pub fn of_picture(picture: &Picture) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        let _ = writeln!(out, "{} 0 obj", offsets.len());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    let (width, height) = (picture.width.max(1) as f32, picture.height.max(1) as f32);
    let scale = ((A4.0 - 2. * MARGIN) / width).min((A4.1 - 2. * MARGIN) / height);
    let (w, h) = (width * scale, height * scale);
    let (x, y) = ((A4.0 - w) / 2., (A4.1 - h) / 2.);
    object(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    object(&mut out, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>",
        A4.0, A4.1
    );
    object(&mut out, page.as_bytes());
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
    let xref = out.len();
    let _ = write!(out, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for offset in &offsets {
        let _ = writeln!(out, "{offset:010} 00000 n ");
    }
    let _ = write!(out, "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_page_a_reader_can_find() {
        let pdf = of_picture(&Picture { width: 10, height: 14, rgb: vec![255; 10 * 14 * 3] });
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4") && text.ends_with("%%EOF\n") && text.contains("/Count 1"));
        // Every object sits where the cross-reference table says.
        let xref = pdf.windows(5).rposition(|bytes| bytes == b"xref\n").unwrap();
        let table = String::from_utf8_lossy(&pdf[xref..]).to_string();
        for (at, line) in table.lines().skip(3).take(5).enumerate() {
            let offset: usize = line[..10].parse().unwrap();
            assert!(pdf[offset..].starts_with(format!("{} 0 obj", at + 1).as_bytes()), "object {}", at + 1);
        }
    }
}
