#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod mixes;
mod radio;
mod session;

use gpui_kit::{
    component::{ActiveTheme as _, h_flex},
    *,
};
use mixes::MixesView;
use radio::RadioView;

struct Companion {
    mixes: Entity<MixesView>,
    radio: Entity<RadioView>,
}

impl Companion {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let radio = cx.new(|cx| RadioView::new(window, cx));
        Self {
            mixes: cx.new(|cx| MixesView::new(radio.clone(), window, cx)),
            radio,
        }
    }
}

impl Render for Companion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .size_full()
            .items_start()
            .p_4()
            .gap_6()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(div().flex_1().h_full().min_w_0().child(self.mixes.clone()))
            .child(self.radio.clone())
    }
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        mixes::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1240.), px(740.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("Companion (prototype)".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        open_window(options, cx, |window, cx| {
            cx.new(|cx| Companion::new(window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
