use std::{env, fs, path::PathBuf};
fn main() {
    // Compile the actual desktop shader and metadata parser, omitting the Windows CLI and key handling.
    let path = "../../src/card.rs";
    println!("cargo:rerun-if-changed={path}");
    let text = fs::read_to_string(path).unwrap().replace("\r", "");
    let between = |a: &str, b: &str| &text[text.find(a).unwrap()..text.find(b).unwrap()];
    let reference = [
        between("use std::collections", "// `rune card"),
        between("struct Texture {", "#[cfg(test)]\nmod tests"),
    ]
    .join("\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("reference.rs"),
        reference,
    )
    .unwrap();
    let source=[
 "use std::{f32::consts::PI,ops::{Add,Mul,Neg,Sub},sync::Mutex,thread}; use serde_json::Value;",
 between("/// The card's text","// `rune card"),
 between("struct Texture {","impl Card {"),
 between("// Math\n","#[cfg(test)]\nmod tests"),
 ].join("\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("desktop.rs"),
        source,
    )
    .unwrap();
}
