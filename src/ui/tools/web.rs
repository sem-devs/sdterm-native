//! The web pane: a page beside the terminals, like the app you are building on localhost.
//!
//! It is the system's own web view (WKWebView on a Mac, WebView2 on Windows), a native view placed
//! over the area this pane reserves. GPUI cannot draw a web page itself, so the view sits above the
//! window's content: the window hides it while a menu is open or the workspace is not on screen, and
//! shows it again where the pane is. On Linux GPUI has no host for one, and the pane opens the page
//! in the browser instead.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{Bounds, Context, Entity, Pixels, Render, Subscription, Task, Window, canvas, div, px};

use super::super::parts::{Icon, icon_button_sized, mini_icon_button, text_button};
use super::{bar, message};
use crate::model::{Pane, host_of};
use crate::state::AppState;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;

/// Whether this build can show a page inside the window.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", windows));

/// Pages the empty pane offers: where development servers usually listen.
const QUICK: [(&str, &str); 4] = [
    ("localhost:3000", "Next.js, Rails, many others"),
    ("localhost:5173", "Vite"),
    ("localhost:8080", "Common default"),
    ("localhost:4000", "Phoenix, Jekyll"),
];

// ---- What the user types ---------------------------------------------------------------------

/// The address to load for what was typed in the address bar: an address as it is, a host with
/// `http` (localhost, an IP) or `https`, and anything with spaces or no dot a web search. None when
/// there is nothing, or when it is something a page must not be sent to (a script, a data URL).
pub fn normalize_url(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("data:") || lower.starts_with("vbscript:") {
        return None;
    }
    if let Some((scheme, _)) = lower.split_once("://") {
        return matches!(scheme, "http" | "https" | "file").then(|| text.to_string());
    }
    if lower == "about:blank" {
        return Some(lower);
    }
    let host = lower.split(['/', '?', '#']).next().unwrap_or("");
    let bare_host = host.rsplit_once(':').filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit())).map_or(host, |(h, _)| h);
    let local = bare_host == "localhost"
        || bare_host.ends_with(".localhost")
        || bare_host.ends_with(".local")
        || bare_host.parse::<std::net::Ipv4Addr>().is_ok()
        || bare_host.trim_matches(['[', ']']).parse::<std::net::Ipv6Addr>().is_ok();
    let looks_like_address = !text.contains(' ') && (local || bare_host.contains('.'));
    if looks_like_address {
        Some(format!("{}://{text}", if local { "http" } else { "https" }))
    } else {
        Some(format!("https://duckduckgo.com/?q={}", percent_encode(text)))
    }
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ---- The native view -------------------------------------------------------------------------

/// What the page reported about itself since the pane last looked.
#[derive(Default)]
struct Events {
    version: u64,
    url: String,
    title: String,
}

/// The native web view and everything shared between it, its callbacks and the window.
pub struct WebSlot {
    /// Whether the pane may be on screen now: its workspace is showing and no menu is over it.
    allowed: Cell<bool>,
    events: Rc<RefCell<Events>>,
    /// What went wrong creating the view, to tell the user.
    error: RefCell<Option<String>>,
    /// The address last given to the view, so a change in the pane's address loads it.
    loaded: RefCell<String>,
    #[cfg(any(target_os = "macos", windows))]
    view: RefCell<Option<wry::WebView>>,
}

impl WebSlot {
    fn new() -> Self {
        Self {
            allowed: Cell::new(false),
            events: Rc::new(RefCell::new(Events::default())),
            error: RefCell::new(None),
            loaded: RefCell::new(String::new()),
            #[cfg(any(target_os = "macos", windows))]
            view: RefCell::new(None),
        }
    }

    /// Says whether the page may show. Hiding is at once; showing waits for the next draw, which
    /// puts the view where the pane is.
    pub fn allow(&self, yes: bool) {
        self.allowed.set(yes);
        if !yes {
            self.hide();
        }
    }

