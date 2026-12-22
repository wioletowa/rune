use crate::{Action, Player, Result};
use gio::glib::{self, Variant, variant::ObjectPath, variant::ToVariant};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{self, Receiver, Sender},
};

const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
type Props = BTreeMap<&'static str, Variant>;

pub struct Bus {
    conn: gio::DBusConnection,
    props: Rc<RefCell<Props>>,
    commands: Receiver<Action>,
    track: Rc<RefCell<String>>,
    last: Option<(u64, u64, u64)>,
    seeks: u64,
}
impl Bus {
    pub fn new(files: Sender<Vec<PathBuf>>) -> Result<Self> {
        let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
        let xml = gio::DBusNodeInfo::for_xml(include_str!("mpris.xml"))?;
        let (tx, commands) = mpsc::channel();
        let props = Rc::new(RefCell::new(Props::from([
            ("CanRaise", true.to_variant()),
            ("CanQuit", true.to_variant()),
            ("Identity", "RUNE".to_variant()),
            ("DesktopEntry", crate::APP_ID.to_variant()),
            ("HasTrackList", false.to_variant()),
            ("SupportedUriSchemes", vec!["file"].to_variant()),
            (
                "SupportedMimeTypes",
                vec![
                    "audio/mpeg",
                    "audio/flac",
                    "audio/ogg",
                    "video/mp4",
                    "video/webm",
                    "video/x-matroska",
                ]
                .to_variant(),
            ),
            ("CanControl", true.to_variant()),
            ("MinimumRate", 0.5f64.to_variant()),
            ("MaximumRate", 2f64.to_variant()),
        ])));
        let track = Rc::new(RefCell::new(String::new()));
        for interface in [ROOT, PLAYER] {
            let info = xml
                .lookup_interface(interface)
                .ok_or("Missing MPRIS interface")?;
            let props = props.clone();
            let id = track.clone();
            let files = files.clone();
            let sender = tx.clone();
            let set = tx.clone();
            conn.register_object(PATH, &info)
                .property(move |_, _, _, _, key| props.borrow()[key].clone())
                .set_property(move |_, _, _, _, key, value| {
                    let Some(v) = value.get::<f64>().filter(|v| v.is_finite()) else {
                        return false;
                    };
                    match key {
                        "Volume" => set.send(Action::Gain(v.clamp(0., 1.))).is_ok(),
                        "Rate" if (0.5..=2.).contains(&v) => set.send(Action::Rate(v)).is_ok(),
                        _ => false,
                    }
                })
                .method_call(move |_, _, _, _, method, args, reply| {
                    use Action::*;
                    let action = match method {
                        "Raise" => Some(Raise),
                        "Quit" => Some(Quit),
                        "Next" => Some(Next),
                        "Previous" => Some(Prev),
                        "Pause" => Some(Pause),
                        "Play" => Some(Resume),
                        "PlayPause" => Some(Play),
                        "Stop" => Some(Stop),
                        "Seek" => Some(Skip(args.child_get::<i64>(0) / 1000)),
                        "SetPosition" => {
                            let pos = args.child_get::<i64>(1);
                            (args.child_value(0).str() == Some(id.borrow().as_str()) && pos >= 0)
                                .then_some(Position(pos as u64 / 1000))
                        }
                        "OpenUri" => {
                            let uri = args.child_get::<String>(0);
                            let paths = crate::parse_paths(&uri);
                            if !uri.starts_with("file:")
                                || uri.contains(['\n', '\r'])
                                || paths.len() != 1
                                || !paths[0].is_file()
                            {
                                return reply.return_dbus_error(
                                    "org.freedesktop.DBus.Error.InvalidArgs",
                                    "Expected a local media file",
                                );
                            }
                            let _ = files.send(paths);
                            None
                        }
                        _ => None,
                    };
                    if let Some(action) = action {
                        let _ = sender.send(action);
                    }
                    reply.return_value(None);
                })
                .build()?;
        }
        let name = if crate::sandboxed() {
            // Flatpak only grants names under the app id, and process ids
            // repeat between sandboxes, so use the unique connection name.
            let id = conn.unique_name().ok_or("Missing D-Bus name")?;
            let id = id.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
            format!("{ROOT}.{}.instance{id}", crate::APP_ID)
        } else {
            format!("{ROOT}.rune.instance{}", std::process::id())
        };
        // A disappearing session bus must not terminate local playback.
        conn.set_exit_on_close(false);
        let reply = conn.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            Some(&(name, 4u32).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
        )?;
        if reply.child_get::<u32>(0) != 1 {
            return Err("MPRIS name unavailable".into());
        }
        Ok(Self {
            conn,
            props,
            commands,
            track,
            last: None,
            seeks: 0,
        })
    }
    pub fn drain(&self, actions: &mut Vec<Action>) {
        let ctx = glib::MainContext::default();
        for _ in 0..16 {
            if !ctx.iteration(false) {
                break;
            }
        }
        actions.extend(self.commands.try_iter());
    }
    pub fn sync(&mut self, p: &Player) {
        let m = p.media.as_ref();
        let active = m.is_some();
        let playing = m.is_some_and(|m| !m.paused);
        let status = if playing {
            "Playing"
        } else if m.is_some_and(|m| !m.ended) && !p.stopped {
            "Paused"
        } else {
            "Stopped"
        };
        let pos = m.map_or(0, |m| m.position as i64 * 1000);
        let dur = m.map_or(0, |m| m.duration);
        let mut props = self.props.borrow_mut();
        if props.get("Position").and_then(Variant::get::<i64>) != Some(pos) {
            props.insert("Position", pos.to_variant());
        }
        let mut changed = Props::new();
        let mut update = |name: &'static str, v: Variant| {
            if props.get(name) != Some(&v) {
                props.insert(name, v.clone());
                changed.insert(name, v);
            }
        };
        update("PlaybackStatus", status.to_variant());
        update("Volume", p.gain().to_variant());
        update("Rate", m.map_or(1., |m| m.rate).to_variant());
        update("CanPlay", active.to_variant());
        update("CanPause", active.to_variant());
        update("CanSeek", (dur > 0).to_variant());
        update("CanGoNext", (p.index + 1 < p.files.len()).to_variant());
        update("CanGoPrevious", (p.index > 0).to_variant());
        let key = (p.serial, dur, m.map_or(0, |m| m.revision));
        if self.last != Some(key) {
            self.last = Some(key);
            let mut meta = Props::new();
            if let Some(m) = m {
                let track = format!("{PATH}/track/{}", p.serial);
                meta.insert(
                    "mpris:trackid",
                    ObjectPath::try_from(track.as_str()).unwrap().to_variant(),
                );
                self.track.replace(track);
                meta.insert("mpris:length", (dur as i64 * 1000).to_variant());
                let file = &p.files[p.index];
                let [title, artist, album] = m.tags();
                let title = if title.is_empty() {
                    file.file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                } else {
                    title.to_owned()
                };
                meta.insert("xesam:title", title.to_variant());
                if !artist.is_empty() {
                    meta.insert("xesam:artist", vec![artist].to_variant());
                }
                if !album.is_empty() {
                    meta.insert("xesam:album", album.to_variant());
                }
                if let Some(art) = &m.art
                    && let Ok(uri) = glib::filename_to_uri(art.path(), None)
                {
                    meta.insert("mpris:artUrl", uri.to_variant());
                }
                if let Ok(path) = file.canonicalize()
                    && let Ok(uri) = glib::filename_to_uri(path, None)
                {
                    meta.insert("xesam:url", uri.to_variant());
                }
            }
            update("Metadata", meta.to_variant());
        }
        if !changed.is_empty() {
            let args = (PLAYER, changed, Vec::<String>::new()).to_variant();
            let _ = self.conn.emit_signal(
                None,
                PATH,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                Some(&args),
            );
        }
        let seeks = m.map_or(0, |m| m.seeks);
        if seeks != self.seeks {
            self.seeks = seeks;
            if seeks > 0 {
                let _ =
                    self.conn
                        .emit_signal(None, PATH, PLAYER, "Seeked", Some(&(pos,).to_variant()));
            }
        }
    }
}
