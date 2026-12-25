//! Rune flash cards (`.runecard`).
//!
//! A flash card is a gift: card art in layers, the settings of its holographic scene and
//! an optional access key. Cards without a key are for viewing only.
//!
//! The renderer is a CPU port of the fragment shader of holo-card-3d
//! (https://github.com/deepslit/holo-card-3d, MIT license): parallax layers, a ray-marched
//! subject that can break out of the frame, starburst foil, quicksand streams and sequins,
//! a glass sweep, glints, orbiting lights and a card edge with thickness. It draws into a
//! transparent, premultiplied RGBA buffer with a soft contact shadow.
//!
//! File layout: `RUNECARD`, format (u32 LE), header length (u32 LE), the JSON header,
//! then the layer images (WebP, PNG or JPEG) back to back. The header lists each layer's
//! offset and length. The access key is stored XOR-ed with a random pad so it is not
//! plain text in the file; this hides it from casual viewing only.

use std::collections::hash_map::RandomState;
use std::f32::consts::PI;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::ops::{Add, Mul, Neg, Sub};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

pub const EXTENSION: &str = "runecard";
const MAGIC: &[u8; 8] = b"RUNECARD";
const FORMAT: u32 = 1;
/// Layers in storage order. All but `back` are required.
const LAYERS: [&str; 8] = ["bg", "mid", "fg", "depthNorm", "aux", "fgBevel", "propMask", "back"];
const REQUIRED_LAYERS: usize = 7;

