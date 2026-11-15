//! The files the pages load: stylesheet, script, home-screen icon and manifest (D121, D122).
//! None of these routes needs a login: they hold nothing private, and iOS fetches the icon and
//! the manifest without the session cookie. See [`routes`].

use axum::Router;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use crate::ApiState;

/// The stylesheet, joined from its parts at compile time (D121). The order matters: `base.css`
/// defines the colour properties the other parts use.
const STYLE: &str = concat!(
    include_str!("../../templates/css/base.css"),
    include_str!("../../templates/css/home.css"),
    include_str!("../../templates/css/system.css"),
    include_str!("../../templates/css/entity.css"),
    include_str!("../../templates/css/alarm.css"),
);

const APP_JS: &str = include_str!("../../templates/app.js");
const ICON_PNG: &[u8] = include_bytes!("../../templates/icon.png");
const ICON_SVG: &str = include_str!("../../templates/icon.svg");
const MANIFEST: &str = include_str!("../../templates/manifest.webmanifest");

/// The routes that need no login. [`crate::router`] merges them outside the auth layer.
pub fn routes() -> Router<ApiState> {
    Router::new()
        .route("/ui/style.css", get(stylesheet))
        .route("/ui/app.js", get(app_js))
        .route("/ui/icon.png", get(icon_png))
        .route("/ui/icon.svg", get(icon_svg))
        .route("/ui/manifest.webmanifest", get(manifest))
}

async fn stylesheet() -> Response {
    // no-cache: after an upgrade, phones must not keep the old stylesheet.
    (
        [
            (CONTENT_TYPE, "text/css; charset=utf-8"),
            (CACHE_CONTROL, "no-cache"),
        ],
        STYLE,
    )
        .into_response()
}

async fn app_js() -> Response {
    (
        [
            (CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (CACHE_CONTROL, "no-cache"),
        ],
        APP_JS,
    )
        .into_response()
}

async fn icon_png() -> Response {
    ([(CONTENT_TYPE, "image/png")], ICON_PNG).into_response()
}

async fn icon_svg() -> Response {
    ([(CONTENT_TYPE, "image/svg+xml")], ICON_SVG).into_response()
}

async fn manifest() -> Response {
    ([(CONTENT_TYPE, "application/manifest+json")], MANIFEST).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every selector of the old single `style.css` is still in the joined sheet.
    #[test]
    fn the_joined_stylesheet_keeps_every_old_selector() {
        for selector in [
            "body {",
            "nav {",
            "nav form {",
            "table {",
            "th, td {",
            "label {",
            "input[type=text], input[type=password], input[type=number], select, textarea {",
            "textarea {",
            "button, .button {",
            ".help {",
            ".ok {",
            ".warn {",
            ".bad {",
            ".muted {",
            "tr.bad td, .step.bad {",
            ".step.warn {",
            ".notice {",
            ".warning {",
            ".errors {",
            "details {",
            ".code {",
            ".ranges a {",
            ".ranges a[aria-current=page] {",
            ".chart {",
            ".chart .grid {",
            ".chart .axis {",
            ".chart .line {",
            ".chart .pt {",
            ".chart .bk {",
            ".chart .band {",
            ".chart .hit {",
            ".chart .legend {",
            ".chart .muted {",
            ".chart .sw {",
            ".chart .s0, .sw.s0 {",
            ".chart .s7, .sw.s7 {",
            ".step.running {",
            ".running {",
            ".alarm {",
            ".alarm form {",
            ".alarm .state {",
            ".alarm .until {",
            ".alarm button {",
            ".alarm button.disarm {",
            ".alarm .force {",
            ".alarm .force input {",
            ".scroll {",
        ] {
            assert!(STYLE.contains(selector), "missing: {selector}");
        }
    }

    #[test]
    fn only_base_css_has_literal_colours() {
        for (name, css) in [
            ("home", include_str!("../../templates/css/home.css")),
            ("system", include_str!("../../templates/css/system.css")),
            ("entity", include_str!("../../templates/css/entity.css")),
            ("alarm", include_str!("../../templates/css/alarm.css")),
        ] {
            assert!(!css.contains('#'), "{name}.css has a literal colour");
            assert!(!css.contains("rgb("), "{name}.css has a literal colour");
        }
    }
}
