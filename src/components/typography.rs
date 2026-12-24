use gpui::{IntoElement, ParentElement, Styled, div};
use gpui_component::StyledExt;



pub fn h1(text: String) -> impl IntoElement {
    div().child(text).text_3xl().font_bold()
}

pub fn h2(content: String) -> impl IntoElement {
    div().text_2xl().font_bold().child(content)
}

pub fn h3(content: String) -> impl IntoElement {
    div().text_xl().font_bold().child(content)
}

pub fn h4(content: String) -> impl IntoElement {
    div().text_lg().font_bold().child(content)
}
