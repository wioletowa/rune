use crate::Result;
use gst::{ClockTime, MessageView, State, prelude::*};
use gst_video::{VideoFrameRef, VideoInfo, prelude::*};
use sdl3::{
    render::{Texture, TextureCreator},
    sys::{pixels::*, properties::*, render::*},
    video::WindowContext,
};
use std::{path::Path, sync::mpsc};

pub struct Track {
    id: String,
    pub kind: gst::StreamType,
    pub label: String,
    pub selected: bool,
}
impl Track {
    fn new(stream: gst::Stream) -> Option<Self> {
        let id = stream.stream_id()?.to_string();
        let kind = stream.stream_type();
        let tags = stream.tags().unwrap_or_default();
        let lang = tags
            .get::<gst::tags::LanguageName>()
            .map(|v| v.get().to_string())
            .or_else(|| {
                tags.get::<gst::tags::LanguageCode>()
                    .map(|v| v.get().to_string())
            });
        let title = tags.get::<gst::tags::Title>().map(|v| v.get().to_string());
        let label = [lang, title]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" / ");
        Some(Self {
            id,
            kind,
            label,
            selected: false,
        })
    }
}

#[derive(Default)]
pub struct Metadata {
    pub title: String,
    pub artist: String,
    pub album: String,
}
impl Metadata {
    fn read(&mut self, tags: &gst::TagList) {
        if let Some(t) = tags.get::<gst::tags::Title>() {
            self.title = t.get().into();
        }
        if let Some(t) = tags.get::<gst::tags::Artist>() {
            self.artist = t.get().into();
        }
        if let Some(t) = tags.get::<gst::tags::Album>() {
            self.album = t.get().into();
        }
    }
}
/// How to show a picture: a clockwise angle, applied after a horizontal flip.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Turn {
    pub angle: u16,
    pub flip: bool,
}
impl Turn {
    /// Read an `image-orientation` tag, such as `rotate-90` or `flip-rotate-90`.
    fn parse(tag: &str) -> Self {
        let flip = tag.starts_with("flip-");
        let angle = tag
            .rsplit('-')
            .next()
            .and_then(|a| a.parse().ok())
            .filter(|a| [90, 180, 270].contains(a))
            .unwrap_or(0);
        Self { angle, flip }
    }
    pub fn sideways(self) -> bool {
        self.angle % 180 == 90
    }
}
pub struct Media {
    /// Tags of the whole file, and tags of its separate tracks.
    file_tags: Metadata,
    track_tags: Metadata,
    /// OGG has no tags for the whole file.
    ogg: bool,
    pub art: Option<tempfile::NamedTempFile>,
    turn: Turn,
    pub tracks: Vec<Track>,
    pub rate: f64,
    pub revision: u64,
    pub seeks: u64,

    player: gst::Element,
    sink: gst_app::AppSink,
    bus: gst::Bus,
    cover: Option<mpsc::Receiver<gst::Sample>>,
    cover_pending: bool,
    pub has_video: bool,
    pub paused: bool,
    pub ended: bool,
    pub duration: u64,
    pub position: u64,
}

/// Convert the volume shown to the user into a sample multiplier. Hearing is
/// not linear, so use the cubic scale of PulseAudio and PipeWire mixers.
fn amplitude(volume: f64) -> f64 {
    volume.powi(3)
}

/// Decode H.264 and HEVC in software when possible. NVDEC wakes the discrete
/// GPU of a laptop, which delays the first frame by half a second. VA-API
/// shows a green first frame in files with B-frames. Both remain as fallbacks.
fn prefer_software() {
    use gst::prelude::PluginFeatureExtManual;
    for name in ["avdec_h264", "avdec_h265"] {
        if let Some(decoder) = gst::ElementFactory::find(name) {
            decoder.set_rank(gst::Rank::PRIMARY + 2);
        }
    }
}

