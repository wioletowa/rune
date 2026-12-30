//! Nautilus owns the selection. Only the latest request needs decoding.
use crate::Result;
use gio::glib::{self, variant::ToVariant};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

pub const APP_ID: &str = "org.gnome.NautilusPreviewer";
const PATH: &str = "/org/gnome/NautilusPreviewer";
const IFACE: &str = "org.gnome.NautilusPreviewer2";

#[derive(Default)]
struct State {
    uri: Option<String>,
    parent: String,
    pending: Option<String>,
}

impl State {
    fn show(&mut self, uri: String, parent: String, toggle: bool, token: String) {
        if self.uri.as_ref() == Some(&uri) && self.parent == parent {
            if toggle {
                *self = Self::default();
            }
            return;
        }
        self.uri = Some(uri);
        self.parent = parent;
        self.pending = Some(token);
    }

    fn notify(&self, conn: &gio::DBusConnection) -> Result<()> {
        let props = BTreeMap::from([
            ("Visible", self.uri.is_some().to_variant()),
            ("ParentHandle", self.parent.to_variant()),
        ]);
        conn.emit_signal(
            None,
            PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            Some(&(IFACE, props, Vec::<String>::new()).to_variant()),
        )?;
        Ok(())
    }
}

pub enum Request {
    Close,
    Show { uri: String, token: String },
    Unchanged,
}

pub struct Preview {
    conn: gio::DBusConnection,
    state: Rc<RefCell<State>>,
}

impl Preview {
    pub fn run() -> Result<()> {
        let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
        let xml = gio::DBusNodeInfo::for_xml(include_str!("preview.xml"))?;
        let info = xml
            .lookup_interface(IFACE)
            .ok_or("Missing preview interface")?;
        let state = Rc::new(RefCell::new(State::default()));
        let props = state.clone();
        let requests = state.clone();
        conn.register_object(PATH, &info)
            .property(move |_, _, _, _, key| {
                let s = props.borrow();
                match key {
                    "Visible" => s.uri.is_some().to_variant(),
                    _ => s.parent.to_variant(),
                }
            })
            .method_call(move |conn, _, _, _, method, args, reply| {
                let mut s = requests.borrow_mut();
                match method {
                    "ShowFile" => s.show(
                        args.child_get(0),
                        args.child_get(1),
                        args.child_get(2),
                        args.child_get(3),
                    ),
                    "Close" => *s = State::default(),
                    _ => unreachable!(),
                }
                if let Err(e) = s.notify(&conn) {
                    eprintln!("Preview: {e}");
                }
                reply.return_value(None);
            })
            .build()?;
        let reply = conn.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            Some(&(APP_ID, 4u32).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        )?;
        if reply.child_get::<u32>(0) != 1 {
            return Err("Nautilus preview is already running".into());
        }
        let service = Self { conn, state };
        // D-Bus may activate us before ShowFile. Release SDL and the decoder
        // between previews, and leave the bus after a short idle period.
        loop {
            let expired = Rc::new(std::cell::Cell::new(false));
            let done = expired.clone();
            let timeout = glib::timeout_add_seconds_local_once(10, move || done.set(true));
            while service.state.borrow().uri.is_none() {
                glib::MainContext::default().iteration(true);
                if expired.get() {
                    return Ok(());
                }
            }
            timeout.remove();
            crate::play(Some(&service), vec![])?;
            let mut s = service.state.borrow_mut();
            *s = State::default();
            s.notify(&service.conn)?;
        }
    }

    pub fn poll(&self) -> Request {
        let context = glib::MainContext::default();
        for _ in 0..16 {
            if !context.iteration(false) {
                break;
            }
        }
        let mut s = self.state.borrow_mut();
        match (s.pending.take(), &s.uri) {
            (_, None) => Request::Close,
            (Some(token), Some(uri)) => Request::Show {
                uri: uri.clone(),
                token,
            },
            _ => Request::Unchanged,
        }
    }

    pub fn select(&self, direction: u32) -> Result<()> {
        self.conn.emit_signal(
            None,
            PATH,
            IFACE,
            "SelectionEvent",
            Some(&(direction,).to_variant()),
        )?;
        Ok(())
    }
}

#[test]
fn toggle_and_replace() {
    let mut s = State::default();
    let show = |s: &mut State, uri: &str, toggle| {
        s.show(uri.into(), "parent".into(), toggle, String::new())
    };
    show(&mut s, "a", true);
    assert!(s.pending.take().is_some());
    show(&mut s, "a", false);
    assert!(s.pending.is_none());
    show(&mut s, "b", true);
    assert_eq!(s.uri.as_deref(), Some("b"));
    show(&mut s, "b", true);
    assert!(s.uri.is_none() && s.pending.is_none());
}

