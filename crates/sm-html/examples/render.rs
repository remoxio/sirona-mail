// A mail drawn to raw RGBA without internet pictures, to compare with other clients:
// cargo run -p sm-html --example render -- mail.html 640 out.rgba   (then: magick -size 640xH -depth 8 rgba:out.rgba out.png)
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, html, width, out] = args.as_slice() else { return eprintln!("render <mail.html> <width> <out.rgba>") };
    let html = std::fs::read_to_string(html).expect("the mail is readable");
    let options =
        sm_html::Options { width: width.parse().expect("a width"), scale: 1., dark: false, remote: false, zoom: 1. };
    let page = sm_html::render(&html, &options);
    let rgba: Vec<u8> = page.tiles.iter().flat_map(|tile| tile.rgba.iter().copied()).collect();
    std::fs::write(out, rgba).expect("the image is written");
    println!("{}x{}", page.width, page.height);
}
