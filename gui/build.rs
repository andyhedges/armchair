//! Gives the Windows program its icon and name. Does nothing for other systems.

use std::{env, io};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("FileDescription", "Armchair Remote")
            .set("ProductName", "Armchair Remote")
            .compile()?;
    }
    Ok(())
}
