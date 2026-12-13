extern crate cbindgen;

use std::env;
use std::fs;
use std::path::PathBuf;

// https://michael-f-bryan.github.io/rust-ffi-guide/cbindgen.html

fn main() {
    let crate_dir = env::var("CARGO_MANIFEST_DIR").unwrap();

    let package_name = env::var("CARGO_PKG_NAME").unwrap();
    let package_version = env::var("CARGO_PKG_VERSION").unwrap();
    let target = target_dir();

    let output_file = target.join(format!("{package_name}.h"));

    cbindgen::generate(crate_dir)
        .expect("Unable to generate bindings")
        .write_to_file(output_file);

    fs::create_dir_all(&target).expect("Unable to create target directory for hams.pc");
    let pc_file = target.join(format!("{package_name}.pc"));
    let pc_content = format!(
        "\
prefix=${{pcfiledir}}/../..
exec_prefix=${{prefix}}
libdir=${{exec_prefix}}/lib
includedir=${{prefix}}/include

Name: {package_name}
Description: HaMS (Health and Monitoring System) C-ABI shared library
Version: {package_version}
Libs: -L${{libdir}} -Wl,-rpath,${{libdir}} -lhams
Libs.private: -lpthread -ldl -lm
Cflags: -I${{includedir}}
"
    );

    if fs::read_to_string(&pc_file).ok().as_deref() != Some(pc_content.as_str()) {
        fs::write(&pc_file, pc_content).expect("Unable to write hams.pc");
    }
}

fn target_dir() -> PathBuf {
    if let Ok(target) = env::var("CARGO_TARGET_DIR") {
        PathBuf::from(target)
    } else {
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("target")
    }
}