/// Rotate a video that has subtitles before they are drawn into the picture.
/// Runs on the first buffer that leaves `pad`. Other videos are rotated on the
/// GPU, which costs less.
fn turn_before_subtitles(pad: &gst::Pad) -> Result<()> {
    use gst::event::{StreamCollection, Tag};
    let turned = (0..)
        .map_while(|i| pad.sticky_event::<Tag>(i))
        .filter_map(|e| {
            let tag = e.tag().get::<gst::tags::ImageOrientation>()?;
            Some(Turn::parse(tag.get()))
        })
        .last()
        .is_some_and(|t| t != Turn::default());
    let subtitles = pad.sticky_event::<StreamCollection>(0).is_some_and(|e| {
        e.stream_collection()
            .iter()
            .any(|s| s.stream_type() == gst::StreamType::TEXT)
    });
    // The CPU cannot read frames that stay in GPU memory.
    let readable = pad.current_caps().is_some_and(|c| {
        c.features(0)
            .is_none_or(|f| f.contains(gst::CAPS_FEATURE_MEMORY_SYSTEM_MEMORY))
    });
    if !turned || !subtitles || !readable {
        return Ok(());
    }
    let next = pad.peer().ok_or("Video is not linked")?;
    let bin = pad
        .parent_element()
        .and_then(|e| e.parent())
        .and_downcast::<gst::Bin>()
        .ok_or("Missing video bin")?;
    let convert = gst::ElementFactory::make("videoconvert").build()?;
    // It also replaces the orientation tag, so the picture is not turned twice.
    let flip = gst::ElementFactory::make("videoflip")
        .property_from_str("video-direction", "auto")
        .build()?;
    bin.add_many([&convert, &flip])?;
    convert.link(&flip)?;
    pad.unlink(&next)?;
    pad.link(&convert.static_pad("sink").ok_or("Missing pad")?)?;
    flip.static_pad("src").ok_or("Missing pad")?.link(&next)?;
    flip.sync_state_with_parent()?;
    convert.sync_state_with_parent()?;
    Ok(())
}

impl Media {
    pub fn open(path: &Path, volume: f64) -> Result<Self> {
        gst::init()?;
        prefer_software();
        if gst::ElementFactory::find("dav1ddec").is_none() {
            gstdav1d::plugin_register_static()?;
        }
        let uri = gst::glib::filename_to_uri(path.canonicalize()?, None)?;
        let sink = gst_app::AppSink::builder()
            .caps(
                &gst::Caps::builder("video/x-raw")
                    .field("format", "I420")
                    .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                    .build(),
            )
            .max_buffers(2)
            .drop(true)
            .build();
        let player = gst::ElementFactory::make("playbin3")
            .property("uri", uri)
            .property("video-sink", &sink)
            .property("volume", amplitude(volume))
            .build()?;
        if let Ok(filter) = gst::ElementFactory::make("scaletempo").build() {
            player.set_property("audio-filter", filter);
        }
        // playbin3 has no property for a filter in front of the subtitles, so
        // find its first video converter by name.
        player
            .downcast_ref::<gst::Bin>()
            .ok_or("Invalid player")?
            .connect_deep_element_added(|_, _, element| {
                if element.name() == "vdconv"
                    && let Some(pad) = element.static_pad("src")
                {
                    let mask = gst::PadProbeType::BLOCK | gst::PadProbeType::BUFFER;
                    pad.add_probe(mask, |pad, _| {
                        if let Err(e) = turn_before_subtitles(pad) {
                            eprintln!("Rotation: {e}");
                        }
                        gst::PadProbeReturn::Remove
                    });
                }
            });
        #[cfg(test)]
        player.set_property(
            "audio-sink",
            gst::ElementFactory::make("fakesink")
                .property("sync", true)
                .build()?,
        );
        let bus = player.bus().ok_or("Missing GStreamer bus")?;
        let media = Self {
            file_tags: Metadata::default(),
            track_tags: Metadata::default(),
            ogg: false,
            art: None,
            turn: Turn::default(),
            tracks: vec![],
            rate: 1.0,
            revision: 0,
            seeks: 0,
            player,
            sink,
            bus,
            cover: None,
            cover_pending: false,
            has_video: false,
            paused: false,
            ended: false,
            duration: 0,
            position: 0,
        };
        media.player.set_state(State::Playing)?;
        Ok(media)
    }

