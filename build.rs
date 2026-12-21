#[path = "src/mark.rs"]
mod mark;
use std::{env, fs, path::PathBuf, process::Command};
fn resource(buf: &mut Vec<u8>, kind: u16, id: u16, bytes: &[u8]) {
    for n in [
        bytes.len() as u32,
        32,
        65535 | ((kind as u32) << 16),
        65535 | ((id as u32) << 16),
        0,
        0x1030,
        0,
        0,
    ] {
        buf.extend(n.to_le_bytes());
    }
    buf.extend(bytes);
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}
fn main() {
    println!("cargo:rerun-if-changed=src/mark.rs");
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut res = vec![];
    resource(&mut res, 0, 0, &[]);
    res[20] = 0;
    res[21] = 0;
    let mut group = vec![0, 0, 1, 0, 5, 0];
    for (id, n) in (1u16..).zip([16usize, 24, 32, 48, 128]) {
        let mut dib = vec![];
        for v in [40, n as u32, n as u32 * 2, 0x200001, 0, 0, 0, 0, 0, 0] {
            dib.extend(v.to_le_bytes());
        }
        for row in mark::mark(n).chunks(n * 4).rev() {
            for p in row.chunks(4) {
                dib.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        dib.resize(dib.len() + n.div_ceil(32) * 4 * n, 0);
        resource(&mut res, 3, id, &dib);
        group.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((dib.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    resource(&mut res, 14, 1, &group);
    let file = out.join("serein.res");
    fs::write(&file, res).unwrap();
    if env::var("CARGO_CFG_TARGET_ENV").unwrap() == "gnu" {
        let obj = out.join("icon.o");
        assert!(
            Command::new("windres")
                .args(["-J", "res", "-O", "coff"])
                .arg(file)
                .arg(&obj)
                .status()
                .unwrap()
                .success()
        );
        println!("cargo:rustc-link-arg={}", obj.display());
    } else {
        println!("cargo:rustc-link-arg={}", file.display());
    }
}
