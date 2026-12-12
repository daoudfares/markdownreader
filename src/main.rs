//! Markdown Reader: a desktop viewer for Markdown, Mermaid and D2 files.
//!
//! The window hosts a system webview. The frontend (HTML/CSS/JS in `assets/`)
//! is embedded in the binary and served through the `app://` custom protocol,
//! which also exposes a small read-only API to load documents from disk.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod render;

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Theme, WindowBuilder};
use wry::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE};
use wry::http::{Request, Response, StatusCode};
use wry::{DragDropEvent, WebContext, WebViewBuilder};

use render::Kind;

const APP_NAME: &str = "Markdown Reader";

/// Resource id given to the application icon in `build.rs`.
#[cfg(target_os = "windows")]
const ICON_RESOURCE_ID: u16 = 1;

/// Dark background painted before the page loads, to avoid a white flash.
const DARK_BACKGROUND: (u8, u8, u8, u8) = (15, 17, 21, 255);

/// Scripts are limited to the embedded bundle (plus the WebAssembly worker
/// D2 starts from a blob URL), so HTML inside a document cannot run code.
const CONTENT_SECURITY_POLICY_VALUE: &str = "default-src 'self'; \
    script-src 'self' 'wasm-unsafe-eval' blob:; \
    worker-src 'self' blob:; \
    style-src 'self' 'unsafe-inline'; \
    img-src 'self' data: blob: http: https:; \
    font-src 'self' data:; \
    connect-src 'self' data: blob:; \
    object-src 'none'; base-uri 'none'; form-action 'none'";

const INDEX_HTML: &[u8] = include_bytes!("../assets/index.html");
const APP_CSS: &[u8] = include_bytes!("../assets/app.css");
const APP_JS: &[u8] = include_bytes!("../assets/app.js");
const HIGHLIGHT_JS: &[u8] = include_bytes!("../assets/vendor/highlight.min.js");
const MERMAID_JS: &[u8] = include_bytes!("../assets/vendor/mermaid.min.js");
const D2_JS: &[u8] = include_bytes!("../assets/vendor/d2.js");

/// Messages sent to the event loop from the webview callbacks and the file watcher.
enum UserEvent {
    /// Show the "open file" dialog.
    OpenDialog,
    /// Ask the frontend to display this file.
    OpenPath(PathBuf),
    /// The frontend loaded this file: update the title and watch it for changes.
    Opened(PathBuf),
    /// The displayed file changed on disk.
    FileChanged,
    /// Match the window chrome to the page theme (`true` = dark).
    SetTheme(bool),
    /// Open a link in the default browser.
    OpenExternal(String),
}

/// State shared with the custom protocol handler.
struct AppState {
    /// The document on screen, restored when the page reloads.
    current: Mutex<Option<PathBuf>>,
    proxy: Mutex<EventLoopProxy<UserEvent>>,
}

impl AppState {
    fn send(&self, event: UserEvent) {
        if let Ok(proxy) = self.proxy.lock() {
            let _ = proxy.send_event(event);
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let initial = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .map(|path| std::path::absolute(&path).unwrap_or(path));

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window_builder = WindowBuilder::new()
        .with_title(APP_NAME)
        .with_inner_size(LogicalSize::new(1100.0, 800.0))
        .with_theme(Some(Theme::Dark));

    // The icon is embedded in the executable by `build.rs`. Windows wants one
    // size for the title bar and a larger one for the taskbar, both scaled
    // to the display.
    #[cfg(target_os = "windows")]
    let window_builder = {
        use tao::dpi::PhysicalSize;
        use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows};
        use tao::window::Icon;

        let scale = event_loop.primary_monitor().map_or(1.0, |monitor| monitor.scale_factor());
        let icon = |points: f64| {
            let pixels = (points * scale).round() as u32;
            Icon::from_resource(ICON_RESOURCE_ID, Some(PhysicalSize::new(pixels, pixels))).ok()
        };
        window_builder.with_window_icon(icon(16.0)).with_taskbar_icon(icon(32.0))
    };

    let window = window_builder.build(&event_loop)?;

    let state = Arc::new(AppState {
        current: Mutex::new(initial),
        proxy: Mutex::new(proxy.clone()),
    });

    // Keeps the page's local storage (theme preference) in the user profile.
    let mut web_context = WebContext::new(dirs::data_local_dir().map(|dir| dir.join("markdownreader")));

    let protocol_state = Arc::clone(&state);
    let ipc_proxy = proxy.clone();
    let drop_proxy = proxy.clone();
    let navigation_proxy = proxy.clone();

    let builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_background_color(DARK_BACKGROUND)
        .with_custom_protocol("app".into(), move |_webview_id, request| {
            handle_request(&protocol_state, &request)
        })
        .with_ipc_handler(move |request| {
            if let Some(event) = parse_ipc_message(request.body()) {
                let _ = ipc_proxy.send_event(event);
            }
        })
        .with_drag_drop_handler(move |event| {
            if let DragDropEvent::Drop { paths, .. } = event {
                if let Some(path) = paths.into_iter().next() {
                    let _ = drop_proxy.send_event(UserEvent::OpenPath(path));
                }
            }
            true
        })
        .with_navigation_handler(move |url| {
            if is_app_url(&url) {
                return true;
            }
            if is_external_url(&url) {
                let _ = navigation_proxy.send_event(UserEvent::OpenExternal(url));
            }
            false
        })
        .with_url("app://localhost/index.html");

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let webview = builder.build(&window)?;
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().ok_or("window has no GTK container")?)?
    };

    let mut watcher = FileWatcher::new(proxy);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(event) => match event {
                UserEvent::OpenDialog => {
                    let picked = rfd::FileDialog::new()
                        .set_parent(&window)
                        .add_filter(
                            "Markdown, Mermaid, D2",
                            &["md", "markdown", "mdown", "mkd", "mmd", "mermaid", "d2"],
                        )
                        .add_filter("Tous les fichiers", &["*"])
                        .pick_file();
                    if let Some(path) = picked {
                        open_in_page(&webview, &path);
                    }
                }
                UserEvent::OpenPath(path) => open_in_page(&webview, &path),
                UserEvent::Opened(path) => {
                    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                    window.set_title(&format!("{name} — {APP_NAME}"));
                    watcher.watch(&path);
                }
                UserEvent::FileChanged => {
                    let _ = webview.evaluate_script("window.reader && window.reader.fileChanged()");
                }
                UserEvent::SetTheme(dark) => {
                    window.set_theme(Some(if dark { Theme::Dark } else { Theme::Light }));
                }
                UserEvent::OpenExternal(url) => {
                    let _ = open::that(url);
                }
            },
            _ => {}
        }
    });
}