/// True for a path that names a flash card file.
pub fn is_card_path(value: &str) -> bool {
    Path::new(value)
        .extension()
        .map(|extension| extension.eq_ignore_ascii_case(EXTENSION))
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------------------
// File format

const AUDIO_FORMATS: &[&str] = &["mp3", "wav", "flac", "ogg", "m4a"];
const MAX_TRACKS: usize = 8;
const MAX_TRACK_BYTES: usize = 16 << 20;
const MAX_AUDIO_BYTES: usize = 32 << 20;

pub struct Track {
    pub title: String,
    pub format: String,
    pub bytes: std::sync::Arc<[u8]>,
}

fn read_tracks(header: &Value, body: &[u8], image_end: usize) -> Result<Vec<Track>, String> {
    let Some(audio) = header.get("audio") else { return Ok(Vec::new()) };
    let invalid = "Card 音频目录无效。";
    let entries = audio.as_array().filter(|v| v.len() <= MAX_TRACKS).ok_or(invalid)?;
    let mut tracks = Vec::new();
    let mut last = image_end;
    for entry in entries {
        let start = entry["offset"].as_u64().and_then(|n| usize::try_from(n).ok()).ok_or(invalid)?;
        let len = entry["length"].as_u64().and_then(|n| usize::try_from(n).ok()).ok_or(invalid)?;
        if start != last || !(1..=MAX_TRACK_BYTES).contains(&len) {
            return Err(invalid.into());
        }
        last = start.checked_add(len).filter(|end| *end <= body.len() && *end - image_end <= MAX_AUDIO_BYTES)
            .ok_or(invalid)?;
        let title = entry["title"].as_str().unwrap_or("").trim();
        if title.chars().count() > 80 || title.chars().any(char::is_control) {
            return Err(invalid.into());
        }
        let format = entry["format"].as_str().ok_or(invalid)?;
        if !AUDIO_FORMATS.contains(&format) {
            return Err(invalid.into());
        }
        tracks.push(Track {
            title: if title.is_empty() { format!("音频 {}", tracks.len() + 1) } else { title.into() },
            format: format.into(),
            bytes: body[start..last].into(),
        });
    }
    Ok(tracks)
}

pub struct CardFile {
    pub meta: Meta,
    key: Option<String>,
    pub tracks: Vec<Track>,
    layers: Vec<(String, Vec<u8>)>,
}

impl CardFile {
    pub fn read(path: &Path) -> Result<Self, String> {
        let bytes = fs::read(path).map_err(|error| format!("打不开这张 Card：{error}"))?;
        Self::parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        Self::parse_parts(bytes).map(|(card, _, _)| card)
    }

    /// The editor reuses the original header and image bytes without re-encoding.
    fn parse_parts(bytes: &[u8]) -> Result<(Self, Value, &[u8]), String> {
        let invalid = || String::from("这不是有效的 Rune Card 文件。");
        if bytes.len() < 16 || &bytes[..8] != MAGIC {
            return Err(invalid());
        }
        let word = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        if word(8) > FORMAT {
            return Err(String::from("这张 Card 需要新版 Rune 才能打开。"));
        }
        let header_end = 16usize
            .checked_add(word(12) as usize)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(invalid)?;
        let header: Value = serde_json::from_slice(&bytes[16..header_end]).map_err(|_| invalid())?;
        let body = &bytes[header_end..];

        let mut layers = Vec::new();
        let mut image_end = 0;
        for entry in header["layers"].as_array().ok_or_else(invalid)? {
            let name = entry["name"].as_str().ok_or_else(invalid)?;
            let offset = entry["offset"].as_u64().ok_or_else(invalid)? as usize;
            let length = entry["length"].as_u64().ok_or_else(invalid)? as usize;
            let end = offset
                .checked_add(length)
                .filter(|&end| end <= body.len())
                .ok_or_else(invalid)?;
            image_end = image_end.max(end);
            layers.push((name.to_string(), body[offset..end].to_vec()));
        }
        if LAYERS[..REQUIRED_LAYERS]
            .iter()
            .any(|required| !layers.iter().any(|(name, _)| name == required))
        {
            return Err(invalid());
        }
        let key = read_key(&header)?;
        let card = Self {
            meta: Meta::from_header(&header),
            tracks: read_tracks(&header, body, image_end)?,
            key,
            layers,
        };
        Ok((card, header, &body[..image_end]))
    }

    fn layer(&self, name: &str) -> Option<&[u8]> {
        self.layers
            .iter()
            .find(|(layer, _)| layer == name)
            .map(|(_, bytes)| bytes.as_slice())
    }
}

/// Older art-only cards use one zero byte (identical one-byte seal and pad).
/// Missing or empty pairs also mean no key. A partial pair is still corruption.
fn read_key(header: &Value) -> Result<Option<String>, String> {
    let empty = |value: &Value| value.is_null() || value.as_str() == Some("");
    if empty(&header["seal"]) && empty(&header["pad"]) {
        return Ok(None);
    }
    let damaged = || String::from("Card 密钥已损坏。");
    let raw = unseal(header).ok_or_else(damaged)?;
    if raw == "\0" || raw.eq_ignore_ascii_case("DEMO-0000-0000-0000-0000") {
        return Ok(None);
    }
    Ok(Some(raw))
}

fn unseal(header: &Value) -> Option<String> {
    let seal = from_hex(header["seal"].as_str()?)?;
    let pad = from_hex(header["pad"].as_str()?)?;
    if seal.len() != pad.len() || seal.is_empty() {
        return None;
    }
    let bytes: Vec<u8> = seal.iter().zip(&pad).map(|(a, b)| a ^ b).collect();
    String::from_utf8(bytes).ok()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

fn random_bytes(count: usize) -> Vec<u8> {
    let state = RandomState::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    (0..count)
        .map(|index| {
            let mut hasher = state.build_hasher();
            hasher.write_usize(index);
            hasher.write_u128(nanos);
            (hasher.finish() >> 24) as u8
        })
        .collect()
}

/// The card's text and the settings of its holographic scene.
#[derive(Clone)]
pub struct Meta {
    pub title: String,
    pub headline: String,
    pub subline: String,
    pub to: String,
    pub from: String,
    holo_gain: f32,
    astro_center: V2,
    face_box: [f32; 4],
    breakout: bool,
    motif: i32,
    palette: Palette,
    glints: Vec<Glint>,
}

#[derive(Clone)]
struct Palette {
    edge_base: V3,
    edge_spec: V3,
    metal_tint: V3,
    aura: V3,
    sand1: V3,
    sand2: V3,
    sequins: [V3; 4],
    part1: V3,
    part2: V3,
}

#[derive(Clone, Copy)]
struct Glint {
    x: f32,
    y: f32,
    size: f32,
    /// Negative for background stars, above 0.5 for frame glints, otherwise subject metal.
    code: f32,
}

impl Meta {
    /// A few of the card's metal and foil tones, deep enough to read on white.
    pub fn accents(&self) -> Vec<[u8; 3]> {
        let p = &self.palette;
        [(p.edge_spec, 0.78), (p.metal_tint, 0.82), (p.sand1, 0.86), (p.sand2, 0.80)]
            .iter()
            .map(|(color, depth)| {
                let c = (*color * *depth).clamp01();
                [(c.x * 255.0) as u8, (c.y * 255.0) as u8, (c.z * 255.0) as u8]
            })
            .collect()
    }

    fn from_header(header: &Value) -> Self {
        let text = |key: &str| header[key].as_str().unwrap_or("").trim().to_string();
        let scene = &header["scene"];
        let numbers = |value: &Value| -> Vec<f32> {
            value
                .as_array()
                .map(|items| items.iter().filter_map(Value::as_f64).map(|n| n as f32).collect())
                .unwrap_or_default()
        };
        let color = |value: &Value, fallback: [f32; 3]| -> V3 {
            let n = numbers(value);
            if n.len() >= 3 {
                v3(n[0], n[1], n[2])
            } else {
                v3(fallback[0], fallback[1], fallback[2])
            }
        };
        let p = &scene["palette"];
        let sand1 = color(&p["sand1"], [1.0, 0.723, 0.48]);
        let sand2 = color(&p["sand2"], [0.98, 0.744, 0.655]);
        let mut sequins = [sand1, sand2, v3(1.0, 0.926, 0.86), v3(0.912, 1.0, 0.68)];
        if let Some(items) = p["sequins"].as_array() {
            for (slot, item) in sequins.iter_mut().zip(items) {
                *slot = color(item, [slot.x, slot.y, slot.z]);
            }
        }
        let palette = Palette {
            edge_base: color(&p["edge_base"], [0.52, 0.392, 0.281]),
            edge_spec: color(&p["edge_spec"], [1.0, 0.851, 0.72]),
            metal_tint: color(&p["metal_tint"], [1.0, 0.797, 0.62]),
            aura: color(&p["aura"], [0.92, 0.693, 0.489]),
            sand1,
            sand2,
            sequins,
            part1: color(&p["part1"], [sand1.x, sand1.y, sand1.z]),
            part2: color(&p["part2"], [sand2.x, sand2.y, sand2.z]),
        };
        let glints = scene["glints"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .take(16)
                    .map(|g| {
                        let number = |key: &str| g[key].as_f64().unwrap_or(0.0) as f32;
                        let phase = number("phase");
                        let code = match g["kind"].as_str().unwrap_or("") {
                            "bg_star" => -(0.1 + phase),
                            "frame" => 0.6 + phase,
                            _ => 0.1 + phase * 0.3,
                        };
                        Glint {
                            x: number("x"),
                            y: number("y"),
                            size: number("size"),
                            code,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let astro = numbers(&scene["astrolabe_center"]);
        let face = numbers(&scene["face_box"]);
        Self {
            title: text("title"),
            headline: text("headline"),
            subline: text("subline"),
            to: text("to"),
            from: text("from"),
            holo_gain: header["holo_gain"].as_f64().unwrap_or(1.0).clamp(0.0, 2.0) as f32,
            astro_center: if astro.len() >= 2 { v2(astro[0], astro[1]) } else { v2(0.5, 0.3) },
            face_box: if face.len() >= 4 {
                [face[0], face[1], face[2], face[3]]
            } else {
                [0.4, 0.2, 0.6, 0.35]
            },
            breakout: scene["breakout"]["enabled"].as_bool().unwrap_or(false),
            motif: scene["motion_motif"]["kind_id"].as_i64().unwrap_or(-1) as i32,
            palette,
            glints,
        }
    }
}

// ---------------------------------------------------------------------------------------
// `rune card ...`

impl CardFile {
    /// Normalize only when loading into Rune. Never display the access key.
    pub fn access_key(&self) -> Result<Option<String>, String> {
        self.key.as_deref().map(|raw| {
            crate::parse_access_key(raw).map(|(_, key)| key)
                .map_err(|_| String::from("这张 Card 里的密钥已损坏，无法兑换。"))
        }).transpose()
    }
}

fn audio_files(args: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if arg == "--audio" {
            let path = args.get(i + 1).filter(|p| !p.starts_with("--")).ok_or("--audio needs a file")?;
            paths.push(PathBuf::from(path));
        }
    }
    if paths.len() > MAX_TRACKS {
        return Err("最多添加 8 段音频。".into());
    }
    Ok(paths)
}

fn add_audio(header: &mut Value, body: &mut Vec<u8>, paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let image_end = body.len();
    let mut entries = Vec::new();
    for path in paths {
        let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
        if size == 0 || size > MAX_TRACK_BYTES as u64 || body.len() - image_end + size as usize > MAX_AUDIO_BYTES {
            return Err("音频文件需非空，单段最多 16 MiB，合计最多 32 MiB。".into());
        }
        let format = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        if !AUDIO_FORMATS.contains(&format.as_str()) {
            return Err("支持 MP3、WAV、FLAC、OGG 和 M4A。".into());
        }
        let title = path.file_stem().unwrap_or_default().to_string_lossy().chars().take(80).collect::<String>();
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        entries.push(json!({"title": title, "format": format, "offset": body.len(), "length": bytes.len()}));
        body.extend_from_slice(&bytes);
    }
    header["audio"] = Value::Array(entries);
    for track in read_tracks(header, body, image_end)? {
        crate::audio::decode(&track).map_err(|_| format!("无法解码音频：{}", track.title))?;
    }
    Ok(())
}

fn write_card(out: &Path, header: &Value, body: &[u8], create_new: bool) -> Result<(), String> {
    use std::io::Write;
    let header = serde_json::to_vec(header).map_err(|e| e.to_string())?;
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).create_new(create_new)
        .open(out).map_err(|e| format!("write {}: {e}", out.display()))?;
    for bytes in [MAGIC.as_slice(), &FORMAT.to_le_bytes(), &(header.len() as u32).to_le_bytes(), &header, body] {
        file.write_all(bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Replace the playlist on a copy, preserving the original art and credentials.
fn attach_audio(args: &[String]) -> Result<(), String> {
    let src = args.first().ok_or("card audio needs a .runecard file")?;
    let paths = audio_files(args)?;
    if paths.is_empty() {
        return Err("card audio needs --audio FILE".into());
    }
    if args.iter().any(|arg| arg == "--view-only") {
        return Err("card audio 保留原卡密钥。制作纯观赏版请使用 card pack --view-only。".into());
    }
    let out = PathBuf::from(crate::required_option(args, "--out")?);
    let bytes = fs::read(src).map_err(|e| e.to_string())?;
    let (card, mut header, images) = CardFile::parse_parts(&bytes)?;
    let keyed = card.access_key()?.is_some();
    drop(card);
    let mut body = images.to_vec();
    add_audio(&mut header, &mut body, &paths)?;
    write_card(&out, &header, &body, true)?;
    println!("wrote {} ({} tracks, {})", out.display(), paths.len(),
        if keyed { "contains access key, keep private" } else { "view only" });
    Ok(())
}

pub fn command(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("audio") => attach_audio(&args[1..]),
        Some("pack") => {
            let options = &args[1..];
            let summary = pack(&PackOptions {
                layers: PathBuf::from(crate::required_option(options, "--layers")?),
                meta: PathBuf::from(crate::required_option(options, "--meta")?),
                gift: crate::optional_option(options, "--gift").map(PathBuf::from),
                key_file: crate::optional_option(options, "--key-file").map(PathBuf::from),
                audio: audio_files(options)?,
                view_only: options.iter().any(|arg| arg == "--view-only"),
                out: PathBuf::from(crate::required_option(options, "--out")?),
                headline: crate::optional_option(options, "--headline"),
                subline: crate::optional_option(options, "--subline"),
                to: crate::optional_option(options, "--to"),
                from: crate::optional_option(options, "--from"),
                holo_gain: crate::optional_option(options, "--holo-gain")
                    .map(|value| value.parse::<f32>().map_err(|_| String::from("--holo-gain needs a number")))
                    .transpose()?,
            })?;
            println!("{summary}");
            Ok(())
        }
        Some("info") => {
            let path = args.get(1).ok_or_else(|| String::from("card info needs a .runecard file"))?;
            let card = CardFile::read(Path::new(path))?;
            let meta = &card.meta;
            println!("title:    {}", meta.title);
            println!("headline: {}", meta.headline);
            println!("subline:  {}", meta.subline);
            println!("to:       {}", meta.to);
            println!("from:     {}", meta.from);
            println!("layers:   {}", card.layers.iter().map(|(name, bytes)| format!("{name} {} KB", bytes.len() / 1024)).collect::<Vec<_>>().join(", "));
            println!("glints:   {}", meta.glints.len());
            println!("audio:    {} tracks", card.tracks.len());
            for track in &card.tracks {
                println!("          {} ({}, {} bytes)", track.title, track.format, track.bytes.len());
            }
            println!("key:      {}", if card.access_key()?.is_some() { "valid format (hidden)" } else { "none (view only)" });
            Ok(())
        }
        Some("render") => {
            let options = &args[1..];
            let path = options.first().ok_or_else(|| String::from("card render needs a .runecard file"))?;
            let out = crate::required_option(options, "--out")?;
            let number = |name: &str, fallback: f32| -> Result<f32, String> {
                crate::optional_option(options, name)
                    .map(|value| value.parse::<f32>().map_err(|_| format!("{name} needs a number")))
                    .unwrap_or(Ok(fallback))
            };
            let width = number("--width", 630.0)? as usize;
            let height = (width as f32 * 360.0 / 420.0).round() as usize;
            let card_width = width as f32 * 0.5;
            let file = CardFile::read(Path::new(path))?;
            let card = Card::decode(&file, (card_width * 1.6) as usize)?;
            let pose = Pose {
                yaw: number("--yaw", 14.0)?,
                pitch: number("--pitch", 6.0)?,
                time: number("--time", 0.9)?,
                zoom: 1.0,
                alpha: 1.0,
                flash: 0.0,
            };
            let mut buffer = vec![0u8; width * height * 4];
            // --frames N renders N frames of the idle orbit to measure the cost per frame.
            let frames = (number("--frames", 1.0)? as usize).max(1);
            let started = std::time::Instant::now();
            for index in 0..frames {
                let mut pose = pose;
                pose.time += index as f32 / 30.0;
                pose.yaw += 24.0 * (pose.time).sin() - 24.0 * number("--time", 0.9)?.sin();
                render(&card, &pose, width, height, card_width, &mut buffer);
            }
            let elapsed = started.elapsed() / frames as u32;
            // Write straight alpha over white, like the window shows it.
            let mut flat = vec![0u8; width * height * 3];
            for (pixel, out) in buffer.chunks(4).zip(flat.chunks_mut(3)) {
                let alpha = pixel[3] as f32 / 255.0;
                for channel in 0..3 {
                    out[channel] = (pixel[channel] as f32 + 255.0 * (1.0 - alpha)).round().min(255.0) as u8;
                }
            }
            image::save_buffer(&out, &flat, width as u32, height as u32, image::ExtendedColorType::Rgb8)
                .map_err(|error| format!("write {out}: {error}"))?;
            println!("rendered {width}x{height} in {:.1} ms -> {out}", elapsed.as_secs_f64() * 1000.0);
            Ok(())
        }
        _ => Err(String::from(
            "usage: card pack --layers DIR --meta META.json (--view-only | --gift GIFT.json | --key-file FILE) [--audio FILE]... --out CARD.runecard\n       card audio CARD.runecard --audio FILE [--audio FILE]... --out NEW.runecard\n       card info CARD.runecard\n       card render CARD.runecard --out PNG [--yaw D] [--pitch D] [--time T] [--width PX]",
        )),
    }
}

struct PackOptions {
    layers: PathBuf,
    meta: PathBuf,
    gift: Option<PathBuf>,
    key_file: Option<PathBuf>,
    view_only: bool,
    audio: Vec<PathBuf>,
    out: PathBuf,
    headline: Option<String>,
    subline: Option<String>,
    to: Option<String>,
    from: Option<String>,
    holo_gain: Option<f32>,
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|error| format!("{} is not valid JSON: {error}", path.display()))
}

fn pack_key(options: &PackOptions, gift: &Value) -> Result<String, String> {
    let raw_key = match &options.key_file {
        Some(path) => {
            let text = fs::read_to_string(path).map_err(|error| format!("read {}: {error}", path.display()))?;
            match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
                Ok(value) if value["secret_key"].is_string() => value["secret_key"].as_str().unwrap_or("").to_string(),
                _ => text.trim().to_string(),
            }
        }
        None => gift["secret_key"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| String::from("use --view-only, --gift with secret_key, or --key-file"))?,
    };
    // The error text of parse_access_key never repeats the key.
    crate::parse_access_key(&raw_key).map(|(_, key)| key)
}

fn pack(options: &PackOptions) -> Result<String, String> {
    let scene = read_json(&options.meta)?;
    let gift = match &options.gift {
        Some(path) => read_json(path)?,
        None => Value::Null,
    };
    let key = if options.view_only {
        if options.key_file.is_some() {
            return Err(String::from("--view-only cannot be combined with --key-file"));
        }
        // Keep the legacy one-byte marker for existing RuneCard viewers.
        String::from("\0")
    } else {
        pack_key(options, &gift)?
    };

    let mut body = Vec::new();
    let mut entries = Vec::new();
    for (index, name) in LAYERS.iter().enumerate() {
        let found = ["webp", "png", "jpg", "jpeg"]
            .iter()
            .map(|extension| options.layers.join(format!("{name}.{extension}")))
            .find(|path| path.is_file());
        let Some(path) = found else {
            if index < REQUIRED_LAYERS {
                return Err(format!("layer '{name}' is missing in {}", options.layers.display()));
            }
            continue;
        };
        let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
        image::load_from_memory(&bytes).map_err(|error| format!("{} cannot be decoded: {error}", path.display()))?;
        entries.push(json!({"name": name, "offset": body.len(), "length": bytes.len()}));
        body.extend_from_slice(&bytes);
    }

    let pad = random_bytes(key.len());
    let seal: Vec<u8> = key.bytes().zip(&pad).map(|(a, b)| a ^ b).collect();
    let pick_text = |given: &Option<String>, gift_key: &str, fallback: &str| -> String {
        given
            .clone()
            .or_else(|| gift[gift_key].as_str().map(str::to_string))
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| fallback.to_string())
    };
    let pick = |key: &str| scene.get(key).cloned().unwrap_or(Value::Null);
    let mut header = json!({
        "format": FORMAT,
        "title": scene["title"].as_str().unwrap_or(""),
        "headline": pick_text(&options.headline, "headline", scene["subtitle"].as_str().unwrap_or("")),
        "subline": pick_text(&options.subline, "subline", ""),
        "to": pick_text(&options.to, "to_name", ""),
        "from": pick_text(&options.from, "from_name", ""),
        "holo_gain": options.holo_gain.unwrap_or(1.0),
        "scene": {
            "palette": pick("palette"),
            "glints": pick("glints"),
            "astrolabe_center": pick("astrolabe_center"),
            "face_box": pick("face_box"),
            "breakout": pick("breakout"),
            "motion_motif": pick("motion_motif"),
            "holo_pattern": pick("holo_pattern"),
            "material_preset": pick("material_preset"),
            "scene_tier": pick("scene_tier"),
        },
        "seal": to_hex(&seal),
        "pad": to_hex(&pad),
        "layers": entries,
    });
    add_audio(&mut header, &mut body, &options.audio)?;
    write_card(&options.out, &header, &body, false)?;
    Ok(format!(
        "wrote {} ({} KB, {} layers, {})",
        options.out.display(),
        body.len() / 1024,
        entries.len(),
        if options.view_only || key == "DEMO-0000-0000-0000-0000" { "view only" } else { "key sealed" }
    ))
}

// ---------------------------------------------------------------------------------------
// Textures

struct Texture {
    width: usize,
    height: usize,
    /// RGBA; color layers with real transparency are stored premultiplied.
    data: Vec<[u8; 4]>,
}

impl Texture {
    /// Bilinear sample with clamp-to-edge, like a WebGL texture. Returns 0..1 values.
    #[inline]
    fn sample(&self, uv: V2) -> [f32; 4] {
        let x = (uv.x * self.width as f32 - 0.5).max(0.0).min((self.width - 1) as f32);
        let y = (uv.y * self.height as f32 - 0.5).max(0.0).min((self.height - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let a = self.data[y0 * self.width + x0];
        let b = self.data[y0 * self.width + x1];
        let c = self.data[y1 * self.width + x0];
        let d = self.data[y1 * self.width + x1];
        let mut out = [0.0; 4];
        for i in 0..4 {
            let top = a[i] as f32 + (b[i] as f32 - a[i] as f32) * fx;
            let bottom = c[i] as f32 + (d[i] as f32 - c[i] as f32) * fx;
            out[i] = (top + (bottom - top) * fy) * (1.0 / 255.0);
        }
        out
    }

    /// Box-filters a decoded RGBA image down to `width` pixels across.
    fn from_rgba(pixels: &[u8], src_w: usize, src_h: usize, width: usize, premultiply: bool) -> Self {
        let dst_w = width.clamp(1, src_w);
        let dst_h = ((src_h as f32 * dst_w as f32 / src_w as f32).round() as usize).max(1);
        let load = |index: usize| -> [f32; 4] {
            let p = &pixels[index * 4..index * 4 + 4];
            let alpha = p[3] as f32 / 255.0;
            let scale = if premultiply { alpha } else { 1.0 };
            [p[0] as f32 * scale, p[1] as f32 * scale, p[2] as f32 * scale, p[3] as f32]
        };
        let to_u8 = |v: [f32; 4]| -> [u8; 4] {
            [
                v[0].round().clamp(0.0, 255.0) as u8,
                v[1].round().clamp(0.0, 255.0) as u8,
                v[2].round().clamp(0.0, 255.0) as u8,
                v[3].round().clamp(0.0, 255.0) as u8,
            ]
        };
        if dst_w == src_w && dst_h == src_h {
            let data = (0..src_w * src_h).map(|index| to_u8(load(index))).collect();
            return Self { width: src_w, height: src_h, data };
        }
        let columns = box_weights(src_w, dst_w);
        let rows = box_weights(src_h, dst_h);
        let mut wide = vec![[0.0f32; 4]; dst_w * src_h];
        for y in 0..src_h {
            for (x, weights) in columns.iter().enumerate() {
                let mut sum = [0.0f32; 4];
                for &(sx, weight) in weights {
                    let p = load(y * src_w + sx);
                    for i in 0..4 {
                        sum[i] += p[i] * weight;
                    }
                }
                wide[y * dst_w + x] = sum;
            }
        }
        let mut data = vec![[0u8; 4]; dst_w * dst_h];
        for (y, weights) in rows.iter().enumerate() {
            for x in 0..dst_w {
                let mut sum = [0.0f32; 4];
                for &(sy, weight) in weights {
                    let p = wide[sy * dst_w + x];
                    for i in 0..4 {
                        sum[i] += p[i] * weight;
                    }
                }
                data[y * dst_w + x] = to_u8(sum);
            }
        }
        Self { width: dst_w, height: dst_h, data }
    }
}

fn box_weights(src: usize, dst: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = src as f32 / dst as f32;
    (0..dst)
        .map(|index| {
            let start = index as f32 * scale;
            let end = start + scale;
            let mut weights = Vec::new();
            let mut source = start.floor() as usize;
            while (source as f32) < end && source < src {
                let low = (source as f32).max(start);
                let high = ((source + 1) as f32).min(end);
                if high > low {
                    weights.push((source, (high - low) / scale));
                }
                source += 1;
            }
            weights
        })
        .collect()
}

/// A decoded card, ready to render.
pub struct Card {
    pub meta: Meta,
    bg: Texture,
    mid: Texture,
    fg: Texture,
    depth: Texture,
    aux: Texture,
    bevel: Texture,
    prop: Texture,
    back: Option<Texture>,
}

impl Card {
    /// Decodes the layers, scaled to `texture_width` pixels across (never enlarged).
    pub fn decode(file: &CardFile, texture_width: usize) -> Result<Self, String> {
        let decoded: Vec<Option<Result<Texture, String>>> = thread::scope(|scope| {
            let handles: Vec<_> = LAYERS
                .iter()
                .map(|name| {
                    let bytes = file.layer(name);
                    let premultiply = matches!(*name, "mid" | "fg");
                    scope.spawn(move || {
                        bytes.map(|bytes| {
                            let image = image::load_from_memory(bytes)
                                .map_err(|error| format!("Card 图片无法解码：{error}"))?
                                .to_rgba8();
                            let (width, height) = image.dimensions();
                            Ok(Texture::from_rgba(
                                image.as_raw(),
                                width as usize,
                                height as usize,
                                texture_width.max(64),
                                premultiply,
                            ))
                        })
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap_or_else(|_| Some(Err(String::from("Card 解码失败。")))))
                .collect()
        });
        let mut textures = decoded.into_iter();
        let mut next = || -> Result<Option<Texture>, String> { textures.next().flatten().transpose() };
        let missing = || String::from("这不是有效的 Rune Card 文件。");
        Ok(Self {
            meta: file.meta.clone(),
            bg: next()?.ok_or_else(missing)?,
            mid: next()?.ok_or_else(missing)?,
            fg: next()?.ok_or_else(missing)?,
            depth: next()?.ok_or_else(missing)?,
            aux: next()?.ok_or_else(missing)?,
            bevel: next()?.ok_or_else(missing)?,
            prop: next()?.ok_or_else(missing)?,
            back: next()?,
        })
    }
}

// ---------------------------------------------------------------------------------------
// Math

#[derive(Clone, Copy, Default, Debug)]
struct V2 {
    x: f32,
    y: f32,
}

#[derive(Clone, Copy, Default, Debug)]
struct V3 {
    x: f32,
    y: f32,
    z: f32,
}

#[inline]
fn v2(x: f32, y: f32) -> V2 {
    V2 { x, y }
}

#[inline]
fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}

impl Add for V2 {
    type Output = V2;
    #[inline]
    fn add(self, o: V2) -> V2 {
        v2(self.x + o.x, self.y + o.y)
    }
}
impl Sub for V2 {
    type Output = V2;
    #[inline]
    fn sub(self, o: V2) -> V2 {
        v2(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f32> for V2 {
    type Output = V2;
    #[inline]
    fn mul(self, s: f32) -> V2 {
        v2(self.x * s, self.y * s)
    }
}
impl V2 {
    #[inline]
    fn dot(self, o: V2) -> f32 {
        self.x * o.x + self.y * o.y
    }
    #[inline]
    fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    #[inline]
    fn clamp01(self) -> V2 {
        v2(self.x.max(0.0).min(1.0), self.y.max(0.0).min(1.0))
    }
    #[inline]
    fn inside01(self) -> f32 {
        if self.x >= 0.0 && self.x <= 1.0 && self.y >= 0.0 && self.y <= 1.0 {
            1.0
        } else {
            0.0
        }
    }
}

impl Add for V3 {
    type Output = V3;
    #[inline]
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Add<f32> for V3 {
    type Output = V3;
    #[inline]
    fn add(self, s: f32) -> V3 {
        v3(self.x + s, self.y + s, self.z + s)
    }
}
impl Sub for V3 {
    type Output = V3;
    #[inline]
    fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f32> for V3 {
    type Output = V3;
    #[inline]
    fn mul(self, s: f32) -> V3 {
        v3(self.x * s, self.y * s, self.z * s)
    }
}
impl Mul for V3 {
    type Output = V3;
    #[inline]
    fn mul(self, o: V3) -> V3 {
        v3(self.x * o.x, self.y * o.y, self.z * o.z)
    }
}
impl Neg for V3 {
    type Output = V3;
    #[inline]
    fn neg(self) -> V3 {
        v3(-self.x, -self.y, -self.z)
    }
}
impl V3 {
    const ZERO: V3 = V3 { x: 0.0, y: 0.0, z: 0.0 };
    const ONE: V3 = V3 { x: 1.0, y: 1.0, z: 1.0 };
    #[inline]
    fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    #[inline]
    fn norm(self) -> V3 {
        let len = self.dot(self).sqrt();
        if len > 0.0 {
            self * (1.0 / len)
        } else {
            self
        }
    }
    #[inline]
    fn xy(self) -> V2 {
        v2(self.x, self.y)
    }
    #[inline]
    fn map(self, f: impl Fn(f32) -> f32) -> V3 {
        v3(f(self.x), f(self.y), f(self.z))
    }
    #[inline]
    fn clamp01(self) -> V3 {
        self.map(|v| v.max(0.0).min(1.0))
    }
    #[inline]
    fn rgb(p: [f32; 4]) -> V3 {
        v3(p[0], p[1], p[2])
    }
}

/// Row-major 3x3 matrix.
#[derive(Clone, Copy)]
struct M3([[f32; 3]; 3]);

impl M3 {
    /// The card rotation used by holo-card-3d: yaw about Y, pitch about X, roll about Z.
    fn rotation(yaw_deg: f32, pitch_deg: f32, roll_deg: f32) -> Self {
        let (sy, cy) = yaw_deg.to_radians().sin_cos();
        let (sx, cx) = pitch_deg.to_radians().sin_cos();
        let (sz, cz) = roll_deg.to_radians().sin_cos();
        M3([
            [cz * cy - sz * sx * sy, -sz * cx, cz * sy + sz * sx * cy],
            [sz * cy + cz * sx * sy, cz * cx, sz * sy - cz * sx * cy],
            [-cx * sy, sx, cx * cy],
        ])
    }

    fn transpose(&self) -> Self {
        let m = &self.0;
        M3([
            [m[0][0], m[1][0], m[2][0]],
            [m[0][1], m[1][1], m[2][1]],
            [m[0][2], m[1][2], m[2][2]],
        ])
    }

    #[inline]
    fn mul(&self, v: V3) -> V3 {
        let m = &self.0;
        v3(
            m[0][0] * v.x + m[0][1] * v.y + m[0][2] * v.z,
            m[1][0] * v.x + m[1][1] * v.y + m[1][2] * v.z,
            m[2][0] * v.x + m[2][1] * v.y + m[2][2] * v.z,
        )
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).max(0.0).min(1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn mix3(a: V3, b: V3, t: f32) -> V3 {
    a + (b - a) * t
}

#[inline]
fn fract(x: f32) -> f32 {
    x - x.ffloor()
}

/// Fast approximations for per-pixel shading. The C runtime's `sinf`, `expf`, `powf`
/// and even `floorf` are function calls; these inline to a few multiplies and stay well
/// below one 8-bit step of error in the final color.
trait FastMath: Sized {
    fn ffloor(self) -> f32;
    fn fsin(self) -> f32;
    fn fcos(self) -> f32;
    fn fsin_cos(self) -> (f32, f32);
    fn fexp(self) -> f32;
    fn fpowf(self, power: f32) -> f32;
    fn fatan2(self, x: f32) -> f32;
}

#[inline]
fn fast_exp2(y: f32) -> f32 {
    let y = y.clamp(-126.0, 126.0);
    let i = y.ffloor();
    let f = y - i;
    // 2^f on [0, 1): Taylor series to f^6, relative error below 2e-5.
    let p = 1.0
        + f * (0.693_147_2
            + f * (0.240_226_5 + f * (0.055_504_11 + f * (0.009_618_129 + f * (0.001_333_355 + f * 0.000_154_035)))));
    f32::from_bits(((i as i32 + 127) as u32) << 23) * p
}

#[inline]
fn fast_log2(x: f32) -> f32 {
    let bits = x.to_bits();
    let exponent = ((bits >> 23) & 0xff) as i32 - 127;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000);
    // log2(m) for m in [1, 2) via atanh: z <= 1/3, so four terms reach 1e-6.
    let z = (m - 1.0) / (m + 1.0);
    let z2 = z * z;
    let ln = 2.0 * z * (1.0 + z2 * (1.0 / 3.0 + z2 * (1.0 / 5.0 + z2 * (1.0 / 7.0 + z2 / 9.0))));
    exponent as f32 + ln * std::f32::consts::LOG2_E
}

impl FastMath for f32 {
    #[inline]
    fn ffloor(self) -> f32 {
        let truncated = self as i32 as f32;
        if truncated > self {
            truncated - 1.0
        } else {
            truncated
        }
    }

    #[inline]
    fn fsin(self) -> f32 {
        use std::f32::consts::FRAC_PI_2;
        let turns = self * (1.0 / (2.0 * PI));
        let k = (turns + if turns >= 0.0 { 0.5 } else { -0.5 }) as i32 as f32;
        let mut x = self - k * (2.0 * PI);
        if x > FRAC_PI_2 {
            x = PI - x;
        } else if x < -FRAC_PI_2 {
            x = -PI - x;
        }
        let x2 = x * x;
        x * (1.0
            + x2 * (-1.0 / 6.0
                + x2 * (1.0 / 120.0 + x2 * (-1.0 / 5040.0 + x2 * (1.0 / 362_880.0 - x2 / 39_916_800.0)))))
    }

    #[inline]
    fn fcos(self) -> f32 {
        (self + std::f32::consts::FRAC_PI_2).fsin()
    }

    #[inline]
    fn fsin_cos(self) -> (f32, f32) {
        (self.fsin(), self.fcos())
    }

    #[inline]
    fn fexp(self) -> f32 {
        fast_exp2(self * std::f32::consts::LOG2_E)
    }

    #[inline]
    fn fpowf(self, power: f32) -> f32 {
        if self <= 0.0 {
            return if power == 0.0 { 1.0 } else { 0.0 };
        }
        fast_exp2(power * fast_log2(self))
    }

    #[inline]
    fn fatan2(self, x: f32) -> f32 {
        let y = self;
        let (ax, ay) = (x.abs(), y.abs());
        let a = ax.min(ay) / ax.max(ay).max(1e-20);
        let s = a * a;
        let mut r = a
            * (0.999_977_26
                + s * (-0.332_623_47
                    + s * (0.193_543_46 + s * (-0.116_432_87 + s * (0.052_653_32 - s * 0.011_721_20)))));
        if ay > ax {
            r = std::f32::consts::FRAC_PI_2 - r;
        }
        if x < 0.0 {
            r = PI - r;
        }
        if y < 0.0 {
            -r
        } else {
            r
        }
    }
}

#[inline]
fn hash12(p: V2) -> f32 {
    let mut p3 = v3(fract(p.x * 0.1031), fract(p.y * 0.1031), fract(p.x * 0.1031));
    let d = p3.dot(v3(p3.y, p3.z, p3.x) + 33.33);
    p3 = p3 + d;
    fract((p3.x + p3.y) * p3.z)
}

#[inline]
fn hash32(p: V2) -> V3 {
    let mut p3 = v3(fract(p.x * 0.1031), fract(p.y * 0.1030), fract(p.x * 0.0973));
    let d = p3.dot(v3(p3.y, p3.x, p3.z) + 33.33);
    p3 = p3 + d;
    v3(
        fract((p3.x + p3.y) * p3.z),
        fract((p3.x + p3.z) * p3.y),
        fract((p3.y + p3.z) * p3.x),
    )
}

#[inline]
fn sd_rounded_box(p: V2, b: V2, r: f32) -> f32 {
    let qx = p.x.abs() - b.x + r;
    let qy = p.y.abs() - b.y + r;
    v2(qx.max(0.0), qy.max(0.0)).len() + qx.max(qy).min(0.0) - r
}

#[inline]
fn spectral(phase: f32) -> V3 {
    // cos(p + a) = cos p cos a - sin p sin a, with a = 120 and 240 degrees.
    let (s, c) = (phase * 2.0 * PI).fsin_cos();
    const H: f32 = 0.866_025_4;
    v3(
        0.5 + 0.5 * c,
        0.5 + 0.5 * (-0.5 * c - H * s),
        0.5 + 0.5 * (-0.5 * c + H * s),
    )
}

#[inline]
fn soft_clip(color: V3, knee: f32) -> V3 {
    color.map(|v| if v >= 0.85 { 0.85 + (v - 0.85) / (1.0 + knee * (v - 0.85)) } else { v })
}

#[inline]
fn unpremultiply(p: [f32; 4]) -> V3 {
    if p[3] > 1e-4 {
        V3::rgb(p) * (1.0 / p[3])
    } else {
        V3::ZERO
    }
}

// ---------------------------------------------------------------------------------------
// Rendering

/// Where the card is and how it looks in one frame.
#[derive(Clone, Copy, Debug)]
pub struct Pose {
    /// Degrees; keeps growing through full turns.
    pub yaw: f32,
    pub pitch: f32,
    /// Scene time; one idle orbit is 2π.
    pub time: f32,
    pub zoom: f32,
    pub alpha: f32,
    /// 0..1, washes the card toward white.
    pub flash: f32,
}

struct GlintPx {
    at: V2,
    arm: f32,
    glint: Glint,
}

struct Particle {
    at: V2,
    size: f32,
    rot: f32,
    tumble: f32,
    seed: f32,
    bubble: bool,
    safe: f32,
}

struct Frame<'a> {
    card: &'a Card,
    pal: &'a Palette,
    width: usize,
    height: usize,
    cw: f32,
    ch: f32,
    dcam: f32,
    time: f32,
    yaw: f32,
    pitch: f32,
    yaw_norm: f32,
    hover: f32,
    gain: f32,
    rt: M3,
    r: M3,
    light_dir: V3,
    light_loc: V3,
    half_cam: V3,
    origin: V3,
    reverse: bool,
    plane_scale: f32,
    thickness: f32,
    sweep_u: f32,
    tilt_shift: f32,
    glints: Vec<GlintPx>,
    orbit: [[f32; 4]; 12],
    petals: Vec<Particle>,
    bg_petals: Vec<(V2, f32, f32, f32, f32)>,
    face_center: V2,
    face_radius: V2,
    alpha: f32,
    flash: f32,
}

/// Renders the card centered in a `width` x `height` premultiplied RGBA buffer.
/// `card_width` is the card's width in pixels at zoom 1.
pub fn render(card: &Card, pose: &Pose, width: usize, height: usize, card_width: f32, out: &mut [u8]) {
    render_with(card, pose, width, height, card_width, out, 0);
}

/// [`render`] on `threads` threads; 0 picks the usual count.
pub fn render_with(
    card: &Card,
    pose: &Pose,
    width: usize,
    height: usize,
    card_width: f32,
    out: &mut [u8],
    threads: usize,
) {
    let frame = Frame::new(card, pose, width, height, card_width);
    let stride = width * 4;
    const ROWS: usize = 4;
    let chunks = Mutex::new(out.chunks_mut(stride * ROWS).enumerate());
    let threads = Some(threads)
        .filter(|threads| *threads > 0)
        .or_else(|| std::env::var("RUNE_RENDER_THREADS").ok().and_then(|value| value.parse::<usize>().ok()))
        .unwrap_or_else(|| {
            // Roughly the physical cores: hyperthreads add CPU time but little speed here.
            let logical = thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
            (logical / 2).clamp(2, 8)
        })
        .clamp(1, 16);
    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let next = chunks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).next();
                let Some((index, chunk)) = next else { break };
                for (offset, row) in chunk.chunks_mut(stride).enumerate() {
                    frame.row(index * ROWS + offset, row);
                }
            });
        }
    });
}

impl<'a> Frame<'a> {
    fn new(card: &'a Card, pose: &Pose, width: usize, height: usize, card_width: f32) -> Self {
        let meta = &card.meta;
        let local_yaw = pose.yaw.to_radians().sin().clamp(-1.0, 1.0).asin().to_degrees();
        let yaw_norm = (local_yaw / 24.0).clamp(-1.0, 1.0);
        let roll = 1.6 * yaw_norm;
        let cw = (card_width * pose.zoom).max(8.0);
        let ch = cw * 4.0 / 3.0;
        let dcam = 3.8 * cw;
        let hover = -0.019 * ch * yaw_norm;
        let r = M3::rotation(pose.yaw, pose.pitch, roll);
        let rt = r.transpose();
        let t = pose.time;
        let light_dir = v3(
            0.36 * t.fcos() - 0.25 * t.fsin() + 0.28 * local_yaw.to_radians().fsin(),
            -0.42 + 0.14 * (2.0 * t).fsin() - 0.20 * pose.pitch.to_radians().fsin(),
            0.84,
        )
        .norm();
        let mut light_loc = rt.mul(light_dir).norm();
        let half_cam = (light_dir + v3(0.0, 0.0, 1.0)).norm();
        let mut origin = rt.mul(v3(0.0, -hover, dcam));
        let reverse = origin.z < 0.0;
        if reverse {
            origin.x = -origin.x;
            origin.z = -origin.z;
            light_loc.x = -light_loc.x;
            light_loc.z = -light_loc.z;
        }
        let thickness = 0.036 * cw;
        origin.z -= thickness * 0.5;
        let plane_scale = smoothstep(0.0, 0.78, origin.z.abs() / dcam);
        let gain = meta.holo_gain;
        let facing = r.0[2][2];

        let mut glints = Vec::new();
        if facing >= 0.12 {
            for glint in &meta.glints {
                let z = if glint.code < 0.0 {
                    -0.082 * cw
                } else if glint.code > 0.5 {
                    0.012 * cw
                } else {
                    0.016 * cw
                };
                let comp = (dcam - z) / dcam;
                let cam = r.mul(v3((glint.x - 0.5) * cw * comp, (glint.y - 0.5) * ch * comp, z));
                let scale = dcam / (dcam - cam.z);
                glints.push(GlintPx {
                    at: v2(cam.x, cam.y + hover) * scale,
                    arm: glint.size * cw,
                    glint: *glint,
                });
            }
        }

        let mut orbit = [[0.0f32; 4]; 12];
        let m = &r.0;
        for (i, light) in orbit.iter_mut().enumerate() {
            let phase = t + i as f32 * PI / 6.0;
            let (s, c) = phase.fsin_cos();
            let (x, y, z) = (0.445 * c, 0.11 + 0.21 * s - 0.19 * c, 0.135 * s);
            let scale = 3.8 * cw / (3.8 - (m[2][0] * x + m[2][1] * y + m[2][2] * z));
            let (dx, dy, dz) = (-0.445 * s, 0.21 * c + 0.19 * s, 0.135 * c);
            light[0] = (m[0][0] * x + m[0][1] * y + m[0][2] * z) * scale;
            light[1] = (m[1][0] * x + m[1][1] * y + m[1][2] * z + hover / cw) * scale;
            light[2] = ((0.06 - z) / 0.08).clamp(0.0, 1.0);
            light[3] = (m[1][0] * dx + m[1][1] * dy + m[1][2] * dz).fatan2(m[0][0] * dx + m[0][1] * dy + m[0][2] * dz);
        }

        let face = meta.face_box;
        let face_center = v2(0.5 * (face[0] + face[2]), 0.5 * (face[1] + face[3]));
        let face_radius = v2((0.5 * (face[2] - face[0])).max(0.08), (0.5 * (face[3] - face[1])).max(0.08));
        let t_norm = t / (2.0 * PI);
        let kind = meta.motif;
        let dir_x = if kind == 2 { -1.0 } else if kind == 1 { 1.0 } else { 0.0 };
        let dir_y = if kind == 0 || kind == 3 { -1.0 } else { 1.0 };
        let drifts = kind == 0 || kind == 3;

        let mut petals = Vec::new();
        if (0..=4).contains(&kind) && facing > 0.15 {
            for fp in 0..4 {
                let f = fp as f32;
                let bubble = kind == 0 && fp >= 2;
                let uv = v2(
                    0.08 + 0.84 * fract(hash12(v2(f, 4.1)) + t_norm * dir_x + if drifts { 0.035 * (t + f * 1.9).fsin() } else { 0.0 }),
                    0.08 + 0.84 * fract(hash12(v2(f, 8.9)) + t_norm * dir_y),
                );
                let d = uv - face_center;
                let safe = mix(0.14, 1.0, smoothstep(0.85, 1.55, v2(d.x / face_radius.x, d.y / face_radius.y).len()));
                let z = 0.022 * cw;
                let comp = (dcam - z) / dcam;
                let cam = r.mul(v3((uv.x - 0.5) * cw * comp, (uv.y - 0.5) * ch * comp, z));
                let scale = dcam / (dcam - cam.z);
                petals.push(Particle {
                    at: v2(cam.x, cam.y + hover) * scale,
                    size: if bubble { 0.011 } else { 0.016 + 0.005 * hash12(v2(f, 2.3)) } * cw,
                    rot: hash12(v2(f, 7.1)) * 6.283 + t * if fp % 2 == 0 { 1.0 } else { -1.0 },
                    tumble: t + f * 2.1,
                    seed: f + 3.0,
                    bubble,
                    safe,
                });
            }
        }
        let mut bg_petals = Vec::new();
        if (0..=4).contains(&kind) {
            for db in 0..2 {
                let f = db as f32;
                let uv = v2(
                    0.12 + 0.76 * fract(hash12(v2(f, 11.3)) + t_norm * dir_x + if drifts { 0.03 * (t + f * 2.0).fsin() } else { 0.0 }),
                    0.12 + 0.76 * fract(hash12(v2(f, 23.7)) + t_norm * dir_y),
                );
                let size = (0.014 + 0.005 * hash12(v2(f, 3.1))) * cw;
                let rot = hash12(v2(f, 5.2)) * 6.283 + t * if db == 0 { 1.0 } else { -1.0 };
                bg_petals.push((uv, size, rot, t + f * 1.7, f));
            }
        }

        Self {
            card,
            pal: &meta.palette,
            width,
            height,
            cw,
            ch,
            dcam,
            time: t,
            yaw: local_yaw,
            pitch: pose.pitch,
            yaw_norm,
            hover,
            gain,
            rt,
            r,
            light_dir,
            light_loc,
            half_cam,
            origin,
            reverse,
            plane_scale,
            thickness,
            sweep_u: 0.62 + 0.78 * t.fsin(),
            tilt_shift: 0.016 * local_yaw + 0.012 * pose.pitch,
            glints,
            orbit,
            petals,
            bg_petals,
            face_center,
            face_radius,
            alpha: pose.alpha.clamp(0.0, 1.0),
            flash: pose.flash.clamp(0.0, 1.0),
        }
    }

    fn row(&self, j: usize, out: &mut [u8]) {
        let py = j as f32 + 0.5 - self.height as f32 * 0.5;
        for i in 0..self.width {
            let px = i as f32 + 0.5 - self.width as f32 * 0.5;
            let p = self.pixel(px, py);
            let o = &mut out[i * 4..i * 4 + 4];
            for c in 0..4 {
                o[c] = (p[c] * 255.0 + 0.5).max(0.0).min(255.0) as u8;
            }
        }
    }

    #[inline]
    fn plane_uv(&self, z: f32, d: V3, inv_dz: f32) -> V2 {
        let z = z * self.plane_scale;
        let t = (z - self.origin.z) * inv_dz;
        let comp = self.dcam / (self.dcam - z);
        let p = v2(self.origin.x + t * d.x, self.origin.y + t * d.y) * comp;
        v2(0.5 + p.x / self.cw, 0.5 + p.y / self.ch)
    }

    /// Premultiplied RGBA for one pixel.
    fn pixel(&self, px: f32, py: f32) -> [f32; 4] {
        let (cw, ch) = (self.cw, self.ch);

        // Soft contact shadow on the "floor" below the card.
        let hover_scale = 1.0 - 0.14 * self.yaw_norm;
        let rx = cw * 0.44 * hover_scale;
        let ry = 0.056 * cw * hover_scale;
        let sx = (px + self.yaw * (cw / 510.0) * 1.4) / rx;
        let sy = (py - (0.5 * ch + 0.095 * cw)) / ry;
        let shadow = if sx.abs() < 3.5 && sy.abs() < 3.5 {
            let d2 = sx * sx + sy * sy;
            ((-d2 * 2.2).fexp() * 0.62 + (-d2 * 0.72).fexp() * 0.38) * 0.25 * 0.78
        } else {
            0.0
        };

        let (mut color, card_alpha) =
            if px.abs() <= cw * 0.68 && (py - self.hover).abs() <= ch * 0.68 {
                self.card_pixel(px, py)
            } else {
                (V3::ZERO, 0.0)
            };
        if self.flash > 0.0 {
            color = mix3(color, V3::ONE, self.flash);
        }
        let mut rgb = color * card_alpha;
        let mut alpha = card_alpha + shadow * (1.0 - card_alpha);

        for petal in self.petals.iter() {
            let d = v2(px, py) - petal.at;
            if d.x.abs() < petal.size * 2.0 && d.y.abs() < petal.size * 2.0 {
                let (c, a) = motif(self.card.meta.motif, d, petal.size, petal.rot, petal.tumble, petal.seed, petal.bubble, self.time, self.pal);
                let a = a * petal.safe * 0.9;
                rgb = rgb * (1.0 - a) + c * a;
                alpha = a + alpha * (1.0 - a);
            }
        }
        let k = self.alpha;
        [rgb.x * k, rgb.y * k, rgb.z * k, alpha * k]
    }

    /// Straight color and coverage of the card itself.
    fn card_pixel(&self, px: f32, py: f32) -> (V3, f32) {
        let (cw, ch) = (self.cw, self.ch);
        let pal = self.pal;
        let tex = self.card;
        let t = self.time;
        let corner = 0.045 * cw;
        let light_loc = self.light_loc;
        let o = self.origin;

        let mut d = self.rt.mul(v3(px, py, -self.dcam).norm());
        if self.reverse {
            d.x = -d.x;
            d.z = -d.z;
        }
        let inv_dz = 1.0 / if d.z.abs() < 1e-4 { -1e-4 } else { d.z };
        let t0 = -o.z * inv_dz;
        let p0 = v2(o.x + t0 * d.x, o.y + t0 * d.y);
        let half = v2(0.5 * cw, 0.5 * ch);
        let sd0 = sd_rounded_box(p0, half, corner);
        let aa = (cw / 450.0).max(1.1);
        let mut front = 1.0 - smoothstep(-aa, aa, sd0);
        if o.z <= 0.0 || d.z >= 0.0 {
            front = 0.0;
        }

        // The card edge: a rounded slab with thickness.
        let mut edge_alpha = 0.0;
        let mut edge_color = V3::ZERO;
        if front < 0.995 {
            let ro = o + v3(0.0, 0.0, self.thickness * 0.5);
            let span = v3(half.x, half.y, self.thickness * 0.5);
            let inv = |v: f32| if v.abs() > 1e-6 { 1.0 / v } else { 1e6 };
            let (ix, iy, iz) = (inv(d.x), inv(d.y), inv(d.z));
            let (ax, bx) = ((-span.x - ro.x) * ix, (span.x - ro.x) * ix);
            let (ay, by) = ((-span.y - ro.y) * iy, (span.y - ro.y) * iy);
            let (az, bz) = ((-span.z - ro.z) * iz, (span.z - ro.z) * iz);
            let mut enter = ax.min(bx).max(ay.min(by)).max(az.min(bz));
            let leave = ax.max(bx).min(ay.max(by)).min(az.max(bz));
            if enter <= leave {
                let mut hit = ro + d * enter;
                for _ in 0..8 {
                    let dist = sd_rounded_box(hit.xy(), span.xy(), corner);
                    if dist < 0.2 || enter > leave {
                        break;
                    }
                    enter += dist;
                    hit = ro + d * enter;
                }
                edge_alpha = 1.0
                    - smoothstep(0.0, aa, (enter - leave).max(sd_rounded_box(hit.xy(), span.xy(), corner)));
                let z = hit.z.abs() / self.thickness;
                let trim = smoothstep(0.30, 0.37, z) + 0.45 * (-z * z * 900.0).fexp();
                let shine = (0.5 + 0.5 * (hit.y / cw * 5.0 + t * 2.0).fcos()).powi(6);
                edge_color = mix3(pal.edge_base * 0.42, pal.edge_spec, trim * 0.8) + pal.metal_tint * (0.12 + 0.46 * shine);
            }
        }

        let mut card = V3::ZERO;
        if front > 0.004 && self.reverse {
            let uv = v2(0.5 + p0.x / cw, 0.5 + p0.y / ch);
            let q = p0 * (1.0 / cw);
            let (r, a) = (q.len(), q.y.fatan2(q.x));
            let sweep = (-65.0 * (q.x + 0.53 * q.y - 0.6 * t.fsin() - light_loc.x * 0.45).abs().powi(2)).fexp();
            let spokes = 0.5 + 0.5 * (12.0 * a + t * 2.0).fcos();
            let ink = match &tex.back {
                Some(back) => V3::rgb(back.sample(uv.clamp01())),
                None => {
                    let line = (r - 0.28 - 0.042 * (12.0 * a).fcos()).abs();
                    let crest = (-320.0 * line).fexp()
                        + (-300.0 * (r - 0.36).abs()).fexp()
                        + (-200.0 * (r - 0.13 - 0.09 * (4.0 * a).fcos()).abs()).fexp()
                        + (-(sd0 / cw + 0.035).abs() * 400.0).fexp();
                    pal.aura * 0.13 + pal.metal_tint * (crest + 0.12 * spokes)
                }
            };
            let gold = smoothstep(0.24, 0.85, ink.x.max(ink.y));
            // Rune shows the card on white, so a pale printed back must not clip: the
            // foil fades out on light ink and the base stays just under full brightness.
            let light = (ink.x * 0.3 + ink.y * 0.59 + ink.z * 0.11).clamp(0.0, 1.0);
            let foil = (0.09 + 0.55 * gold) * self.gain * (1.0 - 0.78 * light * light);
            card = ink * (0.80 + 0.14 * light_loc.z)
                + (pal.edge_spec * sweep + spectral(2.4 * r + 0.3 * light_loc.x) * (0.42 * spokes)) * foil;
        } else if front > 0.004 {
            card = self.face(px, py, d, inv_dz, sd0);
        }

        let total_alpha = (front + edge_alpha * (1.0 - front)).clamp(0.0, 1.0);
        let mut total = mix3(edge_color, card, front);
        if total_alpha > 0.005 && !self.reverse {
            for g in &self.glints {
                let dd = v2(px, py) - g.at;
                if dd.x.abs() < g.arm * 1.4 && dd.y.abs() < g.arm * 1.4 {
                    let band = (g.glint.x * 0.72 + g.glint.y * 0.52 - self.sweep_u).abs();
                    let trig = (-(band * band) / 0.018).fexp();
                    let twinkle = 0.25 + 0.75 * (0.5 + 0.5 * (2.0 * t + g.glint.code.abs() * 6.283).fsin());
                    let strength = (0.28 * twinkle + 1.05 * trig).min(1.35) * self.gain;
                    let arm = g.arm * (0.65 + 0.55 * trig);
                    let sig = (arm * 0.045).max(1.1);
                    let ah = (-(dd.y * dd.y) / (2.0 * sig * sig)).fexp() * (-dd.x.abs() / (arm * 0.36)).fexp();
                    let av = (-(dd.x * dd.x) / (2.0 * sig * sig)).fexp() * (-dd.y.abs() / (arm * 0.36)).fexp();
                    let core = (-dd.dot(dd) / (2.0 * (arm * 0.14).powi(2))).fexp();
                    let tint = if g.glint.code < 0.0 { v3(0.82, 0.95, 1.0) } else { v3(1.0, 0.96, 0.86) };
                    total = total + tint * (((ah + av + core * 1.1) * strength).clamp(0.0, 1.35) * total_alpha);
                }
            }
        }
        (total.clamp01(), total_alpha)
    }

    /// The printed face: frame, subject, background, foil and the glass coat.
    fn face(&self, px: f32, py: f32, d: V3, inv_dz: f32, sd0: f32) -> V3 {
        let (cw, ch) = (self.cw, self.ch);
        let pal = self.pal;
        let tex = self.card;
        let meta = &tex.meta;
        let t = self.time;
        let gain = self.gain;
        let light_loc = self.light_loc;
        let view = -d;
        let half_loc = (view + light_loc).norm();
        let ug = self.plane_uv(0.0, d, inv_dz);

        // 1. The embossed frame, two thin planes above the face.
        let mut fg_color = V3::ZERO;
        let mut fg_alpha = 0.0f32;
        for layer in 0..2 {
            let uf = self.plane_uv(if layer == 0 { 0.006 } else { 0.012 } * cw, d, inv_dz);
            let inside = uf.inside01();
            if inside == 0.0 {
                continue;
            }
            let ufc = uf.clamp01();
            let sample = tex.fg.sample(ufc);
            let mut fa = sample[3];
            if fa > 0.005 {
                let bevel = tex.bevel.sample(ufc);
                if layer == 1 {
                    fa *= smoothstep(0.18, 0.45, bevel[0]);
                }
                let nxy = v2(bevel[1] * 2.0 - 1.0, bevel[2] * 2.0 - 1.0);
                let n = v3(nxy.x, nxy.y, (1.0 - nxy.dot(nxy)).max(0.08).sqrt()).norm();
                let ndl = n.dot(light_loc).clamp(0.0, 1.0);
                let ndh = n.dot(half_loc).clamp(0.0, 1.0);
                let irid = spectral(uf.x * 0.8 + uf.y * 1.1 + 0.022 * self.yaw + 0.015 * self.pitch);
                let sheen = pal.metal_tint * 0.62 + pal.edge_spec * 0.22 + irid * 0.16;
                let mut c = unpremultiply(sample) * (0.76 + 0.24 * ndl) + sheen * (0.42 * ndh.powi(16));
                c = soft_clip(c, 1.5);
                if layer == 0 {
                    c = c * 0.86;
                }
                fg_color = mix3(fg_color, c.clamp01(), fa);
                fg_alpha = (fg_alpha + fa * (1.0 - fg_alpha)).clamp(0.0, 1.0);
            }
        }

        // 2. The subject, ray-marched against its depth map.
        let mut mid_lit = V3::ZERO;
        let mut mid_alpha = 0.0f32;
        let mut breakout = 0.0f32;
        if fg_alpha < 0.99 || meta.breakout {
            let mut um = ug;
            let mut hit = false;
            if self.yaw.abs() + self.pitch.abs() < 0.12 {
                let dn = tex.depth.sample(um.clamp01());
                hit = dn[1] * um.inside01() > 0.01;
            } else {
                let base = -0.012 * cw;
                let amp = 0.064 * cw;
                let start = base + amp;
                let step = (base - start) / 11.0;
                let (mut lo, mut hi) = (base, start);
                for i in 0..=11 {
                    let z = start + i as f32 * step;
                    let ut = self.plane_uv(z, d, inv_dz);
                    let dn = tex.depth.sample(ut.clamp01());
                    if z <= base + dn[0] * amp && dn[1] * ut.inside01() > 0.14 {
                        hit = true;
                        lo = z;
                        hi = z - step;
                        break;
                    }
                }
                if hit {
                    for _ in 0..3 {
                        let z = 0.5 * (lo + hi);
                        let ut = self.plane_uv(z, d, inv_dz);
                        let dn = tex.depth.sample(ut.clamp01());
                        if z <= base + dn[0] * amp && dn[1] * ut.inside01() > 0.14 {
                            lo = z;
                        } else {
                            hi = z;
                        }
                    }
                    um = self.plane_uv(0.5 * (lo + hi), d, inv_dz);
                }
            }
            if hit {
                let umc = um.clamp01();
                let mid = tex.mid.sample(umc);
                mid_alpha = mid[3] * um.inside01();
                if mid_alpha > 0.004 {
                    let dn = tex.depth.sample(umc);
                    let nxy = v2(dn[2] * 2.0 - 1.0, dn[3] * 2.0 - 1.0);
                    let n = v3(nxy.x, nxy.y, (1.0 - nxy.dot(nxy)).max(0.05).sqrt()).norm();
                    let aux = tex.aux.sample(umc);
                    let (metal, emboss) = (aux[1], aux[2]);
                    let half_lambert = (0.5 * n.dot(light_loc) + 0.5).clamp(0.0, 1.0);
                    let diffuse = 0.90 + 0.16 * half_lambert;
                    let ndh = n.dot(half_loc).clamp(0.0, 1.0);
                    let ndv = n.dot(view).clamp(0.0, 1.0);
                    let metal_spec = ndh.powi(28) * metal * 0.78 * 1.05;
                    let brushed = (0.5 + 0.5 * ((um.x * 95.0 - um.y * 35.0) * PI + self.yaw * 0.1).fsin()) * metal * 0.14 * 1.05;
                    let sar = (0.42 + 0.58 * nxy.dot(light_loc.xy())).clamp(0.0, 1.0) * emboss * 0.26;
                    let fresnel = (1.0 - ndv).fpowf(3.2);
                    let pearl = spectral(um.x + um.y + 0.015 * self.yaw) * (fresnel * 0.22 * 0.55);
                    mid_lit = unpremultiply(mid) * diffuse + pal.metal_tint * (metal_spec + brushed) + sar + pearl;
                    mid_lit = soft_clip(mid_lit, 1.4);
                    let ush = self.plane_uv(0.009 * cw, d, inv_dz) + light_loc.xy() * 0.018;
                    let fg_shadow = tex.fg.sample(ush.clamp01())[3] * ush.inside01();
                    if meta.breakout {
                        breakout = tex.prop.sample(umc)[1];
                    }
                    mid_lit = mid_lit * (1.0 - 0.18 * fg_shadow * (1.0 - breakout));
                }
            }
        }

        // 3. The deep background with foil, quicksand and sequins.
        let mut background = V3::ZERO;
        if fg_alpha < 0.99 && mid_alpha < 0.985 {
            let ub = self.plane_uv(-0.135 * cw, d, inv_dz);
            let ubo = (v2(0.5, 0.5) + (ub - v2(0.5, 0.5)) * (1.0 / 1.07)).clamp01();
            let holo_mask = tex.aux.sample(ubo)[0];
            let mut lit = V3::rgb(tex.bg.sample(ubo))
                + starburst(ubo, self.tilt_shift, ch / cw, self.yaw, meta.astro_center) * (holo_mask * 0.52 * gain);
            if !self.bg_petals.is_empty() {
                let um = self.plane_uv(-0.044 * cw, d, inv_dz);
                for &(at, size, rot, tumble, seed) in &self.bg_petals {
                    let dp = v2((um.x - at.x) * cw, (um.y - at.y) * ch);
                    if dp.x.abs() < size * 2.2 && dp.y.abs() < size * 2.2 {
                        let (c, a) = motif(meta.motif, dp, size, rot, tumble, seed, false, t, pal);
                        lit = mix3(lit, c, a * 0.72);
                    }
                }
            }
            let us1 = self.plane_uv(-0.058 * cw, d, inv_dz);
            let us2 = self.plane_uv(-0.036 * cw, d, inv_dz);
            let grav = v2(0.025 * self.yaw.to_radians().fsin(), 0.020 * self.pitch.to_radians().fsin());
            let f1 = ((us1.x + grav.x) * 18.0 + us1.y * 9.0 + t).fsin() * ((us1.y + grav.y) * 14.0 - us1.x * 7.0 - t).fcos();
            let silk1 = (0.5 + 0.5 * f1).clamp(0.0, 1.0).fpowf(3.2) * (0.4 + 0.6 * holo_mask);
            let f2 = ((us2.x - grav.x * 1.3) * 24.0 - us2.y * 13.0 - 2.0 * t).fsin()
                * ((us2.y + grav.y * 1.2) * 19.0 + us2.x * 11.0 + t).fcos();
            let silk2 = (0.5 + 0.5 * f2).clamp(0.0, 1.0).fpowf(3.6) * (0.35 + 0.65 * holo_mask);
            let sand = (pal.sand1 * (silk1 * 0.24) + pal.sand2 * (silk2 * 0.22)) * gain;
            let sequins = self.sequins(us1) * (0.85 * gain);
            background = lit + sand + sequins;
            let sb = us1 + v2(light_loc.x * 0.042, light_loc.y * 0.042 * cw / ch);
            let blur = tex.aux.sample(sb.clamp01())[3] * sb.inside01();
            background = background * (1.0 - 0.44 * blur);
        }

        let mut card = mix3(background, mid_lit.clamp01(), mid_alpha);

        // Small lights that orbit the subject.
        let here = v2(px, py);
        for (i, light) in self.orbit.iter().enumerate() {
            let dp = (here - v2(light[0], light[1])) * (1.0 / cw);
            if dp.dot(dp) > 0.011 {
                continue;
            }
            let dir = v2(light[3].fcos(), light[3].fsin());
            let mut glow = 0.0;
            for j in 0..5 {
                let off = dp + dir * (0.012 * j as f32);
                let r2 = off.dot(off);
                glow += ((-r2 / 0.00003).fexp() + 0.20 * (-r2 / 0.00036).fexp()) * (-0.7 * j as f32).fexp();
            }
            let color = if i % 2 == 1 { pal.part1 } else { pal.part2 };
            card = card + color * (glow * (1.0 - mid_alpha * light[2]));
        }

        card = mix3(card, fg_color, fg_alpha);
        if meta.breakout {
            // Parts of the subject masked for break-out go over the frame.
            let ubo = (ug + light_loc.xy() * 0.014).clamp01();
            let shadow = tex.aux.sample(ubo)[3] * tex.prop.sample(ubo)[1];
            card = card * (1.0 - 0.34 * shadow * fg_alpha * (1.0 - mid_alpha * breakout));
            card = mix3(card, mid_lit.clamp01(), mid_alpha * breakout);
        }

        // Foil top coat, kept off the face.
        let ugc = ug.clamp01();
        let fd = ugc - self.face_center;
        let face_protect = smoothstep(0.66, 1.38, v2(fd.x / self.face_radius.x, fd.y / self.face_radius.y).len());
        let band = ug.x * 0.72 + ug.y * 0.52 - self.sweep_u;
        let broad = 0.28 + 0.72 * (-(band * band) / 0.14).fexp();
        let top = starburst(ugc, self.tilt_shift, ch / cw, self.yaw, meta.astro_center);
        let amount = 0.28 * face_protect * broad * gain;
        card = card + top * amount * (V3::ONE - card * 0.52);

        // Glass sweep, a roaming spotlight and the bevel rim.
        let glass = (-(band * band) / 0.0085).fexp() * 0.11 + (-(band * band) / 0.0009).fexp() * 0.13;
        let spot_c = v2(0.5 + 0.28 * t.fsin(), 0.44 + 0.22 * (2.0 * t).fcos());
        let sd = v2(ug.x - spot_c.x, (ug.y - spot_c.y) * ch / cw);
        let spotlight = (-sd.dot(sd) / 0.16).fexp() * 0.08;
        let rim = smoothstep(-4.5, -0.5, sd0) * (0.09 + 0.20 * (t.fsin() * (ug.x - 0.5) * 2.0 + 0.5).max(0.0));
        let sheen = v3(0.92, 0.96, 1.0) * (glass + spotlight + rim);
        (card + sheen * (V3::ONE - card * 0.72)).clamp01()
    }

    fn sequins(&self, uv: V2) -> V3 {
        let grid = v2(15.0, 19.0);
        let pal = self.pal;
        let grav = v2(0.024 * self.yaw.to_radians().fsin(), 0.019 * self.pitch.to_radians().fsin());
        let guv = v2((uv.x + grav.x) * grid.x, (uv.y + grav.y) * grid.y);
        let base = v2((guv.x - 0.5).ffloor(), (guv.y - 0.5).ffloor());
        let mut acc = V3::ZERO;
        for dy in 0..2 {
            for dx in 0..2 {
                let nc = base + v2(dx as f32, dy as f32);
                if nc.x < 0.0 || nc.x >= grid.x || nc.y < 0.0 || nc.y >= grid.y {
                    continue;
                }
                let r3 = hash32(nc + v2(17.3, 17.3));
                if r3.x < 0.08 {
                    continue;
                }
                let speed = if r3.y > 0.65 { 2.0 } else { 1.0 };
                let phase = r3.z * 2.0 * PI;
                let z_shift = (r3.x - 0.5) * 0.35;
                let angle = self.time * speed + phase;
                let center = nc
                    + v2(0.24 + 0.52 * r3.y, 0.24 + 0.52 * r3.z)
                    + v2(grav.x * z_shift * grid.x, grav.y * z_shift * grid.y)
                    + v2(0.14 * angle.fsin(), 0.14 * angle.fcos());
                let delta = center - guv;
                let dist2 = delta.dot(delta);
                let rad = 0.09 + 0.07 * hash12(nc + v2(9.1, 9.1));
                if dist2 > rad * rad * 8.0 {
                    continue;
                }
                let spot = (-dist2 / (2.0 * rad * rad)).fexp();
                let rn = hash32(nc * 3.17 + v2(41.0, 41.0)) * 2.0 + (-1.0);
                let rn = v3(rn.x, rn.y, rn.z.abs() + 0.35);
                let n = self.r.mul(rn.norm()).norm();
                let spec = n.dot(self.half_cam).abs().clamp(0.0, 1.0).powi(34);
                let diffuse = 0.22 + 0.78 * n.dot(self.light_dir).abs().clamp(0.0, 1.0);
                let brightness = diffuse * 0.36 + spec * 1.75;
                let color = if r3.y < 0.35 {
                    pal.sequins[0]
                } else if r3.y < 0.68 {
                    pal.sequins[1]
                } else if r3.y < 0.85 {
                    pal.sequins[2]
                } else {
                    pal.sequins[3]
                };
                acc = acc + color * (spot * brightness * 1.15);
            }
        }
        acc
    }
}

/// The 24-ray starburst foil, centered on the scene's astrolabe point.
#[inline]
fn starburst(uv: V2, tilt_shift: f32, aspect: f32, yaw: f32, center: V2) -> V3 {
    let dx = uv.x - center.x;
    let dy = (uv.y - center.y) * aspect;
    let angle = dy.fatan2(dx);
    let radius = (dx * dx + dy * dy).sqrt();
    let rays = (0.5 + 0.5 * (angle * 24.0 + yaw * 0.14).fcos()).fpowf(2.4);
    let micro = 0.76 + 0.24 * ((uv.x * 110.0 + uv.y * 145.0) * PI + yaw * 0.14).fsin();
    spectral(angle / (2.0 * PI) + radius * 1.35 + tilt_shift * 1.6) * (0.10 + 0.95 * rays * micro)
}

/// The scene's floating motif (bubbles, stars, petals, embers or snowflakes).
#[allow(clippy::too_many_arguments)]
fn motif(kind: i32, dp: V2, size: f32, rot: f32, tumble: f32, seed: f32, bubble: bool, time: f32, pal: &Palette) -> (V3, f32) {
    let (s, c) = rot.fsin_cos();
    let mut rp = v2(dp.x * c + dp.y * s, -dp.x * s + dp.y * c);
    rp.y /= (0.48 + 0.52 * tumble.fcos().abs()).max(0.35);
    let aa = (size * 0.095).max(1.0);
    let (mut fill, mut rim, mut grad) = (0.0f32, 0.0f32, 0.5f32);
    match kind {
        0 if bubble => {
            let r = rp.len();
            let rad = size * 0.58;
            let ring = (-((r - rad) / (size * 0.14).max(1.1)).powi(2)).fexp();
            let off = rp - v2(-rad * 0.38, -rad * 0.38);
            let hi = (-off.dot(off) / (rad * 0.28).powi(2).max(1.0)).fexp();
            fill = (ring * 0.72 + hi * 0.85).clamp(0.0, 1.0);
            rim = hi * 0.9;
            grad = 0.25 + 0.75 * hi;
        }
        0 => {
            let x = rp.x / (size * 1.15).max(1.0);
            if x.abs() <= 1.05 {
                let y = rp.y / (size * 0.38).max(1.0) - 0.34 * x * x;
                let profile = (1.0 - x * x).max(0.0);
                let d = (y.abs() - profile) * size * 0.38;
                fill = 1.0 - smoothstep(-aa, aa, d);
                rim = (-(y * y) / 0.032).fexp() * profile * 0.55;
                grad = (0.5 + 0.5 * x).clamp(0.0, 1.0);
            }
        }
        1 => {
            let q = v2(rp.x.abs(), rp.y.abs()) * (1.0 / (size * 0.96).max(1.0));
            if q.x < 1.25 && q.y < 1.25 {
                let ast = q.x.max(1e-4).fpowf(0.56) + q.y.max(1e-4).fpowf(0.56);
                fill = 1.0 - smoothstep(-aa, aa, (ast - 1.0) * size * 0.75);
                rim = (-q.dot(q) * 9.0).fexp() * 0.65;
                grad = (0.5 + 0.5 * (rp.x - rp.y) / size.max(1.0)).clamp(0.0, 1.0);
            }
        }
        2 => {
            let x = rp.x / (size * 1.12).max(1.0);
            if x.abs() <= 1.08 {
                let y = rp.y / (size * 0.44).max(1.0);
                let w = (1.0 - x * x).clamp(0.0, 1.0)
                    * (0.64 + 0.36 * ((x + 1.0) * 1.35).fsin())
                    * (1.0 - 0.14 * (-((x - 0.92) / 0.22).powi(2)).fexp());
                fill = 1.0 - smoothstep(-aa, aa, (y.abs() - w) * size * 0.44);
                rim = (-(y * y) / 0.045).fexp() * w * 0.35;
                grad = (0.5 + 0.5 * x).clamp(0.0, 1.0);
            }
        }
        3 => {
            let q = v2(rp.x.abs() / (size * 1.15).max(1.0), rp.y.abs() / (size * 0.45).max(1.0));
            fill = 1.0 - smoothstep(-aa, aa, (q.x + q.y - 1.0) * size * 0.45);
            rim = (-q.dot(q) * 5.0).fexp() * 0.75;
            grad = q.x.clamp(0.0, 1.0);
        }
        4 => {
            let r = rp.len();
            if r < size * 1.15 {
                let a6 = (rp.y.fatan2(rp.x) + PI / 6.0).rem_euclid(PI / 3.0) - PI / 6.0;
                let p6 = v2(r * a6.fcos(), (r * a6.fsin()).abs());
                let arm = (p6.x - size).max(p6.y - size * 0.11);
                let barb = ((p6.x - 0.55 * size - p6.y * 0.7).abs() - size * 0.08).max(p6.y - 0.38 * size);
                fill = 1.0 - smoothstep(-aa, aa, arm.min(barb));
                rim = (-(r * r) / (size * 0.25).powi(2).max(1.0)).fexp() * 0.6;
                grad = (r / size.max(1.0)).clamp(0.0, 1.0);
            }
        }
        _ => return (V3::ZERO, 0.0),
    }
    let base = mix3(pal.part1, pal.part2, grad);
    let shimmer = 0.72 + 0.28 * (time * 2.0 + seed * 3.1 + tumble).fsin();
    ((base * (0.85 + 0.35 * shimmer) + v3(0.98, 0.98, 1.0) * (rim * 0.42)).clamp01(), fill)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_math_matches_std() {
        let mut x = -60.0f32;
        while x < 60.0 {
            assert!((x.fsin() - x.sin()).abs() < 2e-5, "sin {x}");
            assert!((x.fcos() - x.cos()).abs() < 2e-5, "cos {x}");
            assert!((x.ffloor() - x.floor()).abs() < 1e-6, "floor {x}");
            if x < 20.0 {
                let e = x.exp();
                assert!((x.fexp() - e).abs() <= e * 1e-4 + 1e-30, "exp {x}");
            }
            assert!((x.fatan2(0.7) - x.atan2(0.7)).abs() < 1e-4, "atan2 {x}");
            assert!((0.7f32.fatan2(x) - 0.7f32.atan2(x)).abs() < 1e-4, "atan2 x {x}");
            x += 0.0137;
        }
        for &base in &[0.001f32, 0.2, 0.5, 0.93, 1.0, 1.7] {
            for &power in &[1.0f32, 2.4, 3.2, 3.6, 6.0] {
                let want = base.powf(power);
                assert!((base.fpowf(power) - want).abs() <= want * 1e-4 + 1e-7, "{base}^{power}");
            }
        }
        assert_eq!(0.0f32.fpowf(2.4), 0.0);
    }

    #[test]
    fn hex_round_trip() {
        let bytes = random_bytes(23);
        assert_eq!(from_hex(&to_hex(&bytes)).unwrap(), bytes);
        assert!(from_hex("abc").is_none());
    }

    #[test]
    fn distinguishes_viewing_cards_from_damaged_keys() {
        for header in [json!({}), json!({"seal":"","pad":""}), json!({"seal":"af","pad":"af"})] {
            assert!(read_key(&header).unwrap().is_none());
        }
        for header in [json!({"pad":"af"}), json!({"seal":"ff","pad":"0000"}), json!({"seal":"zz","pad":"zz"})] {
            assert!(read_key(&header).is_err());
        }
        let key = b"TEST-1111-2222-3333-4444";
        let header = json!({"seal":to_hex(key), "pad":"00".repeat(key.len())});
        assert!(read_key(&header).unwrap().is_some());
    }

    #[test]
    fn audio_offsets_follow_images_and_preserve_order() {
        let header = json!({"audio":[
            {"format":"wav", "offset":2, "length":2, "title":"One"},
            {"format":"mp3", "offset":4, "length":1}
        ]});
        let tracks = read_tracks(&header, b"ab123", 2).unwrap();
        assert_eq!(&*tracks[0].bytes, b"12");
        assert_eq!(&*tracks[1].bytes, b"3");
        assert_eq!(tracks[1].title, "音频 2");
        assert!(read_tracks(&header, b"ab12", 2).is_err());
        assert!(read_tracks(&header, b"ab123", 3).is_err());
        assert!(read_tracks(&json!({}), b"", 0).unwrap().is_empty());
    }

    #[test]
    fn rejects_bad_audio_directory() {
        let entry = json!({"format":"wav","offset":0,"length":1});
        for (field, bad) in [
            ("offset",json!(u64::MAX)), ("length",json!(0)), ("length",json!(MAX_TRACK_BYTES+1)),
            ("format",json!("url")), ("title",json!("x".repeat(81))),
        ] {
            let mut item = entry.clone();
            item[field] = bad;
            assert!(read_tracks(&json!({"audio":[item]}), b"x", 0).is_err());
        }
        assert!(read_tracks(&json!({"audio":vec![entry;9]}), b"x", 0).is_err());
    }

    #[test]
    fn rejects_other_files() {
        assert!(CardFile::parse(b"not a card at all").is_err());
        let mut fake = Vec::new();
        fake.extend_from_slice(MAGIC);
        fake.extend_from_slice(&1u32.to_le_bytes());
        fake.extend_from_slice(&1000u32.to_le_bytes());
        assert!(CardFile::parse(&fake).is_err());
    }

    #[test]
    fn card_paths() {
        assert!(is_card_path("C:\\gift\\x.RuneCard"));
        assert!(!is_card_path("x.png"));
    }
}
