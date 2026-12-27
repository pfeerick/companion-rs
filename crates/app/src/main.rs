#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod card;
mod editor;
mod radio;
mod session;
mod sheet;

use editor::Editor;
use gpui_kit::{
    component::{ActiveTheme as _, h_flex},
    *,
};
use radio::RadioView;

struct Main {
    editor: Entity<Editor>,
    radio: Entity<RadioView>,
}

impl Main {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let radio = cx.new(|cx| RadioView::new(window, cx));
        let editor = cx.new(|cx| Editor::new(radio.clone(), window, cx));
        let closing = editor.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            closing
                .update(cx, |editor, cx| editor.may_close(window, cx))
                .unwrap_or(true)
        });
        if let Some(folder) = std::env::args_os().nth(1) {
            editor.update(cx, |editor, cx| {
                editor.open_when_ready(folder.into(), window, cx);
            });
        }
        Self { editor, radio }
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .size_full()
            .items_start()
            .p_4()
            .gap_6()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(div().flex_1().h_full().min_w_0().child(self.editor.clone()))
            .child(self.radio.clone())
    }
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        editor::init(cx);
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
        open_window(options, cx, |window, cx| cx.new(|cx| Main::new(window, cx)))
            .detach_and_log_err(cx);
        cx.activate(true);
    });
}
