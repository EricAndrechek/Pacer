// SPDX-License-Identifier: MIT
//! Compiles the window's Slint markup into Rust, in the Cupertino style, as the Mac app looks.

fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("cupertino".into());
    if let Err(error) = slint_build::compile_with_config("ui/window.slint", config) {
        println!("cargo::error={error}");
    }
}
