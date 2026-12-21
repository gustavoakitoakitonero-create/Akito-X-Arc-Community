//! Compiles D3D12 Memory Allocator and the layer's two C functions over it (`d3d12ma/`), for
//! `src/texheap.rs`. Only a Windows target has D3D12.

fn main() {
    println!("cargo:rerun-if-changed=d3d12ma");
    // The directory line covers files added or removed; these name the files
    // compiled below and the header both of them include, so an edit of one
    // reruns the build even where a directory timestamp would not.
    println!("cargo:rerun-if-changed=d3d12ma/D3D12MemAlloc.cpp");
    println!("cargo:rerun-if-changed=d3d12ma/D3D12MemAlloc.h");
    println!("cargo:rerun-if-changed=d3d12ma/shim.cpp");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Build the depth-only Alchemist program from its corresponding HLSL.
    println!("cargo:rerun-if-changed=src/pipeline/empty_ps.hlsl");
    let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("empty_ps.dxil");
    let status = std::process::Command::new("dxc.exe")
        .args(["-T", "ps_6_5", "-E", "main", "-Fo"]).arg(path)
        .arg("src/pipeline/empty_ps.hlsl").status().expect("Windows SDK dxc.exe required");
    assert!(status.success(), "empty pixel shader compilation failed");
    println!("cargo:rerun-if-changed=src/xe2_scatter.hlsl");
    let scatter = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("bm4_scatter.dxil");
    let status = std::process::Command::new("dxc.exe")
        .args(["-T", "cs_6_6", "-E", "main", "-O3", "-WX", "-D", "GROUP_WIDTH=32", "-D", "AKITO_WIDE=1", "-Fo"])
        .arg(scatter).arg("src/xe2_scatter.hlsl").status().expect("Windows SDK dxc.exe required on PATH");
    assert!(status.success(), "B580 small heap shader compilation failed");
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        // Avoid MSVC 17.10+ constexpr std::mutex ABI break (0xc0000005 in MSVCP140.dll!_Mtx_lock
        // on machines with Visual C++ Redistributable < 14.40).
        .define("_DISABLE_CONSTEXPR_MUTEX_CONSTRUCTOR", None)
        .include("d3d12ma")
        .file("d3d12ma/D3D12MemAlloc.cpp")
        .file("d3d12ma/shim.cpp")
        .warnings(false);
    // The shim catches what its counts throw (`d3d12ma/shim.cpp`); without
    // `/EHsc` MSVC catches it but runs no destructor on the way, so a lock
    // taken by a guard stays taken. GCC and Clang unwind by default.
    // (LarpCity PR #5691.)
    if build.get_compiler().is_like_msvc() {
        build.flag("/EHsc");
    }
    build.compile("larp_d3d12ma");
}
