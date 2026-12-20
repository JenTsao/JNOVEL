use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");

    let out_dir = PathBuf::from("../../desktop/src/Jnovel.Interop/Generated");
    fs::create_dir_all(&out_dir).expect("failed to create C# generated directory");

    let out_file = out_dir.join("NativeMethods.g.cs");
    csbindgen::Builder::default()
        .input_extern_file("src/lib.rs")
        .csharp_dll_name("jnovel_ffi")
        .csharp_namespace("Jnovel.Interop.Native")
        .csharp_class_name("NativeMethods")
        .csharp_use_function_pointer(false)
        .generate_csharp_file(&out_file)
        .expect("failed to generate C# P/Invoke bindings via csbindgen");
}
