//! Switch / Toggle component

use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct ToggleProps {
    pub checked: bool,
    #[props(default)]
    pub disabled: Option<bool>,
    #[props(default)]
    pub aria_label: Option<String>,
    pub on_toggle: EventHandler<bool>,
}

#[component]
pub fn Toggle(props: ToggleProps) -> Element {
    let is_disabled = props.disabled.unwrap_or(false);
    let label = props
        .aria_label
        .unwrap_or_else(|| "Toggle setting".to_string());

    rsx! {
        label { class: "switch",
            input {
                r#type: "checkbox",
                checked: props.checked,
                disabled: is_disabled,
                aria_label: "{label}",
                onchange: move |evt| {
                    if !is_disabled {
                        props.on_toggle.call(evt.checked());
                    }
                }
            }
            span { class: "slider-round" }
        }
    }
}
