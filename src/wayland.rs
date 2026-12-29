// SDL 3.4 can request text/plain and then parse it as a URI list. Negotiate
// the file MIME type directly on the same display, without a second window.
use gio::glib::variant::{ToVariant, Variant};
use std::{
    collections::BTreeMap,
    io::Read,
    os::{fd::AsFd, unix::net::UnixStream},
    path::PathBuf,
    sync::mpsc::Sender,
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle,
    backend::Backend,
    delegate_noop, event_created_child,
    globals::registry_queue_init,
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
    },
};

const URI: &str = "text/uri-list";
const PORTAL: &str = "application/vnd.portal.filetransfer";

fn transfer_args(key: &str) -> Variant {
    // A bare Variant would be boxed as `v`; the portal expects `a{sv}`.
    (key, BTreeMap::<String, Variant>::new()).to_variant()
}
/// Exchange a drag key for paths that this sandbox can read.
fn portal_files(key: &str) -> crate::Result<Vec<PathBuf>> {
    let reply = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?.call_sync(
        Some("org.freedesktop.portal.Documents"),
        "/org/freedesktop/portal/documents",
        "org.freedesktop.portal.FileTransfer",
        "RetrieveFiles",
        Some(&transfer_args(key)),
        None,
        gio::DBusCallFlags::NONE,
        3000,
        gio::Cancellable::NONE,
    )?;
    Ok(reply
        .child_get::<Vec<String>>(0)
        .into_iter()
        .map(PathBuf::from)
        .collect())
}
pub struct Receiver<'a> {
    queue: EventQueue<State>,
    state: State,
    _video: &'a sdl3::VideoSubsystem,
}
struct State {
    offer: Option<(WlDataOffer, UnixStream, &'static str)>,
    tx: Sender<Vec<PathBuf>>,
}
impl<'a> Receiver<'a> {
    pub fn new(video: &'a sdl3::VideoSubsystem, tx: Sender<Vec<PathBuf>>) -> Option<Self> {
        if video.current_video_driver() != "wayland" {
            return None;
        }
        let conn = connection()?;
        let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
        let q = &queue.handle();
        let seat: WlSeat = globals.bind(q, 1..=5, ()).ok()?;
        let manager: WlDataDeviceManager = globals.bind(q, 3..=3, ()).ok()?;
        manager.get_data_device(&seat, q, ());
        conn.flush().ok()?;
        Some(Self {
            queue,
            state: State { offer: None, tx },
            _video: video,
        })
    }
    pub fn poll(&mut self) -> bool {
        let _ = self.queue.dispatch_pending(&mut self.state);
        let _ = self.queue.flush();
        self.state.offer.is_some()
    }
}
delegate_noop!(State:ignore WlSeat);
delegate_noop!(State:ignore WlDataDeviceManager);
impl Dispatch<WlRegistry, wayland_client::globals::GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &wayland_client::globals::GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
type Types = std::sync::Mutex<Vec<String>>;
impl Dispatch<WlDataOffer, Types> for State {
    fn event(
        _: &mut Self,
        _: &WlDataOffer,
        e: wl_data_offer::Event,
        types: &Types,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = e {
            types.lock().unwrap().push(mime_type);
        }
    }
}
impl Dispatch<WlDataDevice, ()> for State {
    event_created_child!(State,WlDataDevice,[0=>(WlDataOffer,Types::default())]);
    fn event(
        s: &mut Self,
        _: &WlDataDevice,
        e: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wayland_client::Proxy;
        use wl_data_device::Event::*;
        match e {
            Enter {
                serial,
                id: Some(o),
                ..
            } => {
                let mime = o.data::<Types>().and_then(|m| {
                    let types = m.lock().ok()?;
                    [PORTAL, URI, "text/plain;charset=utf-8", "text/plain"]
                        .into_iter()
                        .filter(|t| *t != PORTAL || crate::sandboxed())
                        .find(|t| types.iter().any(|v| v == t))
                });
                if let Some(t) = mime
                    && let Ok((read, write)) = UnixStream::pair()
                {
                    o.accept(serial, Some(t.into()));
                    o.set_actions(DndAction::Copy, DndAction::Copy);
                    // SDL releases its parallel offer on drop. Request the list
                    // before that, but only open files after a confirmed drop.
                    o.receive(t.into(), write.as_fd());
                    s.offer = Some((o, read, t));
                } else {
                    o.destroy();
                }
            }
            Drop => {
                if let Some((o, read, mime)) = s.offer.take() {
                    let tx = s.tx.clone();
                    std::thread::spawn(move || {
                        let _ = read.set_read_timeout(Some(Duration::from_secs(3)));
                        let mut text = String::new();
                        if read.take(1048576).read_to_string(&mut text).is_ok() {
                            let paths = if mime == PORTAL {
                                portal_files(text.trim_end_matches('\0')).unwrap_or_else(|e| {
                                    eprintln!("{e}");
                                    vec![]
                                })
                            } else {
                                super::parse_paths(&text)
                            };
                            let _ = tx.send(paths);
                        }
                    });
                    o.finish();
                    o.destroy();
                }
            }
            Leave => {
                if let Some((o, ..)) = s.offer.take() {
                    o.destroy();
                }
            }
            Selection { id: Some(o) } => o.destroy(),
            _ => {}
        }
    }
}
#[test]
fn transfer_signature() {
    assert_eq!(transfer_args("key").type_().as_str(), "(sa{sv})");
}
#[test]
#[ignore = "set RUNE_TEST_TRANSFER to a key from the FileTransfer portal"]
fn portal_transfer() -> crate::Result<()> {
    let files = portal_files(&std::env::var("RUNE_TEST_TRANSFER")?)?;
    assert!(!files.is_empty() && files.iter().all(|f| f.is_file()));
    Ok(())
}

fn connection() -> Option<Connection> {
    // SAFETY: SDL owns the display for the lifetime of the borrowed video subsystem.
    let backend = unsafe {
        use sdl3::sys::properties::*;
        let ptr = SDL_GetPointerProperty(
            SDL_GetGlobalProperties(),
            c"SDL.video.wayland.wl_display".as_ptr(),
            std::ptr::null_mut(),
        );
        if ptr.is_null() {
            return None;
        }
        Backend::from_foreign_display(ptr.cast())
    };
    Some(Connection::from_backend(backend))
}

use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
delegate_noop!(State:ignore XdgActivationV1);

/// Pass Nautilus' one-shot focus token to the compositor without changing
/// the process environment while GIO and GStreamer threads are running.
pub fn activate(window: &sdl3::video::Window, token: String) -> Option<()> {
    use wayland_client::{Proxy, backend::ObjectId, protocol::wl_surface::WlSurface};
    if token.is_empty() {
        return None;
    }
    let conn = connection()?;
    // SAFETY: SDL owns this wl_surface on the borrowed display. The window
    // stays alive until after the request is flushed.
    let id = unsafe {
        use sdl3::sys::{properties::*, video::*};
        let ptr = SDL_GetPointerProperty(
            SDL_GetWindowProperties(window.raw()),
            SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER,
            std::ptr::null_mut(),
        );
        if ptr.is_null() {
            return None;
        }
        ObjectId::from_ptr(WlSurface::interface(), ptr.cast()).ok()?
    };
    let surface = WlSurface::from_id(&conn, id).ok()?;
    let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
    let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
    activation.activate(token, &surface);
    activation.destroy();
    conn.flush().ok()
}