    pub fn volume(&self, v: f64) {
        self.player.set_property("volume", amplitude(v));
    }
    pub fn toggle(&mut self) -> Result<()> {
        if self.ended {
            self.seek(0)?;
        }
        self.player.set_state(if self.paused {
            State::Playing
        } else {
            State::Paused
        })?;
        self.paused = !self.paused;
        Ok(())
    }
    pub fn seek(&mut self, ms: u64) -> Result<()> {
        self.seek_at(ms, self.rate)
    }
    pub fn seek_at(&mut self, ms: u64, rate: f64) -> Result<()> {
        if !(0.5..=2.0).contains(&rate) {
            return Err("Rate outside 0.5–2.0".into());
        }
        // Streamed recordings do not store their duration, and GStreamer may
        // report one that playback has already passed.
        let target = if self.duration == 0 || self.position > self.duration {
            ms
        } else {
            ms.min(self.duration - 1)
        };
        self.player.seek(
            rate,
            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
            gst::SeekType::Set,
            ClockTime::from_mseconds(target),
            gst::SeekType::None,
            ClockTime::NONE,
        )?;
        self.ended = false;
        self.rate = rate;
        self.seeks += 1;
        self.position = target;
        Ok(())
    }
    pub fn select(&mut self, index: Option<usize>) -> Result<()> {
        let kind = match index {
            Some(i) => self.tracks.get(i).ok_or("Unknown stream")?.kind,
            None => gst::StreamType::TEXT,
        };
        let ids = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                if t.kind == kind {
                    Some(*i) == index
                } else {
                    t.selected
                }
            })
            .map(|(_, t)| t.id.as_str())
            .collect::<Vec<_>>();
        if ids.is_empty() || !self.player.send_event(gst::event::SelectStreams::new(ids)) {
            return Err("Cannot select stream".into());
        }
        Ok(())
    }
    /// Title, artist and album. OGG and some audio files keep them in a track,
    /// but in other videos the tags of a track describe only that track.
    pub fn tags(&self) -> [&str; 3] {
        let video = self.has_video || self.tracks.iter().any(|t| t.kind == gst::StreamType::VIDEO);
        let (file, track) = (&self.file_tags, &self.track_tags);
        [
            (&file.title, &track.title),
            (&file.artist, &track.artist),
            (&file.album, &track.album),
        ]
        .map(|(file, track)| {
            if file.is_empty() && (self.ogg || !video) {
                track.as_str()
            } else {
                file.as_str()
            }
        })
    }
    /// Rotation of the video. Covers are shown as they are.
    pub fn turn(&self) -> Turn {
        if self.has_video {
            self.turn
        } else {
            Turn::default()
        }
    }
    fn read_tags(&mut self, tags: gst::TagList) {
        if tags.scope() == gst::TagScope::Global {
            self.file_tags.read(&tags);
        } else {
            self.track_tags.read(&tags);
        }
        if let Some(t) = tags.get::<gst::tags::ContainerFormat>() {
            self.ogg = t.get() == "Ogg";
        }
        if let Some(t) = tags.get::<gst::tags::ImageOrientation>() {
            self.turn = Turn::parse(t.get());
        }
        self.revision += 1;
        if self.has_video || self.cover.is_some() {
            return;
        }
        let Some(image) = tags
            .get::<gst::tags::Image>()
            .map(|v| v.get())
            .or_else(|| tags.get::<gst::tags::PreviewImage>().map(|v| v.get()))
        else {
            return;
        };
        if let Some(data) = image.buffer().and_then(|b| b.map_readable().ok())
            && data.len() <= 16 * 1024 * 1024
        {
            use std::io::Write;
            let ext = if data.starts_with(b"\x89PNG") {
                ".png"
            } else {
                ".jpg"
            };
            // Widgets outside the Flatpak sandbox cannot read its /tmp.
            let dir = std::env::var_os("XDG_CACHE_HOME")
                .filter(|_| crate::sandboxed())
                .map_or_else(std::env::temp_dir, Into::into);
            if let Ok(mut file) = tempfile::Builder::new()
                .prefix("rune-")
                .suffix(ext)
                .tempfile_in(dir)
                && file.write_all(&data).is_ok()
            {
                self.art = Some(file);
            }
        }
        let (tx, rx) = mpsc::channel();
        self.cover = Some(rx);
        self.cover_pending = true;
        // Keep image decoding off the input thread. A track change drops the
        // receiver, so a late cover cannot overwrite the next track.
        std::thread::spawn(move || match decode_cover(&image) {
            Ok(sample) => {
                let _ = tx.send(sample);
            }
            Err(e) => eprintln!("Cover: {e}"),
        });
    }
    pub fn poll(&mut self) -> Result<Option<gst::Sample>> {
        while let Some(msg) = self.bus.pop() {
            match msg.view() {
                MessageView::Error(e) => return Err(e.error().into()),
                MessageView::Tag(tag) => self.read_tags(tag.tags()),
                MessageView::StreamsSelected(msg) => {
                    let ids = msg
                        .streams()
                        .filter_map(|s| s.stream_id())
                        .collect::<Vec<_>>();
                    self.tracks = msg
                        .stream_collection()
                        .iter()
                        .filter_map(Track::new)
                        .collect();
                    for t in &mut self.tracks {
                        t.selected = ids.iter().any(|id| id.as_str() == t.id);
                    }
                    self.revision += 1;
                }
                MessageView::Eos(_) => {
                    self.player.set_state(State::Paused)?;
                    self.paused = true;
                    self.ended = true;
                    self.position = self.duration;
                }
                MessageView::DurationChanged(_) | MessageView::AsyncDone(_) => {
                    if let Some(t) = self.player.query_duration::<ClockTime>() {
                        self.duration = t.mseconds();
                    }
                }
                _ => {}
            }
        }
        let video = if self.paused {
            self.sink.try_pull_preroll(ClockTime::ZERO)
        } else {
            self.sink.try_pull_sample(ClockTime::ZERO)
        };
        if video.is_some() {
            self.has_video = true;
            self.cover = None;
            self.cover_pending = false;
        }
        if video.is_none()
            && self.cover_pending
            && let Some(cover) = &self.cover
        {
            match cover.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                result => {
                    self.cover_pending = false;
                    self.revision += 1;
                    return Ok(result.ok());
                }
            }
        }
        Ok(video)
    }
    /// Whether a first picture is still expected. Until the tracks are known,
    /// the file may turn out to be a video.
    pub fn loading(&self) -> bool {
        !self.has_video
            && (self.cover_pending
                || self.tracks.is_empty()
                || self.tracks.iter().any(|t| t.kind == gst::StreamType::VIDEO))
    }
    pub fn clock(&mut self) {
        if self.ended {
            return;
        }
        if let Some(t) = self.player.query_position::<ClockTime>() {
            self.position = t.mseconds();
        }
        if self.duration == 0
            && let Some(t) = self.player.query_duration::<ClockTime>()
        {
            self.duration = t.mseconds();
        }
    }
}
impl Drop for Media {
    fn drop(&mut self) {
        let _ = self.player.set_state(State::Null);
    }
}

