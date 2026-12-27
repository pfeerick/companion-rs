#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod card;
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
        let mixes = cx.new(|cx| MixesView::new(radio.clone(), window, cx));
        let closing = mixes.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            closing
                .update(cx, |mixes, cx| mixes.may_close(window, cx))
                .unwrap_or(true)
        });
        if let Some(folder) = std::env::args_os().nth(1) {
            mixes.update(cx, |mixes, cx| {
                mixes.open_when_ready(folder.into(), window, cx);
            });
        }
        Self { mixes, radio }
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
                title: Some("companion-rs".into()),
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
