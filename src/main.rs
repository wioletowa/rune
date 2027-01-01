mod document;
mod media;
mod mpris;
mod picture;
mod preview;
mod queue;
mod theme;
mod ui;
mod wayland;
use media::Media;
use sdl3::{
    dialog,
    event::{Event, WindowEvent},
    keyboard::{Keycode as K, Mod},
    mouse::MouseButton,
    video::FullscreenType,
};
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

/// Names the window, desktop entry, icon and Flatpak package.
const APP_ID: &str = "io.github.wioletowa.rune";

fn sandboxed() -> bool {
    std::env::var_os("FLATPAK_ID").is_some()
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    LaunchDefault,
    Expand,
    Info,
    Open,
    Play,
    Screen,
    Prev,
    Next,
    Full,
    Mute,
    Seek,
    Skip(i64),
    Volume(f64),
    Quit,
    Raise,
    Select(u32),
    Pause,
    Resume,
    Stop,
    Gain(f64),
    Position(u64),
    Rate(f64),
    Track(Option<usize>),
    Menu(Menu),
    Item(usize),
    Close,
}
#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Rate,
    Tracks,
    Queue,
}

#[derive(Default)]
struct Player {
    preview: bool,
    files: Vec<PathBuf>,
    index: usize,
    media: Option<Media>,
    picture: Option<picture::Picture>,
    document: Option<document::Document>,
    volume: f64,
    mute: bool,
    full: bool,
    drag: bool,
    /// The current file was reached by going back through the queue, and has
    /// not started playing yet.
    back: bool,
    error: String,
    serial: u64,
    stopped: bool,
    hover: bool,
    menu: Option<Menu>,
    scroll: usize,
    volume_changed: Option<Instant>,
    /// Sum of recent skips in milliseconds, and when the last one happened.
    skipped: Option<(i64, Instant)>,
}
impl Player {
    fn skip_open(&self) -> bool {
        self.skipped
            .is_some_and(|(_, t)| t.elapsed() < Duration::from_millis(900))
    }
    /// Add up skips in one direction while the popup is open.
    fn add_skip(&mut self, delta: i64) {
        let sum = match self.skipped {
            Some((sum, _)) if self.skip_open() && sum.signum() == delta.signum() => sum,
            _ => 0,
        };
        self.skipped = Some((sum.saturating_add(delta), Instant::now()));
    }
    fn volume_open(&self) -> bool {
        self.volume_changed
            .is_some_and(|t| t.elapsed() < Duration::from_millis(1100))
    }
    fn cursor_visible(&self, idle: Duration, on_bar: bool) -> bool {
        !(self.full || self.preview)
            || self.media.is_none()
            || self.hover
            || self.menu.is_some()
            || on_bar
            || idle < Duration::from_secs(2)
    }
    fn name(&self) -> String {
        let Some(file) = self.files.get(self.index) else {
            return "rune".into();
        };
        file.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    fn gain(&self) -> f64 {
        if self.mute { 0. } else { self.volume }
    }
    fn fail(&mut self, e: Box<dyn std::error::Error>) {
        self.media = None;
        self.error = format!("! {e}");
        eprintln!("{}  {}", self.name(), self.error);
    }
    /// Fail because of a command. Stay on this file, as the user did not ask
    /// for another one.
    fn halt(&mut self, e: Box<dyn std::error::Error>) {
        self.fail(e);
        self.stopped = true;
    }
    /// The file to load by itself after the current one failed.
    fn next_after_error(&self) -> Option<(usize, bool)> {
        if self.media.is_some() || self.error.is_empty() || self.stopped {
            return None;
        }
        after_broken(self.index, self.files.len(), self.back)
    }
    fn load(&mut self, index: usize, back: bool) {
        self.back = back;
        self.drag = false;
        self.serial += 1;
        self.stopped = false;
        self.menu = None;
        self.skipped = None;
        self.index = index;
        self.error.clear();
        self.media = None;
        self.picture = None;
        self.document = None;
        let path = &self.files[index];
        if path.is_dir() || (!picture::supported(path) && !queue::is_media(path)) {
            self.document = Some(document::Document::new(path));
            return;
        }
        if picture::supported(path) {
            self.picture = Some(picture::Picture::new(&self.files[index]));
            return;
        }
        match Media::open(&self.files[index], self.gain()) {
            Ok(m) => self.media = Some(m),
            Err(e) => self.fail(e),
        }
    }
}

fn volume_step(mods: Mod) -> f64 {
    if mods.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD) {
        0.01
    } else {
        0.05
    }
}

fn key(k: K, mods: Mod, full: bool) -> Option<Action> {
    use Action::*;
    Some(match k {
        K::Q => Quit,
        K::Escape if full => Full,
        K::Space | K::MediaPlayPause => Play,
        K::MediaPlay => Resume,
        K::MediaPause => Pause,
        K::MediaStop => Stop,
        K::C => Menu(crate::Menu::Tracks),
        K::R => Menu(crate::Menu::Rate),
        K::L => Menu(crate::Menu::Queue),
        K::O => Open,
        K::M => Mute,
        K::F | K::F11 => Full,
        K::N | K::MediaNextTrack => Next,
        K::P | K::MediaPreviousTrack => Prev,
        K::Left => Skip(-5000),
        K::Right => Skip(5000),
        K::Up => Volume(volume_step(mods)),
        K::Down => Volume(-volume_step(mods)),
        _ => return None,
    })
}