fn decode_cover(image: &gst::Sample) -> Result<gst::Sample> {
    let pipeline = gst::parse::launch(concat!(
        "appsrc name=input ! decodebin ! videoconvert ! videoscale ! ",
        "video/x-raw,format=I420,width=[1,1024],height=[1,1024],pixel-aspect-ratio=1/1 ! ",
        "appsink name=output sync=false max-buffers=1"
    ))?
    .downcast::<gst::Pipeline>()
    .map_err(|_| "Missing image pipeline")?;
    let input = pipeline
        .by_name("input")
        .ok_or("Missing source")?
        .downcast::<gst_app::AppSrc>()
        .map_err(|_| "Invalid source")?;
    let output = pipeline
        .by_name("output")
        .ok_or("Missing sink")?
        .downcast::<gst_app::AppSink>()
        .map_err(|_| "Invalid sink")?;
    let result = (|| -> Result<_> {
        pipeline.set_state(State::Playing)?;
        input.push_sample(image)?;
        input.end_of_stream()?;
        output
            .try_pull_sample(ClockTime::from_seconds(3))
            .ok_or_else(|| "Image decode failed".into())
    })();
    pipeline.set_state(State::Null)?;
    result
}

pub struct Frame<'a> {
    pub texture: Texture<'a>,
    pub w: u32,
    pub h: u32,
    pub turn: Turn,
    space: SDL_Colorspace,
}

