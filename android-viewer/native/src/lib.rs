#![allow(dead_code)]
#[path = "../../../src/cardview.rs"]
mod cardview;
mod card {
    include!(concat!(env!("OUT_DIR"), "/desktop.rs"));
    // JNI calls are serialized on Foil.worker. Upload the desktop decoder's original RGBA bytes,
    // including the depth stored in alpha. Never reinterpret the data textures as sRGB bitmaps.
    #[no_mangle]
    pub extern "system" fn Java_art_rune_cards_Foil_texture(
        env: jni::JNIEnv,
        _: jni::objects::JClass,
        out: jni::objects::JByteBuffer,
        layer: i32,
    ) -> i32 {
        super::ACTIVE.with(|s| {
            let guard = s.borrow();
            let Some((c, _)) = guard.as_ref() else {
                return 0;
            };
            let t = match layer {
                0 => &c.bg,
                1 => &c.mid,
                2 => &c.fg,
                3 => &c.depth,
                4 => &c.aux,
                5 => &c.bevel,
                6 => &c.prop,
                7 => {
                    if let Some(t) = &c.back {
                        t
                    } else {
                        return 0;
                    }
                }
                _ => return 0,
            };
            let len = t.data.len() * 4;
            if env.get_direct_buffer_capacity(&out).unwrap_or(0) < len {
                return -1;
            }
            let Ok(ptr) = env.get_direct_buffer_address(&out) else {
                return -1;
            };
            unsafe { std::ptr::copy_nonoverlapping(t.data.as_ptr().cast::<u8>(), ptr, len) }
            ((t.width as i32) << 16) | t.height as i32
        })
    }
    use image::ImageReader;
    pub fn load(meta: &[u8], layers: Vec<Vec<u8>>) -> Option<(Card, i32)> {
        let header: Value = serde_json::from_slice(meta).ok()?;
        let meta = Meta::from_header(&header);
        if meta.glints.len() > 512 {
            return None;
        }
        let mut it = layers.into_iter();
        let demo = it.len() == 2;
        let back = it.len() == 8;
        let mut next = |premultiply| {
            let bytes = it.next()?;
            let mut reader = ImageReader::new(std::io::Cursor::new(bytes))
                .with_guessed_format()
                .ok()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(4096);
            limits.max_image_height = Some(4096);
            limits.max_alloc = Some(64 << 20);
            reader.limits(limits);
            let image = reader.decode().ok()?.into_rgba8();
            let (w, h) = image.dimensions();
            if h > 2 * w || w > 2 * h || w == 0 || h == 0 {
                return None;
            }
            Some(Texture::from_rgba(
                image.as_raw(),
                w as usize,
                h as usize,
                1080,
                premultiply,
            ))
        };
        let bg = next(false)?;
        let c = bg.sample(v2(0.5, 0.33));
        let accent =
            ((c[0] * 255.) as i32) << 16 | ((c[1] * 255.) as i32) << 8 | (c[2] * 255.) as i32;
        let blank = |p| Texture {
            width: 1,
            height: 1,
            data: vec![p],
        };
        let card = if demo {
            Card {
                meta,
                bg,
                mid: blank([0; 4]),
                fg: blank([0; 4]),
                depth: blank([128; 4]),
                aux: blank([0; 4]),
                bevel: blank([128; 4]),
                prop: blank([0; 4]),
                back: Some(next(false)?),
            }
        } else {
            Card {
                meta,
                bg,
                mid: next(true)?,
                fg: next(true)?,
                depth: next(false)?,
                aux: next(false)?,
                bevel: next(false)?,
                prop: next(false)?,
                back: if back { Some(next(false)?) } else { None },
            }
        };
        Some((card, accent))
    }
}
use cardview::Scene;
use jni::{
    objects::{JByteArray, JByteBuffer, JClass, JObjectArray},
    JNIEnv,
};
use std::cell::RefCell;
thread_local! {static ACTIVE:RefCell<Option<(card::Card,Scene)>>=const{RefCell::new(None)};}
#[no_mangle]
pub extern "system" fn Java_art_rune_cards_Foil_load(
    mut env: JNIEnv,
    _: JClass,
    meta: JByteArray,
    layers: JObjectArray,
) -> i32 {
    let decode = || -> Option<i32> {
        let mut data = Vec::new();
        for i in 0..env.get_array_length(&layers).ok()? {
            let layer = JByteArray::from(env.get_object_array_element(&layers, i).ok()?);
            data.push(env.convert_byte_array(&layer).ok()?);
        }
        let (card, accent) = card::load(&env.convert_byte_array(&meta).ok()?, data)?;
        let mut scene = Scene::new(560., 596.);
        scene.show();
        ACTIVE.with(|s| *s.borrow_mut() = Some((card, scene)));
        Some(accent)
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode))
        .ok()
        .flatten()
        .unwrap_or(-1)
}
#[no_mangle]
pub extern "system" fn Java_art_rune_cards_Foil_event(
    _: JNIEnv,
    _: JClass,
    kind: i32,
    x: f32,
    y: f32,
) {
    ACTIVE.with(|s| {
        let mut slot = s.borrow_mut();
        if kind == 5 {
            *slot = None;
            return;
        }
        if let Some((_, scene)) = slot.as_mut() {
            if kind == 4 {
                scene.flip()
            } else {
                scene.pointer(kind, x, y)
            }
        }
    })
}
#[no_mangle]
pub extern "system" fn Java_art_rune_cards_Foil_draw(
    env: JNIEnv,
    _: JClass,
    out: JByteBuffer,
    w: i32,
    dt: f32,
) -> i32 {
    if !(96..=1200).contains(&w) {
        return -1;
    }
    let w = w as usize;
    let h = w * 4 / 3;
    let len = w * h * 4;
    if env.get_direct_buffer_capacity(&out).unwrap_or(0) < len {
        return -1;
    }
    let Ok(ptr) = env.get_direct_buffer_address(&out) else {
        return -1;
    };
    // Java holds this direct buffer exclusively on the rendering thread until draw returns.
    let bytes = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
    ACTIVE.with(|s| {
        let mut slot = s.borrow_mut();
        let Some((card, scene)) = slot.as_mut() else {
            return -1;
        };
        scene.step(dt);
        let pose = scene.pose();
        card::render_with(card, &pose, w, h, w as f32 * 0.78, bytes, 4);
        (scene.still() as i32) * 2 + (pose.yaw.to_radians().cos() < 0.) as i32
    })
}

