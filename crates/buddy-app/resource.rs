// What Windows shows of a program file: the logo as its icon, and its name
// and version. Written as a compiled resource (.res), which the linker takes
// as it is, so no resource compiler is needed. Shared by the build scripts of
// buddy-app and buddy-setup.

use std::path::Path;

/// One entry: its header and data, each ending on 4 bytes.
fn entry(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for n in [0xffff, kind, 0xffff, id] {
        out.extend(n.to_le_bytes());
    }
    // Data version; memory flags; language (US English); version; notes.
    out.extend(0u32.to_le_bytes());
    out.extend(0x1030u16.to_le_bytes());
    out.extend(0x0409u16.to_le_bytes());
    out.extend([0; 8]);
    out.extend(data);
    pad(out);
}

fn pad(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// A block of the version information: length, value length, whether it is
/// text, name, value, blocks inside.
fn block(name: &str, value: &[u8], text: bool, inside: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0, 0];
    let n = if text { value.len() / 2 } else { value.len() };
    b.extend((n as u16).to_le_bytes());
    b.extend(u16::from(text).to_le_bytes());
    b.extend(wide(name));
    pad(&mut b);
    b.extend(value);
    for i in inside {
        pad(&mut b);
        b.extend(i);
    }
    let all = b.len() as u16;
    b[..2].copy_from_slice(&all.to_le_bytes());
    b
}

fn version(name: &str, v: &str) -> Vec<u8> {
    let n: Vec<u32> = v.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let (high, low) = (n[0] << 16 | n[1], n[2] << 16);
    let fixed: Vec<u8> = [
        0xfeef_04bd,
        0x1_0000,
        high,
        low,
        high,
        low,
        0x3f,
        0,
        0x4_0004, // Windows
        1,        // a program
        0,
        0,
        0,
    ]
    .iter()
    .flat_map(|n: &u32| n.to_le_bytes())
    .collect();
    let strings: Vec<Vec<u8>> = [
        ("FileDescription", name),
        ("FileVersion", v),
        ("ProductName", "Buddy"),
        ("ProductVersion", v),
    ]
    .iter()
    .map(|(k, s)| block(k, &wide(s), true, &[]))
    .collect();
    let table = block("040904b0", &[], true, &strings);
    block(
        "VS_VERSION_INFO",
        &fixed,
        false,
        &[
            block("StringFileInfo", &[], true, &[table]),
            block(
                "VarFileInfo",
                &[],
                true,
                &[block("Translation", &[0x09, 0x04, 0xb0, 0x04], false, &[])],
            ),
        ],
    )
}

/// The resources of a program `name`d so, in `v`ersion "a.b.c", with the
/// icon file's pictures.
fn resources(ico: &[u8], name: &str, v: &str) -> Vec<u8> {
    let mut out = Vec::new();
    // Every such file starts with an empty entry.
    out.extend(0u32.to_le_bytes());
    out.extend(32u32.to_le_bytes());
    out.extend([0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0]);
    out.extend([0; 16]);
    let count = usize::from(ico[4]);
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let e = &ico[6 + 16 * i..22 + 16 * i];
        let n = |at: usize| u32::from_le_bytes(e[at..at + 4].try_into().unwrap()) as usize;
        let id = i as u16 + 1;
        entry(&mut out, 3, id, &ico[n(12)..n(12) + n(8)]);
        group.extend(&e[..12]);
        group.extend(id.to_le_bytes());
    }
    entry(&mut out, 14, 1, &group);
    entry(&mut out, 16, 1, &version(name, v));
    out
}

/// Gives this package's programs the manifest, the logo and `name`.
pub fn embed(name: &str) {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (manifest, ico) = (
        here.join("../buddy-app/buddy.manifest"),
        here.join("../../assets/buddy.ico"),
    );
    for f in [&manifest, &ico] {
        println!("cargo:rerun-if-changed={}", f.display());
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
    let ico = std::fs::read(&ico).expect("assets/buddy.ico");
    let res = Path::new(&std::env::var("OUT_DIR").unwrap()).join("buddy.res");
    let v = std::env::var("CARGO_PKG_VERSION").unwrap();
    std::fs::write(&res, resources(&ico, name, &v)).expect("writing the resources");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}
