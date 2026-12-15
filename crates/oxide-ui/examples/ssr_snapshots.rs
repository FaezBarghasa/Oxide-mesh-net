//! Renders Dioxus SSR HTML snapshots of oxide-ui views to a target directory for visual inspection.

use dioxus::prelude::*;
use oxide_ui::app::App;
use oxide_ui::components::icons::*;
use oxide_ui::components::{Badge, BadgeVariant};
use oxide_ui::components::{CommandPalette, ToastContainer};
use oxide_ui::state::{ActiveView, AppState};
use oxide_ui::theme::EMBEDDED_CSS;
use oxide_ui::views::*;

fn wrap_html(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{title}</title></head><body>{body}</body></html>"
    )
}

#[component]
fn ShowcaseShell(
    initial_view: ActiveView,
    demo: bool,
    open_palette: bool,
    open_drawer: bool,
) -> Element {
    let state = use_signal(move || {
        let mut s = if demo {
            AppState::demo_mock()
        } else {
            AppState::disconnected()
        };
        s.current_view = initial_view;
        s.cmd_palette_open = open_palette;
        if open_drawer && !s.active_peers.is_empty() {
            s.is_drawer_open = true;
        }
        s
    });
    let cmd_tx: Signal<
        Option<futures_channel::mpsc::UnboundedSender<oxide_ui::models::ControlCommand>>,
    > = use_signal(|| None);
    use_context_provider(|| cmd_tx);

    let app = state();
    rsx! {
        style { "{EMBEDDED_CSS}" }
        div { class: "app-shell",
            header { class: "app-header",
                div { class: "brand-section",
                    div { class: "brand-badge", IconShield { size: 16, color: "#070709" } }
                    span { class: "brand-title", "OXIDE MESH" }
                    span { class: "brand-version-badge", Badge { variant: BadgeVariant::Cyan, "v0.1.0-pure-rust" } }
                }
                div { class: "header-telemetry",
                    button { r#type: "button", class: "btn btn-ghost", style: "padding: 5px 10px; font-size: 12px;",
                        span { class: "cmd-trigger-label", "Search / Commands" }
                        span { class: "cmd-kbd", "Ctrl+K" }
                    }
                    span { class: "mono-val header-ip", style: "font-size: 12px; color: var(--accent-cyan);", "{app.telemetry.overlay_ipv4}" }
                }
            }
            aside { class: "app-sidebar",
                nav { class: "nav-group",
                    div { class: "nav-label", "Mesh Network" }
                    button { r#type: "button", class: if app.current_view == ActiveView::Dashboard { "nav-item active" } else { "nav-item" }, IconActivity { size: 16 } "Dashboard" }
                    button { r#type: "button", class: if app.current_view == ActiveView::Routing { "nav-item active" } else { "nav-item" }, IconGlobe { size: 16 } "Routing & Egress" }
                    button { r#type: "button", class: if app.current_view == ActiveView::Obfuscation { "nav-item active" } else { "nav-item" }, IconLock { size: 16 } "Stealth & Anti-DPI" }
                    div { class: "nav-label", style: "margin-top: 12px;", "Security & Identity" }
                    button { r#type: "button", class: if app.current_view == ActiveView::Identity { "nav-item active" } else { "nav-item" }, IconShield { size: 16 } "Zero-Trust & ACL" }
                    button { r#type: "button", class: if app.current_view == ActiveView::Services { "nav-item active" } else { "nav-item" }, IconServer { size: 16 } "Network Services" }
                    button { r#type: "button", class: if app.current_view == ActiveView::Audit { "nav-item active" } else { "nav-item" }, IconDatabase { size: 16 } "Merkle Ledger & Debug" }
                    button { r#type: "button", class: if app.current_view == ActiveView::Platform { "nav-item active" } else { "nav-item" }, IconCpu { size: 16 } "Platform & Adapters" }
                }
            }
            main { class: "app-content",
                match app.current_view {
                    ActiveView::Dashboard => rsx! { DashboardView { state } },
                    ActiveView::Routing => rsx! { RoutingView { state } },
                    ActiveView::Obfuscation => rsx! { ObfuscationView { state } },
                    ActiveView::Identity => rsx! { IdentityView { state } },
                    ActiveView::Services => rsx! { ServicesView { state } },
                    ActiveView::Audit => rsx! { AuditView { state } },
                    ActiveView::Platform => rsx! { PlatformView { state } },
                }
            }
            CommandPalette { state }
            ToastContainer { toasts: app.toasts.clone() }
        }
    }
}

fn render_case(
    out_dir: &std::path::Path,
    name: &str,
    view: ActiveView,
    demo: bool,
    open_palette: bool,
) {
    let mut dom = VirtualDom::new_with_props(
        ShowcaseShell,
        ShowcaseShellProps {
            initial_view: view,
            demo,
            open_palette,
            open_drawer: false,
        },
    );
    dom.rebuild_in_place();
    let html = wrap_html(name, &dioxus_ssr::render(&dom));
    std::fs::write(out_dir.join(format!("{name}.html")), html).expect("write html");
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp/oxide-ui-shots".to_string());
    let out_dir = std::path::Path::new(&out);
    std::fs::create_dir_all(out_dir).expect("create out dir");

    // 1. Default App (honest disconnected state)
    let mut dom = VirtualDom::new(App);
    dom.rebuild_in_place();
    std::fs::write(
        out_dir.join("01_disconnected.html"),
        wrap_html("Oxide-UI Disconnected", &dioxus_ssr::render(&dom)),
    )
    .expect("write disconnected");

    // 2. Dashboard with live SVG topology + peers
    render_case(
        out_dir,
        "02_dashboard_topology",
        ActiveView::Dashboard,
        true,
        false,
    );
    // 3. Identity & 2D ACL Matrix
    render_case(
        out_dir,
        "03_identity_acl",
        ActiveView::Identity,
        true,
        false,
    );
    // 4. Cmd+K Command Palette open
    render_case(out_dir, "04_cmd_palette", ActiveView::Dashboard, true, true);
    println!("Rendered 4 HTML snapshots to {}", out_dir.display());
}
