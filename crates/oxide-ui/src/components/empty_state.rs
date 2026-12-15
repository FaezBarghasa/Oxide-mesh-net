//! Honest empty-state placeholder for zero-peer, zero-transfer, or zero-match views

use crate::components::icons::IconRadio;
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct EmptyStateProps {
    pub title: String,
    pub description: String,
    #[props(default = None)]
    pub action: Option<Element>,
}

#[component]
pub fn EmptyState(props: EmptyStateProps) -> Element {
    rsx! {
        div { class: "empty-state", role: "status",
            div { class: "empty-state-icon",
                IconRadio { size: 22, color: "var(--text-muted)" }
            }
            div { class: "empty-state-title", "{props.title}" }
            div { class: "empty-state-desc", "{props.description}" }
            if let Some(act) = props.action {
                div { class: "empty-state-action", {act} }
            }
        }
    }
}