#[cfg(test)]
mod desktop {
    include!(concat!(env!("OUT_DIR"), "/reference.rs"));
}

#[test]
#[ignore = "set RUNE_TEST_CARD to a test fixture with dummy credentials"]
fn compare_desktop_pixels() {
    let path = std::env::var("RUNE_TEST_CARD").unwrap();
    let file = desktop::CardFile::read(std::path::Path::new(&path)).unwrap();
    let reference = desktop::Card::decode(&file, 1080).unwrap();
    let data = std::fs::read(path).unwrap();
    let n = 16 + u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
    let header: serde_json::Value = serde_json::from_slice(&data[16..n]).unwrap();
    let mut layers = Vec::new();
    for key in [
        "bg",
        "mid",
        "fg",
        "depthNorm",
        "aux",
        "fgBevel",
        "propMask",
        "back",
    ] {
        if let Some(item) = header["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == key)
        {
            let start = n + item["offset"].as_u64().unwrap() as usize;
            layers.push(data[start..start + item["length"].as_u64().unwrap() as usize].to_vec());
        }
    }
    let scene = serde_json::json!({"scene":header["scene"],"holo_gain":header["holo_gain"]});
    let (mobile, _) = card::load(&serde_json::to_vec(&scene).unwrap(), layers).unwrap();
    for (yaw, pitch, time) in [
        (0., 0., 0.),
        (24., 11., 1.4),
        (-40., -16., 3.),
        (89., 5., 4.),
        (180., 0., 5.),
    ] {
        let mut a = vec![0; 384 * 512 * 4];
        let mut b = a.clone();
        desktop::render(
            &reference,
            &desktop::Pose {
                yaw,
                pitch,
                time,
                zoom: 1.,
                alpha: 1.,
                flash: 0.,
            },
            384,
            512,
            384. * 0.78,
            &mut a,
        );
        card::render_with(
            &mobile,
            &card::Pose {
                yaw,
                pitch,
                time,
                zoom: 1.,
                alpha: 1.,
                flash: 0.,
            },
            384,
            512,
            384. * 0.78,
            &mut b,
            4,
        );
        assert!(a.iter().any(|&v| v > 0));
        assert!(a == b, "different pixels at yaw={yaw}");
        println!("identical at {yaw} degrees");
    }
}

#[no_mangle]
pub extern "system" fn Java_art_rune_cards_Foil_pose(
    env: JNIEnv,
    _: JClass,
    out: jni::objects::JFloatArray,
    dt: f32,
) -> i32 {
    ACTIVE.with(|s| {
        let mut guard = s.borrow_mut();
        let Some((_, scene)) = guard.as_mut() else {
            return -1;
        };
        scene.step(dt);
        let p = scene.pose();
        if env
            .set_float_array_region(&out, 0, &[p.yaw, p.pitch, p.time, p.zoom, p.alpha])
            .is_err()
        {
            return -1;
        }
        (scene.still() as i32) * 2 + (p.yaw.to_radians().cos() < 0.) as i32
    })
}
