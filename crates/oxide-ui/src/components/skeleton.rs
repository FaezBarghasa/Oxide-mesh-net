//! Shimmer skeleton placeholders for loading and handshake states

use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct SkeletonProps {
    #[props(default = "100%".to_string())]
    pub width: String,
    #[props(default = "16px".to_string())]
    pub height: String,
    #[props(default = "var(--radius-sm)".to_string())]
    pub radius: String,
}

#[component]
pub fn Skeleton(props: SkeletonProps) -> Element {
    rsx! {
        div {
            class: "skeleton",
            "aria-hidden": "true",
            style: "width: {props.width}; height: {props.height}; border-radius: {props.radius};",
        }
    }
}
