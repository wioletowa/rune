// SDL 3.4 can request text/plain and then parse it as a URI list. Negotiate
// the file MIME type directly on the same display, without a second window.
use std::{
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
pub struct Receiver<'a> {
    queue: EventQueue<State>,
    state: State,
    _video: &'a sdl3::VideoSubsystem,
}
struct State {
    offer: Option<(WlDataOffer, UnixStream)>,
    tx: Sender<Vec<PathBuf>>,
}
impl<'a> Receiver<'a> {
    pub fn new(video: &'a sdl3::VideoSubsystem, tx: Sender<Vec<PathBuf>>) -> Option<Self> {
        if video.current_video_driver() != "wayland" {
            return None;
        }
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
        let conn = Connection::from_backend(backend);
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
                    [URI, "text/plain;charset=utf-8", "text/plain"]
                        .into_iter()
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
                    s.offer = Some((o, read));
                } else {
                    o.destroy();
                }
            }
            Drop => {
                if let Some((o, read)) = s.offer.take() {
                    let tx = s.tx.clone();
                    std::thread::spawn(move || {
                        let _ = read.set_read_timeout(Some(Duration::from_secs(3)));
                        let mut text = String::new();
                        if read.take(1048576).read_to_string(&mut text).is_ok() {
                            let _ = tx.send(super::parse_paths(&text));
                        }
                    });
                    o.finish();
                    o.destroy();
                }
            }
            Leave => {
                if let Some((o, _)) = s.offer.take() {
                    o.destroy();
                }
            }
            Selection { id: Some(o) } => o.destroy(),
            _ => {}
        }
    }
}