fn parse_paths(filename: &str) -> Vec<PathBuf> {
    filename
        .lines()
        .filter_map(|line| {
            let path = if line.starts_with("file:") {
                let (path, host) = gst::glib::filename_from_uri(line).ok()?;
                if host.is_some_and(|h| !h.eq_ignore_ascii_case("localhost")) {
                    return None;
                }
                path
            } else {
                PathBuf::from(line)
            };
            path.is_absolute().then_some(path)
        })
        .collect()
}
#[derive(Default)]
struct Drops(Vec<PathBuf>);
impl Drops {
    fn receive(&mut self, event: &Event) -> Option<Vec<PathBuf>> {
        match event {
            Event::DropBegin { .. } => self.0.clear(),
            Event::DropFile { filename, .. } => self.0.push(filename.into()),
            // Wayland SDL may prefer text/plain even when text/uri-list is offered.
            Event::DropText { filename, .. } => {
                self.0.extend(parse_paths(filename));
            }
            Event::DropComplete { .. } => return Some(std::mem::take(&mut self.0)),
            _ => {}
        }
        None
    }
}

#[test]
fn drop_queue() {
    let mut drops = Drops::default();
    let files = ["/tmp/один два.mp4", "/tmp/b.webm"];
    drops.receive(&Event::DropBegin {
        timestamp: 0,
        window_id: 1,
    });
    for path in files {
        assert!(
            drops
                .receive(&Event::DropFile {
                    timestamp: 0,
                    window_id: 1,
                    filename: path.into()
                })
                .is_none()
        );
    }
    let complete = Event::DropComplete {
        timestamp: 0,
        window_id: 1,
    };
    assert_eq!(drops.receive(&complete).unwrap(), files.map(PathBuf::from));
    assert!(drops.receive(&complete).unwrap().is_empty());
    drops.receive(&Event::DropText {
        timestamp: 0, window_id: 1,
        filename: "/tmp/один два.mp4\r\nfile:///tmp/b%20c.webm\r\nhttps://example.org\nfile://remote/tmp/test\n# ignored".into(),
    });
    assert_eq!(
        drops.receive(&complete).unwrap(),
        [PathBuf::from(files[0]), PathBuf::from("/tmp/b c.webm")]
    );
}

/// Collect touchpad scrolling, which comes in fractions, into whole rows.
fn wheel_rows(rest: &mut f32, delta: f32) -> isize {
    if *rest * delta < 0. {
        *rest = 0.;
    }
    *rest += delta;
    let rows = rest.trunc();
    *rest -= rows;
    rows as isize
}

/// The file to try after a broken one: keep the direction, but turn around at
/// the start of the queue.
fn after_broken(index: usize, count: usize, back: bool) -> Option<(usize, bool)> {
    if back && index > 0 {
        Some((index - 1, true))
    } else {
        (index + 1 < count).then_some((index + 1, false))
    }
}

fn progress_interval(duration: u64, width: u32) -> Duration {
    Duration::from_millis((duration / width.max(1) as u64).clamp(16, 100))
}

fn main() -> Result<()> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.len() == 1 && args[0] == std::path::Path::new("--preview") {
        return preview::Preview::run();
    }
    play(None, args)
}

