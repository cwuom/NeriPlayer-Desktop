//! 编译与手机端共用的 C++（在 NeriPlayer-Core）：人声分离的频谱前后处理、歌词对齐。推理运行库另外构建，见 native/runtime

use std::env;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=native");
    let core = shared_core();
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .include(&core)
        .include(core.join("tests"))
        .file("native/bridge.cpp")
        .file("native/tests/host_tests.cpp")
        .file("native/tests/host_align_tests.cpp");
    for source in [
        "vocalsep/neri_vocalsep_fft",
        "vocalsep/neri_vocalsep_stft",
        "lyricalign/neri_lyricalign_ctc",
        "lyricalign/neri_lyricalign_mel",
        "lyricalign/neri_lyricalign_pron",
        "lyricalign/neri_lyricalign_resampler",
        "lyricalign/neri_lyricalign_session",
        "lyricalign/neri_lyricalign_song",
        "lyricalign/neri_lyricalign_words",
    ] {
        build.file(core.join(format!("{source}.cpp")));
    }
    // 每个窗口要做上千次 FFT，对齐要在几万帧乘几千个状态上做动态规划，开发版也按速度优化
    if env::var("OPT_LEVEL").is_ok_and(|level| level == "0" || level == "1") {
        build.opt_level(2);
    }
    if build.get_compiler().is_like_msvc() {
        build.flag("/std:c++17").flag("/utf-8").flag("/EHsc");
    } else {
        build.flag("-std=c++17");
    }
    build.compile("neri_neural_native");
}

fn shared_core() -> PathBuf {
    println!("cargo:rerun-if-env-changed=NERI_CORE_DIR");
    let root = env::var_os("NERI_CORE_DIR").expect("NERI_CORE_DIR is set by .cargo/config.toml");
    let native = Path::new(&root).join("native");
    if !native.join("vocalsep").is_dir() {
        panic!("vendor/NeriPlayer-Core is empty, run: git submodule update --init --recursive");
    }
    println!("cargo:rerun-if-changed={}", native.display());
    native
}
