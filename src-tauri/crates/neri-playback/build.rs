//! 编译原生 DSP 引擎与 FFmpeg 运行时加载垫片；静态库随本 crate 链接进宿主

use std::env;

fn main() {
    require_static_crt_on_msvc();
    build_ffmpeg_shim();
    build_native_dsp();
}

/// cc 按 crt-static 决定用 /MT 还是 /MD。/MD 编出的 C++ 会让 exe 依赖系统里的 MSVCP140.dll，
/// 用户没装或装了旧版 VC++ 运行库时程序直接打不开，所以 MSVC 构建必须静态链接运行库
fn require_static_crt_on_msvc() {
    let msvc = env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|target_env| target_env == "msvc");
    let crt_static = env::var("CARGO_CFG_TARGET_FEATURE")
        .is_ok_and(|features| features.split(',').any(|feature| feature == "crt-static"));
    if msvc && !crt_static {
        panic!(
            "MSVC builds must link the C runtime statically (-C target-feature=+crt-static). \
             The repository's .cargo/config.toml sets it; a RUSTFLAGS environment variable \
             overrides that file, so add the flag there too."
        );
    }
}

/// 编译 FFmpeg 运行时加载垫片：只依赖仓库里固定版本的头文件，不需要构建机上装 FFmpeg
fn build_ffmpeg_shim() {
    println!("cargo:rerun-if-changed=native/ffmpeg/neri_ffmpeg.cpp");
    println!("cargo:rerun-if-changed=native/ffmpeg/include");
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let include = std::path::Path::new(&manifest_dir).join("native/ffmpeg/include");
    let mut build = cc::Build::new();
    build.cpp(true).file("native/ffmpeg/neri_ffmpeg.cpp");
    // cc 默认开 /W4 或 -Wall -Wextra；FFmpeg 头文件按外部头处理，告警只针对垫片自己的代码
    if build.get_compiler().is_like_msvc() {
        disable_constexpr_mutex(&mut build);
        build
            .flag("/std:c++17")
            .flag("/utf-8")
            .flag("/external:W0")
            .flag(format!("/external:I{}", include.display()));
    } else {
        build
            .flag("-std=c++17")
            .flag("-isystem")
            .flag(include.display().to_string());
    }
    build.compile("neri_ffmpeg");
    if env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux") {
        println!("cargo:rustc-link-lib=dl");
    }
}

fn build_native_dsp() {
    println!("cargo:rerun-if-changed=native/dsp");
    let mut build = cc::Build::new();
    build.cpp(true).include("native");
    for source in [
        "engine",
        "primitives",
        "filter_stages",
        "space_stages",
        "dynamics_stages",
        "bridge",
    ] {
        build.file(format!("native/dsp/neri_dsp_{source}.cpp"));
    }
    build.file("native/dsp/tests/host_test_bridge.cpp");
    if build.get_compiler().is_like_msvc() {
        disable_constexpr_mutex(&mut build);
        build.flag("/std:c++17").flag("/utf-8").flag("/EHsc");
    } else {
        build.flag("-std=c++17");
    }
    build.compile("neri_dsp");
}

/// VS 2022 17.10 起 std::mutex 的构造函数改成 constexpr，不再调用运行库初始化；
/// 用户机器上的 MSVCP140.dll 早于 14.40 时，第一次 lock 就会访问违例（0xc0000005）。
/// 现在标准库静态链接、与头文件同版本，已不受影响；保留旧构造方式，免得以后改回动态链接时再踩一次。
fn disable_constexpr_mutex(build: &mut cc::Build) {
    build.define("_DISABLE_CONSTEXPR_MUTEX_CONSTRUCTOR", None);
}
