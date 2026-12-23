use gpui_kit::App;

use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::px;
use gpui_kit::*;
use std::sync::Arc;
// use gpui_kit::img;

use simpleicons_rs::SIGITHUB;

const APP_LOGO: &[u8] = include_bytes!("../../logo/envtoys-horizontal.svg");

const BRAND_GITHUB: &[u8] = SIGITHUB.svg.as_bytes();

pub fn app_logo(cx: &App) -> impl IntoElement {
    Icon::default()
        .data(APP_LOGO)
        .text_color(cx.theme().primary)
        .w(px(216.))
        .h(px(76.8))
}

pub fn icon_github() -> Icon {
    Icon::default().data(BRAND_GITHUB)
}

pub fn img_github() -> impl IntoElement {
    let image = Arc::new(Image::from_bytes(ImageFormat::Svg, BRAND_GITHUB.to_vec()));
    img(image).object_fit(ObjectFit::Contain)
}
