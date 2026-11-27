//! GHA Visualisation desktop app.
//!
//! For now this only opens an empty window. Views from the wireframes are
//! built on top of this in later issues.

use gpui_kit::component::label::Label;
use gpui_kit::component::*;
use gpui_kit::*;

struct EmptyWindow;

impl Render for EmptyWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .gap_2()
            .size_full()
            .items_center()
            .justify_center()
            .child(Label::new(gha_core::APP_NAME))
            .child(Label::new(format!("core v{}", gha_core::version())))
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            // Must be called before using any gpui-kit components.
            gpui_kit::init(cx);

            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| EmptyWindow)
            })
            .expect("failed to open window");
        });
}