pub fn launch_default(path: &std::path::Path) -> Result<()> {
    let uri = glib::filename_to_uri(path, None)?;
    gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>)?;
    Ok(())
}

pub fn local_path(uri: &str) -> Option<std::path::PathBuf> {
    let (path, host) = glib::filename_from_uri(uri).ok()?;
    if host.is_some_and(|h| !h.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    Some(path)
}

#[test]
fn local_files_and_folders() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (name, accepted) in [
        ("a b.WAV", true),
        ("клип.webm", true),
        ("image.png", true),
        ("file.pdf", true),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, [])?;
        let uri = glib::filename_to_uri(&path, None)?;
        assert_eq!(local_path(&uri), accepted.then_some(path));
        assert!(local_path(&uri.replace("file:///", "file://remote/")).is_none());
    }
    let folder = dir.path().join("folder.mp4");
    std::fs::create_dir(&folder)?;
    assert!(local_path(&glib::filename_to_uri(folder, None)?).is_some());
    Ok(())
}

/// Map the window at its intended aspect ratio, before a tiling compositor
/// chooses the initial floating geometry. Avoid overriding manual resizes.
#[derive(Default)]
pub struct Sizing {
    pending: Option<(std::time::Instant, String)>,
    waiting: bool,
    mapped: bool,
}

impl Sizing {
    pub fn start(&mut self, token: String) {
        self.pending = Some((std::time::Instant::now(), token));
        self.waiting = true;
    }

    pub fn update(
        &mut self,
        window: &mut sdl3::video::Window,
        player: &crate::Player,
        frame: Option<&crate::media::Frame>,
    ) -> Result<bool> {
        if !self.waiting {
            return Ok(false);
        }
        let loading = player.media.as_ref().is_some_and(|m| m.loading())
            || player
                .picture
                .as_ref()
                .is_some_and(crate::picture::Picture::loading);
        if loading
            && self
                .pending
                .as_ref()
                .is_none_or(|(start, _)| start.elapsed().as_millis() < 350)
        {
            return Ok(false);
        }
        self.waiting = loading;
        if !player.full {
            let source = if let Some(pic) = &player.picture {
                pic.details.as_ref().map(|d| d.size)
            } else if player.media.as_ref().is_some_and(|m| m.has_video) {
                frame.map(|f| {
                    if f.turn.sideways() {
                        (f.h, f.w)
                    } else {
                        (f.w, f.h)
                    }
                })
            } else {
                None
            };
            let size = if player.document.is_some() {
                let (w, h) = window
                    .get_display()
                    .and_then(|d| d.get_usable_bounds())
                    .map(|r| (r.width(), r.height()))
                    .unwrap_or((1280, 800));
                ((w * 3 / 4).min(860), (h * 3 / 4).min(800))
            } else if let Some(source) = source {
                let screen = window
                    .get_display()
                    .and_then(|d| d.get_usable_bounds())
                    .map(|r| (r.width(), r.height()))
                    .unwrap_or((1280, 800));
                video_size(source, screen)
            } else if loading {
                (640, 360)
            } else if player.media.is_some() {
                (536, 196)
            } else {
                (440, 128)
            };
            // Wayland compositors may keep the top-left corner fixed on resize.
            // Remap only when the loading view or the previous file changed size,
            // so the compositor places the finished preview at its new center.
            if self.mapped && window.size() != size {
                if !window.hide() {
                    return Err(sdl3::get_error().into());
                }
                self.mapped = false;
            }
            window.set_size(size.0, size.1)?;
        }
        if !self.mapped {
            if !window.show() {
                return Err(sdl3::get_error().into());
            }
            self.mapped = true;
        }
        if let Some((_, token)) = self.pending.take() {
            crate::wayland::activate(window, token);
        }
        Ok(true)
    }
}

fn video_size((w, h): (u32, u32), (sw, sh): (u32, u32)) -> (u32, u32) {
    let (w, h) = (w as f64, h as f64);
    let scale = (0.75 * sw as f64 / w)
        .min(0.75 * sh as f64 / h)
        .min(1.0_f64.max(480. / w.max(h)));
    ((w * scale).round() as u32, (h * scale).round() as u32)
}

#[test]
fn fit_preview() {
    let screen = (1920, 1080);
    assert_eq!(video_size((3840, 2160), screen), (1440, 810));
    assert_eq!(video_size((1080, 1920), screen), (456, 810));
    assert_eq!(video_size((640, 480), screen), (640, 480));
    assert_eq!(video_size((320, 180), screen), (480, 270));
}
