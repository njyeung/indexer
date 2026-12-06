//! Links the static FFmpeg that CMake builds (`ffmpeg_info`) and generates Rust declarations from
//! its headers, so struct layouts always match the libraries actually linked.
//!
//! `FFMPEG_DIR` is that build's install prefix, and `ZLIB_DIR` zlib's. CMake sets both.

use std::env;
use std::path::PathBuf;

fn dir(var: &str) -> PathBuf {
    println!("cargo:rerun-if-env-changed={var}");
    match env::var_os(var) {
        Some(d) => PathBuf::from(d),
        None => panic!(
            "{var} is not set. Build this driver through CMake \
             (cmake --build --preset release --target media_info), which sets it."
        ),
    }
}

fn main() {
    let ffmpeg = dir("FFMPEG_DIR");
    let zlib = dir("ZLIB_DIR");

    println!(
        "cargo:rustc-link-search=native={}",
        ffmpeg.join("lib").display()
    );
    println!(
        "cargo:rustc-link-search=native={}",
        zlib.join("lib").display()
    );
    for lib in ["avformat", "avcodec", "avutil", "z"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    println!("cargo:rustc-link-lib=m");
    println!("cargo:rerun-if-changed=src/ffmpeg.h");
    for lib in ["libavformat.a", "libavcodec.a", "libavutil.a"] {
        println!(
            "cargo:rerun-if-changed={}",
            ffmpeg.join("lib").join(lib).display()
        );
    }

    let bindings = bindgen::Builder::default()
        .header("src/ffmpeg.h")
        .clang_arg(format!("-I{}", ffmpeg.join("include").display()))
        .allowlist_function("av_.*|avformat_.*|avio_.*|avcodec_.*")
        .allowlist_type("AV.*")
        .allowlist_var("AV_.*|AVSEEK_.*|AVFMT_.*|AVERROR_.*")
        // C enums become plain integer constants. A Rust enum would be undefined behaviour the
        // moment FFmpeg handed back a value the bindings don't list.
        .default_enum_style(bindgen::EnumVariation::Consts)
        .prepend_enum_name(false)
        .generate()
        .expect("generating FFmpeg bindings");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("ffmpeg.rs");
    bindings
        .write_to_file(out)
        .expect("writing FFmpeg bindings");
}