/// SDL assumes BT.601 unless told otherwise, while HD video uses BT.709.
fn colorspace(info: &VideoInfo) -> SDL_Colorspace {
    use gst_video::{VideoColorMatrix as M, VideoColorRange as R};
    let color = info.colorimetry();
    SDL_DEFINE_COLORSPACE(
        SDL_COLOR_TYPE_YCBCR,
        if color.range() == R::Range0_255 {
            SDL_COLOR_RANGE_FULL
        } else {
            SDL_COLOR_RANGE_LIMITED
        },
        SDL_COLOR_PRIMARIES_BT709,
        SDL_TRANSFER_CHARACTERISTICS_BT709,
        match color.matrix() {
            M::Bt709 => SDL_MATRIX_COEFFICIENTS_BT709,
            M::Bt2020 => SDL_MATRIX_COEFFICIENTS_BT2020_NCL,
            _ => SDL_MATRIX_COEFFICIENTS_BT601,
        },
        SDL_CHROMA_LOCATION_LEFT,
    )
}

/// The safe wrapper cannot set a colorspace.
fn yuv_texture(
    creator: &TextureCreator<WindowContext>,
    space: SDL_Colorspace,
    (w, h): (u32, u32),
) -> Result<Texture<'_>> {
    // SAFETY: the renderer outlives `creator`, and the returned texture borrows
    // `creator`. The properties are destroyed after their only use.
    unsafe {
        let props = SDL_CreateProperties();
        for (name, value) in [
            (SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER, space.0 as i64),
            (
                SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
                SDL_PIXELFORMAT_IYUV.0 as i64,
            ),
            (
                SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                SDL_TEXTUREACCESS_STREAMING.0 as i64,
            ),
            (SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, w as i64),
            (SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, h as i64),
        ] {
            SDL_SetNumberProperty(props, name, value);
        }
        let texture = SDL_CreateTextureWithProperties(creator.raw(), props);
        SDL_DestroyProperties(props);
        if texture.is_null() {
            return Err(sdl3::get_error().into());
        }
        Ok(creator.raw_create_texture(texture))
    }
}

pub fn upload<'a>(
    creator: &'a TextureCreator<WindowContext>,
    frame: &mut Option<Frame<'a>>,
    sample: gst::Sample,
    turn: Turn,
) -> Result<()> {
    let info = VideoInfo::from_caps(sample.caps().ok_or("Missing video format")?)?;
    let data =
        VideoFrameRef::from_buffer_ref_readable(sample.buffer().ok_or("Empty frame")?, &info)?;
    let (w, h) = (info.width(), info.height());
    // SDL's planar texture API requires even dimensions. Crop padding when displaying.
    let (tw, th) = (w.next_multiple_of(2), h.next_multiple_of(2));
    let space = colorspace(&info);
    if frame
        .as_ref()
        .is_none_or(|f| (f.w, f.h, f.space) != (w, h, space))
    {
        *frame = Some(Frame {
            texture: yuv_texture(creator, space, (tw, th))?,
            w,
            h,
            turn,
            space,
        });
    }
    let frame = frame.as_mut().unwrap();
    frame.turn = turn;
    let stride = data.plane_stride();
    let (y, u, v) = (
        data.plane_data(0)?,
        data.plane_data(1)?,
        data.plane_data(2)?,
    );
    let pitch = usize::try_from(stride[0])?;
    let mut padded;
    let y = if h != th {
        padded = y.to_vec();
        padded.resize(th as usize * pitch, 16);
        &padded[..]
    } else {
        y
    };
    let (du, dv) = (stride[1] as usize, stride[2] as usize);
    if let Err(e) = frame.texture.update_yuv(None, y, pitch, u, du, v, dv) {
        if info.colorimetry().matrix() != gst_video::VideoColorMatrix::Bt2020 {
            return Err(e.into());
        }
        // SDL cannot convert BT.2020 without a GPU. BT.709 is close enough.
        // The frame keeps its own colorspace, so this happens only once.
        frame.texture = yuv_texture(creator, SDL_COLORSPACE_BT709_LIMITED, (tw, th))?;
        frame.texture.update_yuv(None, y, pitch, u, du, v, dv)?;
    }
    Ok(())
}

