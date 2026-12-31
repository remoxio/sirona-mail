// About Sirona Mail: name, version, site and licence, and the other projects' work in it.

use std::sync::{Arc, OnceLock};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use gpui_look::dialogs::{footer, framed_list};
use sm_core::l10n::tr;
use sm_core::{about, t};

pub fn open(window: &mut Window, cx: &mut App) {
    let size = size(px(600.), px(520.));
    let title = t!("about.title", name = about::NAME);
    // In a window of its own no heading over it: the app's name heads it already.
    if dialog_window::separate() {
        return dialog_window::open_headed(title, size, window, cx, |_, _, cx| (cx.new(|_| About), None));
    }
    dialog_window::show(title, size, window, cx, |_, _, cx| cx.new(|_| About), |_, _, _| false);
}

struct About;

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let close = crate::ribbon::sized("about-close")
            .primary()
            .label(t!("about.close"))
            .min_w(px(80.))
            .on_click(|_, window, cx| dialog_window::close(window, cx));
        v_flex().gap_3().child(content(cx)).child(footer(cx).child(close))
    }
}

// The app's icon, as GPUI draws pictures (BGRA); made once.
fn icon() -> Option<Arc<RenderImage>> {
    static ICON: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();
    ICON.get_or_init(|| {
        let png = include_bytes!("../../../assets/icons/hicolor/192x192/apps/sirona-mail.png");
        let mut pixels = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
        pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
        Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
    })
    .clone()
}

fn link(id: impl Into<ElementId>, label: impl Into<SharedString>, url: &'static str) -> Button {
    crate::ribbon::sized(id).link().label(label).on_click(move |_, _, cx| cx.open_url(url))
}

fn content(cx: &App) -> impl IntoElement + use<> {
    let dim = cx.theme().muted_foreground;
    let site = about::WEBSITE.trim_start_matches("https://");
    let (licence, licence_url) = about::LICENCE;
    let header = h_flex()
        .gap_4()
        .items_start()
        .children(icon().map(|icon| img(ImageSource::Render(icon)).size(px(72.)).flex_none()))
        .child(
            v_flex()
                .gap_1()
                .items_start()
                .child(div().text_xl().font_semibold().child(about::NAME))
                .child(div().text_color(dim).child(t!("about.version", version = about::VERSION)))
                .child(tr(about::TAGLINE))
                .child(link("about-site", site, about::WEBSITE))
                .child(h_flex().gap_1().child(t!("about.licence.lead")).child(link(
                    "about-licence",
                    licence,
                    licence_url,
                ))),
        );
    // Each project: its name to its site, its licence, what it does here.
    let row = |group: &'static str, ix: usize, part: &about::Part| {
        v_flex()
            .py_0p5()
            .child(
                h_flex()
                    .gap_2()
                    .child(link((group, ix), part.name, part.website))
                    .child(div().text_xs().text_color(dim).child(part.licence)),
            )
            .child(div().text_xs().text_color(dim).child(tr(part.what)))
    };
    let heading = |text: String| div().pt_2().font_semibold().child(text);
    let mut parts = v_flex().px_3().pb_2();
    for (group, title, list) in
        [("shipped", t!("about.shipped"), about::SHIPPED), ("libraries", t!("about.libraries"), about::LIBRARIES)]
    {
        parts = parts.child(heading(title));
        for (ix, part) in list.iter().enumerate() {
            parts = parts.child(row(group, ix, part));
        }
    }
    parts = parts
        .child(heading(t!("about.trademarks.title")))
        .child(div().text_xs().text_color(dim).whitespace_normal().child(tr(about::TRADEMARKS)));
    v_flex()
        .gap_3()
        .text_sm()
        .child(header)
        .child(div().border_t_1().border_color(cx.theme().border))
        .child(div().font_semibold().child(t!("about.made_with")))
        // A box of its own height, the list scrolling in its frame.
        .child(v_flex().h(px(280.)).child(framed_list(div().id("about-parts").child(parts), cx)))
}
