//! Bare-metal templates: operating system / kernel and embedded firmware.

use std::path::Path;

use super::{TemplateError, fill, package_manifest, write_file};
use super::apps::write_readme;

pub(super) fn kernel(root: &Path, name: &str) -> Result<(), TemplateError> {
    let manifest = format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[dependencies]

[profile.dev]
panic = "abort"

[profile.release]
panic = "abort"
"#
    );
    write_file(root, "Cargo.toml", &manifest)?;

    write_file(
        root,
        ".cargo/config.toml",
        r#"[build]
# Bare-metal target: no OS, no std. Install it once with:
#   rustup target add x86_64-unknown-none
target = "x86_64-unknown-none"
"#,
    )?;

    write_file(
        root,
        "src/main.rs",
        &fill(
            r#"//! __NAME__ - a `no_std` operating system kernel skeleton.
//!
//! Start by bringing up a serial console for early debugging, then add
//! interrupt handling, memory management and a scheduler in separate modules.

#![no_std]
#![no_main]

use core::panic::PanicInfo;

/// Kernel entry point. A bootloader (Limine, the `bootloader` crate, ...)
/// jumps here in 64-bit long mode.
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // TODO: initialize serial output, GDT/IDT, paging, heap and scheduler.
    hlt_loop()
}

fn hlt_loop() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    hlt_loop()
}
"#,
            name,
        ),
    )?;

    write_readme(
        root,
        name,
        "A `no_std` kernel skeleton for x86_64 (see `.cargo/config.toml`). The produced ELF is a kernel image and needs a bootloader to run.",
        "rustup target add x86_64-unknown-none\ncargo build",
    )
}

pub(super) fn embedded(root: &Path, name: &str) -> Result<(), TemplateError> {
    let manifest = package_manifest(name, "cortex-m-rt = \"0.7\"\npanic-halt = \"1.0\"", "");
    write_file(root, "Cargo.toml", &manifest)?;

    write_file(
        root,
        ".cargo/config.toml",
        r#"[build]
# Cortex-M4F target. Install it once with:
#   rustup target add thumbv7em-none-eabihf
target = "thumbv7em-none-eabihf"

[target.thumbv7em-none-eabihf]
rustflags = ["-C", "link-arg=-Tlink.x"]
# To flash and debug, install probe-rs and uncomment:
# runner = "probe-rs run --chip <YOUR-CHIP>"
"#,
    )?;

    write_file(
        root,
        "memory.x",
        r#"/* Adjust to the memory map of your microcontroller. */
MEMORY
{
  FLASH : ORIGIN = 0x08000000, LENGTH = 256K
  RAM   : ORIGIN = 0x20000000, LENGTH = 64K
}
"#,
    )?;

    write_file(
        root,
        "build.rs",
        r#"use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out.join("memory.x"), include_bytes!("memory.x")).expect("write memory.x");
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");
}
"#,
    )?;

    write_file(
        root,
        "src/main.rs",
        &fill(
            r#"//! __NAME__ - Cortex-M firmware skeleton.
//!
//! Replace the busy loop with peripheral init and your application state
//! machine. `cortex-m-rt` provides the vector table and `#[entry]`.

#![no_std]
#![no_main]

use cortex_m_rt::entry;
use panic_halt as _;

#[entry]
fn main() -> ! {
    // Initialize clocks, GPIO, peripherals...
    loop {
        // Wait for interrupt once an interrupt source is configured.
    }
}
"#,
            name,
        ),
    )?;

    write_readme(
        root,
        name,
        "A `no_std` Cortex-M firmware skeleton. Edit `memory.x` for your chip and set a runner in `.cargo/config.toml`.",
        "rustup target add thumbv7em-none-eabihf\ncargo build",
    )
}