    pub fn hide(&self) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(view) = self.view.borrow().as_ref() {
            let _ = view.set_visible(false);
        }
    }

    fn script(&self, js: &str) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(view) = self.view.borrow().as_ref() {
            let _ = view.evaluate_script(js);
        }
        let _ = js;
    }

    fn reload(&self) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(view) = self.view.borrow().as_ref() {
            let _ = view.reload();
        }
    }

    /// Puts the page where the pane is and shows it, making the view the first time. Called while
    /// the pane is drawn.
    #[cfg(any(target_os = "macos", windows))]
    fn place(&self, window: &Window, bounds: Bounds<Pixels>, url: &str) {
        use wry::dpi::{LogicalPosition, LogicalSize, Position, Size};
        let hide_it = |slot: &Self| slot.hide();
        if !self.allowed.get() || url.is_empty() {
            return hide_it(self);
        }
        let rect = wry::Rect {
            position: Position::Logical(LogicalPosition::new(f32::from(bounds.origin.x) as f64, f32::from(bounds.origin.y) as f64)),
            size: Size::Logical(LogicalSize::new(f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64)),
        };
        if self.view.borrow().is_none() {
            let (on_navigate, on_title) = (self.events.clone(), self.events.clone());
            let on_new_window = self.events.clone();
            let built = wry::WebViewBuilder::new()
                .with_url(url)
                .with_bounds(rect)
                .with_navigation_handler(move |next| {
                    let mut e = on_navigate.borrow_mut();
                    e.url = next;
                    e.version += 1;
                    true
                })
                .with_document_title_changed_handler(move |title| {
                    let mut e = on_title.borrow_mut();
                    e.title = title;
                    e.version += 1;
                })
                // A link that asks for a new window opens in this pane instead of a window of its own.
                .with_new_window_req_handler(move |next, _| {
                    let mut e = on_new_window.borrow_mut();
                    e.url = format!("{next}\u{0}open");
                    e.version += 1;
                    wry::NewWindowResponse::Deny
                })
                .build_as_child(window);
            match built {
                Ok(view) => {
                    *self.loaded.borrow_mut() = url.to_string();
                    *self.view.borrow_mut() = Some(view);
                    *self.error.borrow_mut() = None;
                }
                Err(err) => {
                    *self.error.borrow_mut() = Some(err.to_string());
                    return;
                }
            }
        }
        if let Some(view) = self.view.borrow().as_ref() {
            if *self.loaded.borrow() != url {
                *self.loaded.borrow_mut() = url.to_string();
                let _ = view.load_url(url);
            }
            let _ = view.set_bounds(rect);
            let _ = view.set_visible(true);
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn place(&self, _window: &Window, _bounds: Bounds<Pixels>, _url: &str) {}
}

// ---- The pane ----------------------------------------------------------------------------------

pub struct WebPane {
    pane: String,
    state: Entity<AppState>,
    input: Entity<TextInput>,
    slot: Rc<WebSlot>,
    seen: u64,
    _sub: Subscription,
    _poll: Task<()>,
}

impl WebPane {
    pub fn new(pane: &Pane, state: Entity<AppState>, slot: Rc<WebSlot>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(&pane.target, "Address, like localhost:3000", false, pane.target.is_empty(), window, cx));
        let _sub = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _window, cx| match event {
            InputEvent::Submit(text) => match normalize_url(text) {
                Some(url) => this.go(&url, cx),
                None => {}
            },
            InputEvent::Cancel | InputEvent::Blur(_) => {
                let shown = this.target(cx);
                input.update(cx, |i, cx| i.set_text(&shown, cx));
            }
            _ => {}
        });
        // The page's own news (it moved to another address, it set its title) arrives from a callback
        // that has no way to reach the interface: look at it a few times a second.
        let _poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                if this.update(cx, |this, cx| this.take_news(cx)).is_err() {
                    break;
                }
            }
        });
        Self { pane: pane.id.clone(), state, input, slot, seen: 0, _sub, _poll }
    }

    fn target(&self, cx: &Context<Self>) -> String {
        self.state.read(cx).find_pane(&self.pane).map(|(w, i)| w.panes[i].target.clone()).unwrap_or_default()
    }

    /// Goes to an address: the pane remembers it.
    fn go(&mut self, url: &str, cx: &mut Context<Self>) {
        let pane = self.pane.clone();
        let url = url.to_string();
        self.state.update(cx, |s, cx| s.set_pane_target(&pane, &url, cx));
        self.input.update(cx, |i, cx| i.set_text(&url, cx));
        cx.notify();
    }

    fn take_news(&mut self, cx: &mut Context<Self>) {
        let (version, url, title) = {
            let e = self.slot.events.borrow();
            (e.version, e.url.clone(), e.title.clone())
        };
        if version == self.seen {
            return;
        }
        self.seen = version;
        let pane = self.pane.clone();
        if !title.trim().is_empty() {
            self.state.update(cx, |s, cx| s.set_page_title(&pane, title.trim(), cx));
        }
        if let Some(requested) = url.strip_suffix("\u{0}open") {
            // A new-window request: this pane goes there.
            self.go(requested, cx);
        } else if !url.is_empty() && url != self.target(cx) {
            // The page moved on its own (a link, a redirect): remember where it is now, and do not
            // load it again.
            *self.slot.loaded.borrow_mut() = url.clone();
            self.state.update(cx, |s, cx| s.set_pane_target(&pane, &url, cx));
            self.input.update(cx, |i, cx| i.set_text(&url, cx));
        }
        cx.notify();
    }
}