/// Asks the frontend to load and display `path`.
fn open_in_page(webview: &wry::WebView, path: &Path) {
    let path = Value::from(path.to_string_lossy());
    let _ = webview.evaluate_script(&format!("window.reader && window.reader.open({path})"));
}

/// Decodes a JSON message posted by the page through `window.ipc.postMessage`.
fn parse_ipc_message(body: &str) -> Option<UserEvent> {
    let message: Value = serde_json::from_str(body).ok()?;
    match message.get("cmd")?.as_str()? {
        "open-dialog" => Some(UserEvent::OpenDialog),
        "theme" => Some(UserEvent::SetTheme(message.get("dark")?.as_bool()?)),
        "external" => {
            let url = message.get("url")?.as_str()?;
            is_external_url(url).then(|| UserEvent::OpenExternal(url.to_owned()))
        }
        _ => None,
    }
}

/// The page itself. On Windows, WebView2 exposes `app://localhost` as `http://app.localhost`.
fn is_app_url(url: &str) -> bool {
    url.starts_with("app://localhost") || url.starts_with("http://app.localhost") || url == "about:blank"
}

/// Links that may be handed to the operating system.
fn is_external_url(url: &str) -> bool {
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
        && !is_app_url(url)
}

type ProtocolResponse = Response<Cow<'static, [u8]>>;

/// Serves the embedded frontend and the document API.
fn handle_request(state: &AppState, request: &Request<Vec<u8>>) -> ProtocolResponse {
    let uri = request.uri();
    let query = uri.query().unwrap_or("");

    match uri.path() {
        "/" | "/index.html" => respond(StatusCode::OK, "text/html; charset=utf-8", INDEX_HTML),
        "/app.css" => respond(StatusCode::OK, "text/css; charset=utf-8", APP_CSS),
        "/app.js" => respond(StatusCode::OK, "text/javascript; charset=utf-8", APP_JS),
        "/vendor/highlight.min.js" => respond(StatusCode::OK, "text/javascript; charset=utf-8", HIGHLIGHT_JS),
        "/vendor/mermaid.min.js" => respond(StatusCode::OK, "text/javascript; charset=utf-8", MERMAID_JS),
        "/vendor/d2.js" => respond(StatusCode::OK, "text/javascript; charset=utf-8", D2_JS),
        "/api/current" => {
            let current = state.current.lock().ok().and_then(|current| current.clone());
            respond_json(StatusCode::OK, &json!({ "path": current.map(|path| path.to_string_lossy().into_owned()) }))
        }
        "/api/doc" => {
            let Some(path) = resolve_path(query) else {
                return respond_error(StatusCode::BAD_REQUEST, "Paramètre « path » manquant.");
            };
            match load_document(&path) {
                Ok(document) => {
                    if let Ok(mut current) = state.current.lock() {
                        *current = Some(path.clone());
                    }
                    state.send(UserEvent::Opened(path));
                    respond_json(StatusCode::OK, &document)
                }
                Err(message) => respond_error(StatusCode::UNPROCESSABLE_ENTITY, &message),
            }
        }
        "/api/asset" => {
            let image = resolve_path(query).and_then(|path| {
                let mime = image_mime(&path)?;
                Some((mime, fs::read(path).ok()?))
            });
            match image {
                Some((mime, bytes)) => respond(StatusCode::OK, mime, bytes),
                None => respond_error(StatusCode::NOT_FOUND, "Image introuvable."),
            }
        }
        _ => respond_error(StatusCode::NOT_FOUND, "Ressource introuvable."),
    }
}