fn play(service: Option<&preview::Preview>, args: Vec<PathBuf>) -> Result<()> {
    let preview = service.is_some();
    // Desktops find the icon through the desktop entry with this id.
    sdl3::hint::set("SDL_APP_ID", if preview { preview::APP_ID } else { APP_ID });
    sdl3::hint::set("SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR", "0");
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        sdl3::hint::set("SDL_VIDEO_DRIVER", "wayland");
    }
    let sdl = sdl3::init()?;

    let video = sdl.video()?;
    let mut builder = if preview {
        let mut window = video.window("rune-preview", 640, 360);
        window.hidden();
        window
    } else {
        video.window("rune", 800, 558)
    };
    let mut window = builder.resizable().high_pixel_density().build()?;
    if preview {
        window.set_minimum_size(160, 90)?;
    } else {
        window.set_minimum_size(480, 320)?;
    }
    let mut sizing = preview::Sizing::default();
    let mut canvas = window.into_canvas();
    let creator = canvas.texture_creator();
    let mut ui = ui::Ui::new(&creator)?;
    let mut events = sdl.event_pump()?;
    let mut p = Player {
        preview,
        volume: 0.8,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
    tx.send(args)?;
    let (found_tx, found_rx) = mpsc::channel::<(u64, Vec<PathBuf>)>();
    let mut scan = 0;
    let mut native = if preview {
        None
    } else {
        wayland::Receiver::new(&video, tx.clone())
    };
    if preview || native.is_some() {
        for t in [
            sdl3::event::EventType::DropFile,
            sdl3::event::EventType::DropText,
        ] {
            sdl3::EventSubsystem::set_event_enabled(t, false);
        }
    }
    let mut bus = if preview {
        None
    } else {
        mpris::Bus::new(tx.clone())
            .inspect_err(|e| eprintln!("MPRIS: {e}"))
            .ok()
    };
    if let Some(b) = &mut bus {
        b.sync(&p);
    }
    let mut actions = vec![];
    let mut motion = Instant::now();
    // The last press hit the picture, so the next one can complete a double click.
    let mut pressed_screen = false;
    let mut wheel = 0.;
    let mut fullscreen = false;
    // SDL keeps the screen awake from the start.
    video.enable_screen_saver();
    let mut awake = false;
    let mouse = sdl.mouse();
    let keyboard = sdl.keyboard();
    let mut drops = Drops::default();
    let mut frame = None;
    let mut tick = Instant::now();
    let mut interval = Duration::from_millis(16);
    let mut redraw = true;
    loop {
        let wait = if redraw {
            0
        } else if ui.animating(&p) {
            6
        } else if p.media.as_ref().is_some_and(|m| !m.paused) {
            interval
                .saturating_sub(tick.elapsed())
                .as_millis()
                .clamp(1, 6) as u32
        } else {
            if preview
                || p.document.as_ref().is_some_and(document::Document::loading)
                || p.picture.as_ref().is_some_and(picture::Picture::loading)
            {
                16
            } else {
                100
            }
        };
        let wait = p
            .picture
            .as_ref()
            .and_then(picture::Picture::wait_ms)
            .map_or(wait, |ms| wait.min(ms));
        let first = events.wait_event_timeout(wait);
        let mut clock_updated = false;
        let mut load = None;
        if let Some(service) = service {
            match service.poll() {
                preview::Request::Close => return Ok(()),
                preview::Request::Unchanged => (),
                preview::Request::Show { uri, token } => {
                    p.media = None;
                    p.picture = None;
                    p.document = None;
                    ui.picture = None;
                    p.files.clear();
                    p.menu = None;
                    p.drag = false;
                    frame = None;
                    redraw = true;
                    sizing.start(token);
                    if let Some(path) = preview::local_path(&uri) {
                        p.files.push(path);
                        load = Some((0, false));
                    } else {
                        p.error = "Preview unavailable".into();
                    }
                }
            }
        }
        if let Some(b) = &bus {
            b.drain(&mut actions);
        }
        for event in first.into_iter().chain(events.poll_iter()) {
            if !preview && let Some(paths) = drops.receive(&event) {
                tx.send(paths)?;
            }
            use Action::*;
            redraw |= p.drag || !matches!(event, Event::MouseMotion { .. });
            if matches!(
                event,
                Event::MouseMotion { .. }
                    | Event::MouseButtonDown { .. }
                    | Event::MouseButtonUp { .. }
                    | Event::MouseWheel { .. }
            ) {
                motion = Instant::now();
            }
            if !preview && native.is_none() {
                match &event {
                    Event::DropBegin { .. } => p.hover = true,
                    Event::DropComplete { .. } => p.hover = false,
                    _ => {}
                }
            }
            let action = match event {
                Event::Quit { .. }
                | Event::Window {
                    win_event: WindowEvent::CloseRequested,
                    ..
                } => Some(Quit),
                Event::KeyDown {
                    keycode: Some(K::Return | K::KpEnter | K::Return2),
                    repeat: false,
                    ..
                } if preview => Some(LaunchDefault),
                Event::KeyDown {
                    keycode: Some(K::Escape),
                    ..
                } if p.menu.is_some() => Some(Close),
                Event::KeyDown {
                    keycode: Some(k),
                    keymod,
                    repeat,
                    ..
                } if !repeat
                    || matches!(
                        k,
                        K::Left | K::Right | K::Up | K::Down | K::PageUp | K::PageDown
                    ) =>
                {
                    if let Some(doc) = p.document.as_mut() {
                        let h = canvas.window().size().1;
                        let step = if doc.content.pages > 0 {
                            1
                        } else {
                            document::Document::rows(h) as isize
                        };
                        match k {
                            K::PageDown | K::PageUp => {
                                doc.navigate(if k == K::PageDown { step } else { -step }, h);
                                None
                            }
                            K::Up | K::Down if !preview => {
                                doc.navigate(if k == K::Down { 1 } else { -1 }, h);
                                None
                            }
                            K::Up => Some(Select(2)),
                            K::Down => Some(Select(3)),
                            K::Left | K::P => Some(Prev),
                            K::Right | K::N => Some(Next),
                            K::Space if preview => Some(Quit),
                            K::Escape if !preview && p.full => Some(Full),
                            K::Escape | K::Q => Some(Quit),
                            K::O if !preview => Some(Open),
                            K::Return if !preview && p.files[p.index].is_dir() => Some(Expand),
                            K::F | K::F11 => Some(Full),
                            _ => None,
                        }
                    } else if let Some(pic) = p.picture.as_mut() {
                        match k {
                            K::I if !preview => Some(Info),
                            K::Escape if pic.info => Some(Info),
                            K::Escape if !preview && p.full => Some(Full),
                            K::Escape | K::Q => Some(Quit),
                            K::Space if preview => Some(Quit),
                            K::F | K::F11 => Some(Full),
                            K::Left | K::P => Some(Prev),
                            K::Right | K::N => Some(Next),
                            K::Up if preview => Some(Select(2)),
                            K::Down if preview => Some(Select(3)),
                            K::O if !preview => Some(Open),
                            K::_0 => {
                                pic.reset();
                                None
                            }
                            _ => None,
                        }
                    } else if preview {
                        match k {
                            K::Escape | K::Space => Some(Quit),
                            K::O | K::L | K::C | K::R => None,
                            // GtkDirectionType values used by Nautilus.
                            K::Up => Some(Select(2)),
                            K::Down => Some(Select(3)),
                            K::Left => Some(Prev),
                            K::Right => Some(Next),
                            _ => key(k, keymod, p.full),
                        }
                    } else {
                        key(k, keymod, p.full)
                    }
                }
                // Sideways scrolling.
                Event::MouseWheel { y: 0., .. } => None,
                Event::MouseWheel { y, .. } if p.document.is_some() => {
                    let doc = p.document.as_mut().unwrap();
                    let delta = wheel_rows(&mut wheel, -y);
                    doc.navigate(
                        if doc.content.pages > 0 {
                            delta.signum()
                        } else {
                            delta * 3
                        },
                        canvas.window().size().1,
                    );
                    None
                }
                Event::MouseWheel { y, .. } if p.picture.is_some() => {
                    let pic = p.picture.as_mut().unwrap();
                    let (w, h) = canvas.window().size();
                    let panel = ui.panel_width(w as f32);
                    if panel > 0. && ui.mouse.0 >= w as f32 - panel {
                        pic.scroll = (pic.scroll - y * 36.).clamp(0., pic.max_scroll(h as f32));
                    } else {
                        let old = pic.zoom;
                        pic.zoom = (old * 1.18_f32.powf(y)).clamp(1., 16.);
                        let r = pic.zoom / old;
                        let dx = ui.mouse.0 - (w as f32 - panel) * 0.5;
                        let dy = ui.mouse.1 - h as f32 * 0.5;
                        pic.offset = (dx + (pic.offset.0 - dx) * r, dy + (pic.offset.1 - dy) * r);
                        if pic.zoom == 1. {
                            pic.reset();
                        }
                    }
                    None
                }
                Event::MouseWheel { y, .. } if p.menu.is_some() => {
                    p.scroll = p
                        .scroll
                        .min(ui.max_scroll)
                        .saturating_add_signed(wheel_rows(&mut wheel, -y))
                        .min(ui.max_scroll);
                    None
                }
                Event::MouseWheel { y, .. } => {
                    Some(Volume(y as f64 * volume_step(keyboard.mod_state())))
                }
                Event::Window {
                    win_event: WindowEvent::MouseLeave,
                    ..
                } => {
                    ui.mouse = (-1., -1.);
                    None
                }
                Event::MouseMotion {
                    x, y, xrel, yrel, ..
                } => {
                    if let Some(pic) = &mut p.picture
                        && pic.dragging
                    {
                        pic.offset.0 += xrel;
                        pic.offset.1 += yrel;
                        redraw = true;
                    }
                    ui.mouse = (x, y);
                    None
                }
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    clicks,
                    ..
                } => {
                    ui.mouse = (x, y);
                    let hit = ui.hit();
                    let same = pressed_screen;
                    pressed_screen = hit == Some(Screen);
                    match hit {
                        None if p.picture.is_some() => {
                            let pic = p.picture.as_mut().unwrap();
                            let w = canvas.window().size().0 as f32;
                            if x < w - ui.panel_width(w) {
                                if clicks == 2 {
                                    pic.reset();
                                } else {
                                    pic.dragging = pic.zoom > 1.;
                                }
                            }
                            None
                        }
                        Some(Seek) => {
                            p.drag = true;
                            None
                        }
                        // The first click chose a menu row or closed the menu.
                        Some(Screen) if clicks == 2 && !same => None,
                        Some(Screen) if clicks == 2 => {
                            if let Some(m) = &mut p.media
                                && let Err(e) = m.toggle()
                            {
                                p.halt(e);
                            }
                            Some(Full)
                        }
                        // A double click must not open a second dialog.
                        Some(Open) if clicks > 1 => None,
                        a => a,
                    }
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    ..
                } if p.picture.is_some() => {
                    p.picture.as_mut().unwrap().dragging = false;
                    None
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } if p.drag => {
                    p.drag = false;
                    ui.mouse = (x, y);
                    Some(Seek)
                }
                _ => None,
            };
            if let Some(a) = action {
                actions.push(a);
            }
        }
        for action in actions.drain(..) {
            use Action::*;
            redraw = true;
            match action {
                Prev | Next | Select(_) if preview => {
                    let direction = match action {
                        Select(d) => d,
                        Prev => 4,
                        _ => 5,
                    };
                    if let Some(service) = service {
                        service.select(direction)?;
                    }
                }
                LaunchDefault => {
                    let Some(path) = p.files.first() else {
                        continue;
                    };
                    match preview::launch_default(path) {
                        Ok(()) => return Ok(()),
                        Err(e) => {
                            use sdl3::messagebox::{MessageBoxFlag, show_simple_message_box};
                            if show_simple_message_box(
                                MessageBoxFlag::ERROR,
                                "RUNE",
                                &format!("Не удалось открыть файл в приложении по умолчанию.\n{e}"),
                                canvas.window(),
                            )
                            .is_err()
                            {
                                eprintln!("{}: {e}", path.display());
                            }
                        }
                    }
                }
                Expand => {
                    scan += 1;
                    let (tx, id, path) = (found_tx.clone(), scan, p.files[p.index].clone());
                    std::thread::spawn(move || tx.send((id, queue::expand(vec![path]))));
                }
                Info => {
                    if let Some(pic) = &mut p.picture {
                        pic.info = !pic.info;
                        pic.scroll = 0.;
                    }
                }
                Play | Screen | Resume if p.picture.is_some() || p.document.is_some() => {}
                Raise => {
                    canvas.window_mut().raise();
                }
                Menu(menu)
                    if match menu {
                        crate::Menu::Queue => p.files.len() > 1,
                        _ => p.media.is_some(),
                    } =>
                {
                    p.menu = if p.menu == Some(menu) {
                        None
                    } else {
                        Some(menu)
                    };
                    wheel = 0.;
                    // Open the queue with the current file in view.
                    p.scroll = match menu {
                        crate::Menu::Queue => p.index.saturating_sub(3),
                        _ => 0,
                    };
                }
                Item(index) => {
                    p.menu = None;
                    load = Some((index, false));
                }
                Close => p.menu = None,
                Track(index) => {
                    if let Some(m) = &mut p.media
                        && let Err(e) = m.select(index)
                    {
                        eprintln!("{e}");
                    }
                    p.menu = None;
                }
                Rate(rate) => {
                    if let Some(m) = &mut p.media
                        && let Err(e) = m.seek_at(m.position, rate)
                    {
                        eprintln!("{e}");
                    }
                    p.menu = None;
                }
                Pause | Stop => {
                    if let Some(m) = &mut p.media {
                        let paused = if m.paused { Ok(()) } else { m.toggle() };
                        if action == Stop {
                            p.stopped = true;
                            let _ = m.seek(0);
                        }
                        if let Err(e) = paused {
                            p.halt(e);
                        }
                    }
                }
                Resume if p.media.as_ref().is_some_and(|m| !m.paused) => {}
                Quit => return Ok(()),
                Full => {
                    p.menu = None;
                    motion = Instant::now();
                    match canvas.window_mut().set_fullscreen(!p.full) {
                        Ok(()) => p.full = !p.full,
                        Err(e) => eprintln!("{e}"),
                    }
                }
                Open => {
                    let sender = tx.clone();
                    if let Err(e) = dialog::show_open_file_dialog(
                        &[],
                        None::<PathBuf>,
                        true,
                        canvas.window(),
                        Box::new(move |result, _| match result {
                            Ok(paths) => {
                                let _ = sender.send(paths);
                            }
                            Err(dialog::DialogError::Canceled) => {}
                            Err(e) => eprintln!("{e}"),
                        }),
                    ) {
                        eprintln!("{e}");
                    }
                }
                Play | Screen | Resume => {
                    p.stopped = false;
                    if let Some(m) = &mut p.media {
                        let ended = m.ended;
                        if let Err(e) = m.toggle() {
                            if ended {
                                // Files without seeking replay from a fresh start.
                                load = Some((p.index, false));
                            } else {
                                p.halt(e);
                            }
                        }
                    } else if !p.files.is_empty() {
                        load = Some((p.index, false))
                    }
                }
                Prev if !p.files.is_empty() => load = Some((p.index.saturating_sub(1), true)),
                Next if p.index + 1 < p.files.len() => load = Some((p.index + 1, false)),
                Volume(_) | Mute | Gain(_) => {
                    if let Gain(v) = action {
                        p.volume = v;
                        p.mute = false;
                    } else if let Volume(delta) = action {
                        p.volume = (p.volume + delta).clamp(0., 1.);
                        p.mute = false;
                    } else {
                        p.mute = !p.mute;
                    }
                    p.volume_changed = Some(Instant::now());
                    if let Some(m) = &p.media {
                        m.volume(p.gain());
                    }
                }
                Seek | Skip(_) | Position(_) => {
                    if let Some(m) = &mut p.media
                        && m.duration > 0
                    {
                        let t = if let Position(ms) = action {
                            if ms > m.duration {
                                continue;
                            }
                            ms
                        } else if let Skip(delta) = action {
                            m.position.saturating_add_signed(delta)
                        } else {
                            (ui.seek_fraction(canvas.window().size().0 as f32) * m.duration as f64)
                                as u64
                        };
                        let moved = t.min(m.duration) != m.position;
                        if let Err(e) = m.seek(t) {
                            eprintln!("{e}");
                        } else if let Skip(delta) = action
                            && moved
                        {
                            p.add_skip(delta);
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(n) = &mut native {
            let hover = n.poll();
            redraw |= hover != p.hover;
            p.hover = hover;
        }
        for paths in rx.try_iter() {
            if paths.is_empty() {
                continue;
            }
            scan += 1;
            if paths.len() > 1 && paths.iter().any(|path| path.is_dir()) {
                // A large folder must not freeze the window.
                let (tx, scan) = (found_tx.clone(), scan);
                std::thread::spawn(move || tx.send((scan, queue::expand(paths))));
            } else {
                p.files = paths;
                load = Some((0, false));
            }
        }
        for (id, paths) in found_rx.try_iter() {
            // Files opened during the scan take priority.
            if id != scan {
                continue;
            }
            if !paths.is_empty() {
                p.files = paths;
                load = Some((0, false));
            } else if let Some(doc) = &mut p.document {
                doc.content.label = "Нет медиафайлов".into();
                redraw = true;
            } else if p.media.is_none() {
                p.error = "! no media files found".into();
                redraw = true;
            }
        }
        // One broken file must not stop the rest of the queue.
        if load.is_none() {
            load = p.next_after_error();
        }
        if let Some((i, back)) = load {
            interval = Duration::from_millis(16);
            frame = None;
            ui.picture = None;
            wheel = 0.;
            p.load(i, back);
            redraw = true;
        }
        if let Some(m) = &mut p.media {
            let ended = m.ended;
            let revision = m.revision;
            match m.poll() {
                Ok(sample) => {
                    redraw |= ended != m.ended || revision != m.revision;
                    if let Some(sample) = sample {
                        if let Err(e) = media::upload(&creator, &mut frame, sample, m.turn()) {
                            p.fail(e);
                            frame = None;
                            redraw = true;
                            continue;
                        }
                        redraw = true;
                    }
                    if tick.elapsed() >= interval {
                        // Avoid repainting faster than the marker moves on long tracks.
                        interval = progress_interval(m.duration, canvas.output_size()?.0);
                        tick = Instant::now();
                        let prev = m.position;
                        m.clock();
                        clock_updated = true;
                        let height = canvas.window().size().1;
                        redraw |= prev != m.position && (!p.full || ui.bar_visible(height, p.drag));
                    }
                    if m.has_video || m.position > 0 {
                        p.back = false;
                    }
                    if m.ended && p.index + 1 < p.files.len() {
                        frame = None;
                        interval = Duration::from_millis(16);
                        p.load(p.index + 1, false);
                        redraw = true;
                    }
                }
                Err(e) => {
                    p.fail(e);
                    frame = None;
                    redraw = true;
                }
            }
        }
        if let Some(pic) = &mut p.picture {
            match pic.poll().and_then(|pixels| {
                if let Some(pixels) = pixels {
                    ui.upload_picture(&pixels)?;
                    redraw = true;
                }
                Ok(())
            }) {
                Ok(()) => (),
                Err(e) => {
                    pic.details = None;
                    p.fail(e);
                    redraw = true;
                }
            }
        }
        if let Some(doc) = &mut p.document {
            if let Some(mut content) = doc.poll() {
                ui.picture = None;
                if let Some(pixels) = content.pixels.take()
                    && let Err(e) = ui.upload_picture(&pixels)
                {
                    content.text = e.to_string();
                }
                doc.content = content;
                redraw = true;
            }
            let (w, h) = canvas.window().size();
            doc.layout(w, h);
        } else if p.picture.as_ref().is_none_or(|pic| pic.details.is_none()) {
            ui.picture = None;
        }
        if p.media.is_none() {
            frame = None;
        }
        // The compositor can change fullscreen without asking the player.
        let now = canvas.window().fullscreen_state() != FullscreenType::Off;
        if now != fullscreen {
            fullscreen = now;
            redraw |= p.full != now;
            p.full = now;
        }
        if preview {
            redraw |= sizing.update(canvas.window_mut(), &p, frame.as_ref())?;
        }
        let watching = p.media.as_ref().is_some_and(|m| m.has_video && !m.paused);
        if watching != awake {
            awake = watching;
            if awake {
                video.disable_screen_saver();
            } else {
                video.enable_screen_saver();
            }
        }
        let height = canvas.window().size().1;
        redraw |= ui.stale(height, p.drag);
        let visible = p.cursor_visible(motion.elapsed(), ui.bar_visible(height, p.drag));
        if mouse.is_cursor_showing() != visible {
            mouse.show_cursor(visible);
        }
        if (redraw || clock_updated)
            && let Some(b) = &mut bus
        {
            b.sync(&p);
        }
        redraw |= ui.theme.refresh() | ui.frame_due(&p);
        if redraw {
            ui.draw(&mut canvas, &p, frame.as_ref())?;
            redraw = false;
        }
    }
}

#[test]
#[ignore = "set RUNE_TEST_VIDEO to a seekable video at least one second long"]
fn playback() -> Result<()> {
    let path = PathBuf::from(std::env::var("RUNE_TEST_VIDEO")?);
    let sdl = sdl3::init()?;

    let mut canvas = sdl
        .video()?
        .window("test", 800, 558)
        .hidden()
        .build()?
        .into_canvas();
    let creator = canvas.texture_creator();
    let mut frame = None;
    let mut ui = ui::Ui::new(&creator)?;
    ui.draw(&mut canvas, &Player::default(), None)?;
    let mut m = Media::open(&path, 0.)?;
    let start = Instant::now();
    loop {
        if let Some(sample) = m.poll()? {
            media::upload(&creator, &mut frame, sample, m.turn())?;
            m.clock();
            if m.position > 100 {
                break;
            }
        }
        assert!(start.elapsed() < Duration::from_secs(8), "No video");
        std::thread::sleep(Duration::from_millis(5));
    }
    m.toggle()?;
    assert!(m.paused);
    m.seek(750)?;
    m.toggle()?;
    while !m.ended {
        if let Some(sample) = m.poll()? {
            media::upload(&creator, &mut frame, sample, m.turn())?;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "No EOS");
        std::thread::sleep(Duration::from_millis(5));
    }
    m.toggle()?;
    assert!(!m.paused && !m.ended);
    let mut p = Player {
        full: true,
        media: Some(m),
        ..Default::default()
    };
    ui.mouse = (400., 210.);
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    ui.mouse = (400., 499.);
    assert!(matches!(ui.hit(), Some(Action::Screen)));
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    assert!(matches!(ui.hit(), Some(Action::Seek)));
    ui.mouse = (400., 210.);
    p.drag = true;
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    ui.mouse = (400., 499.);
    assert!(matches!(ui.hit(), Some(Action::Seek)));
    p.drag = false;
    ui.mouse = (400., 210.);
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    ui.mouse = (400., 499.);
    assert!(matches!(ui.hit(), Some(Action::Screen)));
    let idle = Duration::from_secs(3);
    assert!(!p.cursor_visible(idle, false));
    assert!(p.cursor_visible(Duration::ZERO, false));
    assert!(p.cursor_visible(idle, true));
    p.menu = Some(Menu::Rate);
    assert!(p.cursor_visible(idle, false));
    ui.mouse = (620., 265.);
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    assert!(matches!(ui.hit(), Some(Action::Rate(0.5))));
    p.menu = Some(Menu::Tracks);
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    p.preview = true;
    p.menu = None;
    p.full = false;
    ui.mouse = (400., 200.);
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    ui.mouse = (400., 544.);
    assert!(matches!(ui.hit(), Some(Action::Screen)));
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    assert!(matches!(ui.hit(), Some(Action::Seek)));
    ui.mouse = (31., 523.);
    assert!(matches!(ui.hit(), Some(Action::Play)));
    p.preview = false;
    p.hover = true;
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    assert!(ui.hit().is_none());
    Ok(())
}

#[test]
fn open_button() -> Result<()> {
    sdl3::hint::set("SDL_VIDEO_DRIVER", "dummy");
    let sdl = sdl3::init()?;
    let mut canvas = sdl.video()?.window("test", 480, 320).build()?.into_canvas();
    let creator = canvas.texture_creator();
    let mut ui = ui::Ui::new(&creator)?;
    let p = Player::default();
    ui.draw(&mut canvas, &p, None)?;
    assert!(!ui.stale(320, false));
    ui.mouse = (20., 20.);
    assert!(ui.hit().is_none());
    assert!(!ui.stale(320, false));
    ui.mouse = (240., 189.);
    assert!(matches!(ui.hit(), Some(Action::Open)));
    assert!(ui.stale(320, false));
    ui.draw(&mut canvas, &p, None)?;
    assert!(!ui.stale(320, false));
    Ok(())
}

#[test]
fn skips_add_up() {
    let mut p = Player::default();
    let sum = |p: &Player| p.skipped.unwrap().0;
    p.add_skip(5000);
    p.add_skip(5000);
    p.add_skip(5000);
    assert_eq!(sum(&p), 15000);
    p.add_skip(-5000);
    assert_eq!(sum(&p), -5000);
    p.skipped = Some((-5000, Instant::now() - Duration::from_secs(2)));
    p.add_skip(-5000);
    assert_eq!(sum(&p), -5000);
}

#[test]
fn broken_files_keep_direction() {
    assert_eq!(after_broken(1, 3, false), Some((2, false)));
    assert_eq!(after_broken(1, 3, true), Some((0, true)));
    assert_eq!(after_broken(0, 3, true), Some((1, false)));
    assert_eq!(after_broken(2, 3, false), None);
}

#[test]
fn failed_command_stays() {
    let mut p = Player {
        files: vec!["a".into(), "b".into()],
        ..Default::default()
    };
    p.fail("broken".into());
    assert_eq!(p.next_after_error(), Some((1, false)));
    p.halt("cannot pause".into());
    assert_eq!(p.next_after_error(), None);
}

#[test]
fn touchpad_rows() {
    let mut rest = 0.;
    let rows: isize = (0..16).map(|_| wheel_rows(&mut rest, 0.25)).sum();
    assert_eq!(rows, 4);
    assert_eq!(wheel_rows(&mut rest, 0.75), 0);
    assert_eq!(wheel_rows(&mut rest, -1.), -1);
}

#[test]
fn shift_volume() {
    let up = |mods| match key(K::Up, mods, false) {
        Some(Action::Volume(v)) => v,
        _ => 0.,
    };
    assert_eq!(up(Mod::NOMOD), 0.05);
    assert_eq!(up(Mod::RSHIFTMOD | Mod::NUMMOD), 0.01);
}

#[test]
fn short_clips_refresh_at_frame_rate() {
    assert_eq!(progress_interval(5000, 900), Duration::from_millis(16));
    assert_eq!(progress_interval(270000, 900), Duration::from_millis(100));
}

#[test]
#[ignore = "set RUNE_TEST_AUDIO to an audio file and RUNE_EXPECT_COVER to 1 or 0"]
fn audio_cover() -> Result<()> {
    let path = PathBuf::from(std::env::var("RUNE_TEST_AUDIO")?);
    let expected = std::env::var("RUNE_EXPECT_COVER")? == "1";
    let mut m = Media::open(&path, 0.)?;
    let start = Instant::now();
    let mut received = false;
    while start.elapsed() < Duration::from_secs(4) && !m.ended {
        if let Some(sample) = m.poll()? {
            let info = gst_video::VideoInfo::from_caps(sample.caps().unwrap())?;
            assert_eq!(info.format(), gst_video::VideoFormat::I420);
            assert!(!m.has_video);
            received = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    assert_eq!(received, expected);
    Ok(())
}

#[test]
#[ignore = "set RUNE_TEST_AUDIO and RUNE_EXPECT_COVER to 1 or 0"]
fn audio_preview() -> Result<()> {
    sdl3::hint::set("SDL_VIDEO_DRIVER", "dummy");
    let sdl = sdl3::init()?;
    let mut canvas = sdl.video()?.window("test", 536, 196).build()?.into_canvas();
    let creator = canvas.texture_creator();
    let mut ui = ui::Ui::new(&creator)?;
    let mut p = Player {
        preview: true,
        files: vec![std::env::var("RUNE_TEST_AUDIO")?.into()],
        ..Default::default()
    };
    p.load(0, false);
    let mut frame = None;
    let start = Instant::now();
    let cover = std::env::var("RUNE_EXPECT_COVER")? == "1";
    let m = p.media.as_mut().unwrap();
    loop {
        if let Some(sample) = m.poll()? {
            media::upload(&creator, &mut frame, sample, m.turn())?;
        }
        m.clock();
        if !m.loading() && frame.is_some() == cover && m.duration > 0 {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "audio preview did not load"
        );
        std::thread::sleep(Duration::from_millis(8));
    }
    assert!(!m.has_video);
    ui.settle(&p, canvas.window().size().1);
    ui.draw(&mut canvas, &p, frame.as_ref())?;
    ui.mouse = (217., 120.);
    assert!(matches!(ui.hit(), Some(Action::Play)));
    ui.mouse = (358., 155.);
    assert!(matches!(ui.hit(), Some(Action::Seek)));
    assert!((ui.seek_fraction(536.) - 0.5).abs() < 0.01);
    Ok(())
}

#[test]
#[ignore = "uses SDL, run separately with --test-threads=1"]
fn picture_controls() -> Result<()> {
    sdl3::hint::set("SDL_VIDEO_DRIVER", "dummy");
    let sdl = sdl3::init()?;
    let mut canvas = sdl.video()?.window("test", 820, 550).build()?.into_canvas();
    let creator = canvas.texture_creator();
    let mut ui = ui::Ui::new(&creator)?;
    let mut p = Player {
        files: vec![PathBuf::from("docs/play.png")],
        ..Default::default()
    };
    p.load(0, false);
    let pic = p.picture.as_mut().unwrap();
    let start = Instant::now();
    loop {
        if let Some(pixels) = pic.poll()? {
            ui.upload_picture(&pixels)?;
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(8));
    }
    for (preview, info) in [(false, false), (false, true), (true, false)] {
        p.preview = preview;
        p.picture.as_mut().unwrap().info = info;
        ui.draw(&mut canvas, &p, None)?;
        ui.mouse = (757., 24.);
        assert!(ui.hit() == if preview { None } else { Some(Action::Info) });
        ui.mouse = (796., 24.);
        assert!(ui.hit() == if preview { None } else { Some(Action::Quit) });
        ui.mouse = (400., 530.);
        assert!(ui.hit().is_none());
    }
    Ok(())
}

#[test]
#[ignore = "set RUNE_TEST_GIF and RUNE_GIF_FRAMES for a looping animation"]
fn gif_playback() -> Result<()> {
    sdl3::hint::set("SDL_VIDEO_DRIVER", "dummy");
    let sdl = sdl3::init()?;
    let mut canvas = sdl.video()?.window("test", 960, 432).build()?.into_canvas();
    let creator = canvas.texture_creator();
    let mut ui = ui::Ui::new(&creator)?;
    let count = std::env::var("RUNE_GIF_FRAMES")?.parse::<usize>()?;
    let mut p = Player {
        files: vec![std::env::var("RUNE_TEST_GIF")?.into()],
        ..Default::default()
    };
    for preview in [true, false] {
        p.preview = preview;
        p.load(0, false);
        let start = Instant::now();
        let mut first = None;
        let mut changed = false;
        for i in 0..=count {
            let pic = p.picture.as_mut().unwrap();
            let pixels = loop {
                if let Some(frame) = pic.poll()? {
                    break frame;
                }
                assert!(start.elapsed() < Duration::from_secs(60));
                std::thread::sleep(Duration::from_millis(pic.wait_ms().unwrap_or(1) as u64));
            };
            assert!(!pic.loading());
            ui.upload_picture(&pixels)?;
            ui.draw(&mut canvas, &p, None)?;
            if i == 0 {
                first = Some(pixels);
            } else if i == count {
                assert!(first.as_ref() == Some(&pixels));
            } else {
                changed |= first.as_ref() != Some(&pixels);
            }
        }
        assert!(changed);
        eprintln!("preview={preview}: {count} frames in {:?}", start.elapsed());
    }
    Ok(())
}