impl Render for WebPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme: Theme = cx.global::<Theme>().clone();
        let target = self.target(cx);
        let view = cx.entity();
        let (back, forward, reload) = (self.slot.clone(), self.slot.clone(), self.slot.clone());
        let browser_url = target.clone();

        let toolbar = bar(&theme)
            .child(mini_icon_button("web-back", Icon::ArrowLeft, "Back", &theme, move |_| back.script("history.back()")))
            .child(mini_icon_button("web-forward", Icon::ArrowRight, "Forward", &theme, move |_| forward.script("history.forward()")))
            .child(mini_icon_button("web-reload", Icon::Refresh, "Reload", &theme, move |_| reload.reload()))
            .child(div().flex_1().min_w(px(0.)).child(self.input.clone()))
            .child(icon_button_sized("web-browser", Icon::ArrowSquareOut, 22., 14., "Open in your browser", &theme, move |cx| {
                if !browser_url.is_empty() {
                    cx.open_url(&browser_url)
                }
            }));

        let error = self.slot.error.borrow().clone();
        let body = if !SUPPORTED {
            let open = target.clone();
            let mut m = message(
                &theme,
                Icon::Globe,
                "The web view is not available on this system yet",
                "Pages open in your browser instead.",
            );
            if !target.is_empty() {
                m = m.child(text_button("web-open", "Open in your browser", &theme, true, move |cx| cx.open_url(&open)));
            }
            m.into_any_element()
        } else if let Some(err) = error {
            message(&theme, Icon::Globe, "The page could not be shown", err).into_any_element()
        } else if target.is_empty() {
            let mut quick = div().flex().flex_col().gap_1().mt_2();
            for (i, (address, detail)) in QUICK.iter().enumerate() {
                let view = view.clone();
                let hover = theme.accent;
                let (fg, muted) = (theme.foreground, theme.muted_foreground);
                quick = quick.child(
                    div()
                        .id(("web-quick", i))
                        .flex()
                        .items_center()
                        .gap_3()
                        .w(px(300.))
                        .h(px(34.))
                        .px_3()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .child(div().text_color(fg).child(*address))
                        .child(div().text_size(px(11.)).text_color(muted).child(*detail))
                        .on_click(move |_, _, cx| {
                            let url = format!("http://{address}");
                            view.update(cx, |v, cx| v.go(&url, cx))
                        }),
                );
            }
            message(&theme, Icon::Globe, "Open a page", "Type an address above, or start from a local server.")
                .child(quick)
                .into_any_element()
        } else {
            let slot = self.slot.clone();
            let url = target.clone();
            // The page is a native view over this area: the canvas only tells where the area is.
            div()
                .flex_1()
                .min_h(px(0.))
                .relative()
                .bg(theme.background)
                .child(
                    div().absolute().size_full().flex().items_center().justify_center().text_color(theme.muted_foreground).child(
                        div().text_size(px(12.)).child(format!("Loading {}\u{2026}", host_of(&target))),
                    ),
                )
                .child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |bounds, _, window, _| slot.place(window, bounds, &url),
                    )
                    .absolute()
                    .size_full(),
                )
                .into_any_element()
        };

        div().size_full().flex().flex_col().bg(theme.background).text_color(theme.foreground).child(toolbar).child(body)
    }
}

pub fn new_slot() -> Rc<WebSlot> {
    Rc::new(WebSlot::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_loaded_as_it_is() {
        assert_eq!(normalize_url("https://example.com/a?b=1").as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(normalize_url("  http://localhost:3000 ").as_deref(), Some("http://localhost:3000"));
        assert_eq!(normalize_url("file:///tmp/a.html").as_deref(), Some("file:///tmp/a.html"));
    }

    #[test]
    fn a_local_server_gets_http_and_a_site_gets_https() {
        assert_eq!(normalize_url("localhost:3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(normalize_url("localhost").as_deref(), Some("http://localhost"));
        assert_eq!(normalize_url("127.0.0.1:8080/x").as_deref(), Some("http://127.0.0.1:8080/x"));
        assert_eq!(normalize_url("[::1]:3000").as_deref(), Some("http://[::1]:3000"));
        assert_eq!(normalize_url("myapp.local").as_deref(), Some("http://myapp.local"));
        assert_eq!(normalize_url("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(normalize_url("docs.rs/gpui").as_deref(), Some("https://docs.rs/gpui"));
    }

    #[test]
    fn anything_else_is_a_search() {
        assert_eq!(normalize_url("rust gpui tutorial").as_deref(), Some("https://duckduckgo.com/?q=rust+gpui+tutorial"));
        assert_eq!(normalize_url("caffè & co").as_deref(), Some("https://duckduckgo.com/?q=caff%C3%A8+%26+co"));
        assert_eq!(normalize_url("weather").as_deref(), Some("https://duckduckgo.com/?q=weather"));
    }

    #[test]
    fn nothing_that_runs_code_is_loaded() {
        assert_eq!(normalize_url(""), None);
        assert_eq!(normalize_url("   "), None);
        assert_eq!(normalize_url("javascript:alert(1)"), None);
        assert_eq!(normalize_url("JavaScript:alert(1)"), None);
        assert_eq!(normalize_url("data:text/html,<script>1</script>"), None);
        assert_eq!(normalize_url("ftp://example.com"), None);
        assert_eq!(normalize_url("about:blank").as_deref(), Some("about:blank"));
    }
}