#[test]
#[ignore = "set RUNE_TEST_MKV to a video with two audio tracks and subtitles"]
fn switch_tracks() -> Result<()> {
    use gst::StreamType as S;
    fn wait(m: &mut Media, ready: impl Fn(&Media) -> bool) -> Result<()> {
        let start = std::time::Instant::now();
        while !ready(m) {
            m.poll()?;
            m.clock();
            assert!(
                start.elapsed().as_secs() < 3,
                "Timed out at {}ms",
                m.position
            );
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        Ok(())
    }
    let path = std::env::var("RUNE_TEST_MKV")?;
    let mut m = Media::open(Path::new(&path), 0.)?;
    wait(&mut m, |m| m.position > 100 && !m.tracks.is_empty())?;
    let audio = m
        .tracks
        .iter()
        .position(|t| t.kind == S::AUDIO && !t.selected)
        .unwrap();
    let sub = m.tracks.iter().position(|t| t.kind == S::TEXT).unwrap();
    m.select(Some(audio))?;
    wait(&mut m, |m| m.tracks[audio].selected)?;
    m.select(None)?;
    wait(&mut m, |m| !m.tracks[sub].selected)?;
    m.select(Some(sub))?;
    wait(&mut m, |m| m.tracks[sub].selected)?;
    assert!(m.tracks[audio].selected);
    m.seek_at(1000, 1.5)?;
    wait(&mut m, |m| m.position > 1100)?;
    let start = m.position;
    std::thread::sleep(std::time::Duration::from_millis(400));
    m.clock();
    assert!((500..750).contains(&(m.position - start)));
    Ok(())
}

#[test]
#[ignore = "set RUNE_TEST_ROTATED to a landscape video with subtitles and a rotation of 90 or 270"]
fn rotated_subtitles() -> Result<()> {
    let path = std::env::var("RUNE_TEST_ROTATED")?;
    let mut m = Media::open(Path::new(&path), 0.)?;
    let start = std::time::Instant::now();
    loop {
        if let Some(sample) = m.poll()? {
            let info = VideoInfo::from_caps(sample.caps().unwrap())?;
            // Already upright, so the subtitles are too.
            assert!(info.height() > info.width());
            assert_eq!(m.turn(), Turn::default());
            return Ok(());
        }
        assert!(start.elapsed().as_secs() < 5, "No video");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
#[ignore = "set RUNE_TEST_OGV to an OGG video with a title"]
fn ogg_title() -> Result<()> {
    let path = std::env::var("RUNE_TEST_OGV")?;
    let mut m = Media::open(Path::new(&path), 0.)?;
    let start = std::time::Instant::now();
    while !m.has_video || m.tags()[0].is_empty() {
        m.poll()?;
        assert!(start.elapsed().as_secs() < 5, "No title");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(())
}

#[test]
fn orientation_tags() {
    let turn = |angle, flip| Turn { angle, flip };
    assert_eq!(Turn::parse("rotate-0"), turn(0, false));
    assert_eq!(Turn::parse("rotate-90"), turn(90, false));
    assert_eq!(Turn::parse("flip-rotate-0"), turn(0, true));
    assert_eq!(Turn::parse("flip-rotate-90"), turn(90, true));
    assert_eq!(Turn::parse("unknown"), Turn::default());
}

#[test]
fn cubic_volume() {
    assert_eq!(amplitude(0.), 0.);
    assert_eq!(amplitude(0.5), 0.125);
    assert_eq!(amplitude(1.), 1.);
}