fn respond(status: StatusCode, content_type: &str, body: impl Into<Cow<'static, [u8]>>) -> ProtocolResponse {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, content_type)
        .header(CACHE_CONTROL, "no-store")
        .header(CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY_VALUE)
        .body(body.into())
        .expect("static response headers are valid")
}

fn respond_json(status: StatusCode, value: &Value) -> ProtocolResponse {
    respond(status, "application/json; charset=utf-8", value.to_string().into_bytes())
}

fn respond_error(status: StatusCode, message: &str) -> ProtocolResponse {
    respond_json(status, &json!({ "error": message }))
}

/// Reads one percent-encoded parameter from a query string.
fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then(|| percent_decode_str(value).decode_utf8_lossy().into_owned())
    })
}

/// Builds the file path named by `path`, relative to the directory of the
/// optional `base` document when it is not absolute.
fn resolve_path(query: &str) -> Option<PathBuf> {
    let path = PathBuf::from(query_param(query, "path")?);
    if path.is_absolute() {
        return Some(path);
    }
    let base = query_param(query, "base")?;
    Some(Path::new(&base).parent()?.join(path))
}

/// Reads a document and prepares what the frontend needs to display it.
fn load_document(path: &Path) -> Result<Value, String> {
    let kind = Kind::from_path(path).ok_or_else(|| {
        "Type de fichier non pris en charge. Extensions acceptées : .md, .markdown, .mmd, .mermaid, .d2.".to_owned()
    })?;
    let bytes = fs::read(path).map_err(|error| format!("Lecture impossible : {error}"))?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);

    let mut document = json!({
        "path": path.to_string_lossy(),
        "name": path.file_name().unwrap_or(path.as_os_str()).to_string_lossy(),
        "kind": kind.as_str(),
    });
    match kind {
        Kind::Markdown => document["html"] = render::markdown_to_html(text).into(),
        Kind::Mermaid | Kind::D2 => document["source"] = text.into(),
    }
    Ok(document)
}

/// MIME type of the local images a Markdown document may embed.
fn image_mime(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

/// Watches the directory of the displayed file and reports its changes.
///
/// The directory is watched instead of the file because many editors save by
/// writing a temporary file and renaming it over the original.
struct FileWatcher {
    watcher: Option<RecommendedWatcher>,
    directory: Option<PathBuf>,
    file_name: Arc<Mutex<Option<OsString>>>,
}

impl FileWatcher {
    fn new(proxy: EventLoopProxy<UserEvent>) -> Self {
        let file_name: Arc<Mutex<Option<OsString>>> = Arc::default();
        let watched_name = Arc::clone(&file_name);

        let watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
            let Ok(event) = result else { return };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            let Ok(watched) = watched_name.lock() else { return };
            let Some(watched) = watched.as_deref() else { return };
            let touched = event
                .paths
                .iter()
                .filter_map(|path| path.file_name())
                .any(|name| name.eq_ignore_ascii_case(watched));
            if touched {
                let _ = proxy.send_event(UserEvent::FileChanged);
            }
        })
        .ok();

        Self {
            watcher,
            directory: None,
            file_name,
        }
    }

    fn watch(&mut self, file: &Path) {
        let Some(watcher) = self.watcher.as_mut() else { return };
        let directory = file.parent().map(Path::to_path_buf);

        if directory != self.directory {
            if let Some(previous) = self.directory.take() {
                let _ = watcher.unwatch(&previous);
            }
            if let Some(next) = &directory {
                if watcher.watch(next, RecursiveMode::NonRecursive).is_ok() {
                    self.directory = directory;
                }
            }
        }
        if let Ok(mut name) = self.file_name.lock() {
            *name = file.file_name().map(OsString::from);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_percent_encoded_query_parameters() {
        let query = "path=C%3A%5Cdocs%5Cmon%20fichier.md&base=x";
        assert_eq!(query_param(query, "path").as_deref(), Some("C:\\docs\\mon fichier.md"));
        assert_eq!(query_param(query, "base").as_deref(), Some("x"));
        assert_eq!(query_param(query, "other"), None);
    }

    #[test]
    fn resolves_relative_paths_against_the_base_document() {
        let base = std::env::temp_dir().join("docs").join("index.md");
        let query = format!(
            "path=img%2Flogo.png&base={}",
            percent_encoding::utf8_percent_encode(&base.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
        );
        let expected = std::env::temp_dir().join("docs").join("img/logo.png");
        assert_eq!(resolve_path(&query), Some(expected));
        assert_eq!(resolve_path("path=img%2Flogo.png"), None);
    }

    #[test]
    fn only_web_links_are_opened_externally() {
        assert!(is_external_url("https://example.com/page"));
        assert!(is_external_url("mailto:someone@example.com"));
        assert!(!is_external_url("file:///C:/Windows/system32/calc.exe"));
        assert!(!is_external_url("http://app.localhost/index.html"));
    }

    #[test]
    fn rejects_unsupported_documents() {
        assert!(load_document(Path::new("notes.txt")).is_err());
    }
}
