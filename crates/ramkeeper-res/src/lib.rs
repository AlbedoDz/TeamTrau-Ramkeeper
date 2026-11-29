//! Emits `resources.o`: a COFF object (x86-64) holding a `.rsrc` section with
//! an application icon, `VS_VERSION_INFO` and an application manifest, then asks
//! cargo to link it. Needed because the GNU toolchain ships no `windres`.
//! Use from a `build.rs`: `ramkeeper_res::emit("Description")`.

use std::path::PathBuf;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u32 = 0x0409;
const ICON_SIZES: [u32; 3] = [16, 32, 48];

fn u16le(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn u32le(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn utf16z(v: &mut Vec<u8>, s: &str) {
    for c in s.encode_utf16() {
        u16le(v, c);
    }
    u16le(v, 0);
}

// ---------------------------------------------------------------- icon

/// A green rounded square with a white "memory module" glyph, as a 32-bit DIB.
fn icon_dib(size: u32) -> Vec<u8> {
    let s = size as i32;
    let radius = (s / 5).max(2);
    let inside_rounded = |x: i32, y: i32| {
        let cx = x.clamp(radius, s - 1 - radius);
        let cy = y.clamp(radius, s - 1 - radius);
        (x - cx) * (x - cx) + (y - cy) * (y - cy) <= radius * radius
    };
    let glyph = |x: i32, y: i32| {
        let body = x >= s * 15 / 100 && x < s * 85 / 100 && y >= s * 30 / 100 && y < s * 64 / 100;
        let hole = x >= s * 23 / 100 && x < s * 77 / 100 && y >= s * 38 / 100 && y < s * 56 / 100;
        let pins = y >= s * 64 / 100 && y < s * 78 / 100 && (0..5).any(|i| {
            let left = s * (20 + i * 15) / 100;
            x >= left && x < left + (s * 8 / 100).max(1)
        });
        (body && !hole) || pins
    };

    let mut v = Vec::new();
    u32le(&mut v, 40); // BITMAPINFOHEADER
    u32le(&mut v, size);
    u32le(&mut v, size * 2); // XOR + AND mask
    u16le(&mut v, 1);
    u16le(&mut v, 32);
    for _ in 0..6 {
        u32le(&mut v, 0);
    }
    for y in (0..s).rev() {
        for x in 0..s {
            let px: [u8; 4] = if !inside_rounded(x, y) {
                [0, 0, 0, 0]
            } else if glyph(x, y) {
                [0xFF, 0xFF, 0xFF, 0xFF]
            } else {
                [0x40, 0x80, 0x00, 0xFF] // B, G, R, A = (0, 128, 64)
            };
            v.extend_from_slice(&px);
        }
    }
    let mask_row = (size.div_ceil(32) * 4) as usize;
    v.extend(std::iter::repeat_n(0u8, mask_row * size as usize));
    v
}

// ------------------------------------------------------- version info

fn ver_node(key: &str, value: &[u8], value_len: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0u8; 6];
    utf16z(&mut b, key);
    pad4(&mut b);
    b.extend_from_slice(value);
    for child in children {
        pad4(&mut b);
        b.extend_from_slice(child);
    }
    let len = b.len() as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    b[2..4].copy_from_slice(&value_len.to_le_bytes());
    b[4..6].copy_from_slice(&u16::from(text).to_le_bytes());
    b
}

fn ver_string(key: &str, value: &str) -> Vec<u8> {
    let mut v = Vec::new();
    utf16z(&mut v, value);
    ver_node(key, &v, (value.encode_utf16().count() + 1) as u16, true, &[])
}

fn version_info(version: &str, description: &str) -> Vec<u8> {
    let parts: Vec<u16> = version.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let part = |i: usize| parts.get(i).copied().unwrap_or(0) as u32;
    let ms = (part(0) << 16) | part(1);
    let ls = (part(2) << 16) | part(3);
    let mut fixed = Vec::new();
    for v in [0xFEEF04BD, 0x0001_0000, ms, ls, ms, ls, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0] {
        u32le(&mut fixed, v);
    }
    let strings = [
        ("CompanyName", "ramkeeper"),
        ("FileDescription", description),
        ("FileVersion", version),
        ("InternalName", "ramkeeper"),
        ("LegalCopyright", "MIT OR Apache-2.0"),
        ("ProductName", "ramkeeper"),
        ("ProductVersion", version),
    ];
    let table: Vec<Vec<u8>> = strings.iter().map(|(k, v)| ver_string(k, v)).collect();
    let string_table = ver_node("040904B0", &[], 0, true, &table);
    let string_file_info = ver_node("StringFileInfo", &[], 0, true, &[string_table]);
    let mut translation = Vec::new();
    u16le(&mut translation, 0x0409);
    u16le(&mut translation, 0x04B0);
    let var = ver_node("Translation", &translation, 4, false, &[]);
    let var_file_info = ver_node("VarFileInfo", &[], 0, true, &[var]);
    ver_node("VS_VERSION_INFO", &fixed, fixed.len() as u16, false, &[string_file_info, var_file_info])
}

fn manifest(version: &str) -> Vec<u8> {
    let v4 = {
        let mut p: Vec<&str> = version.split('.').collect();
        while p.len() < 4 {
            p.push("0");
        }
        p[..4].join(".")
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="ramkeeper" version="{v4}"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security>
  </trustInfo>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
</assembly>
"#
    )
    .into_bytes()
}

// ------------------------------------------------- resource tree + COFF

struct Resource {
    kind: u16,
    id: u16,
    data: Vec<u8>,
}

/// Builds the `.rsrc` section bytes and the offsets (within it) of every OffsetToData field.
fn build_section(resources: &mut [Resource]) -> (Vec<u8>, Vec<u32>) {
    resources.sort_by_key(|r| (r.kind, r.id));
    let mut kinds: Vec<u16> = resources.iter().map(|r| r.kind).collect();
    kinds.dedup();

    // Pass 1: assign offsets.
    let mut off = 16 + 8 * kinds.len() as u32;
    let mut name_dir = Vec::new();
    for &k in &kinds {
        name_dir.push(off);
        off += 16 + 8 * resources.iter().filter(|r| r.kind == k).count() as u32;
    }
    let mut lang_dir = Vec::new();
    let mut entry = Vec::new();
    for _ in resources.iter() {
        lang_dir.push(off);
        off += 24;
    }
    for _ in resources.iter() {
        entry.push(off);
        off += 16;
    }
    let mut blob = Vec::new();
    for r in resources.iter() {
        blob.push(off);
        off += (r.data.len() as u32 + 3) & !3;
    }

    // Pass 2: write.
    let dir_header = |v: &mut Vec<u8>, ids: u16| {
        u32le(v, 0); // Characteristics
        u32le(v, 0); // TimeDateStamp
        u32le(v, 0); // MajorVersion + MinorVersion
        u16le(v, 0); // NumberOfNamedEntries
        u16le(v, ids); // NumberOfIdEntries
    };
    let mut s = Vec::new();
    dir_header(&mut s, kinds.len() as u16);
    for (i, &k) in kinds.iter().enumerate() {
        u32le(&mut s, u32::from(k));
        u32le(&mut s, name_dir[i] | 0x8000_0000);
    }
    let mut index = 0;
    for &k in &kinds {
        let group: Vec<usize> = (0..resources.len()).filter(|&i| resources[i].kind == k).collect();
        dir_header(&mut s, group.len() as u16);
        for &i in &group {
            u32le(&mut s, u32::from(resources[i].id));
            u32le(&mut s, lang_dir[i] | 0x8000_0000);
        }
        index += group.len();
    }
    debug_assert_eq!(index, resources.len());
    for &data_entry in &entry {
        dir_header(&mut s, 1);
        u32le(&mut s, LANG_EN_US);
        u32le(&mut s, data_entry);
    }
    for (i, r) in resources.iter().enumerate() {
        u32le(&mut s, blob[i]); // OffsetToData: needs an ADDR32NB relocation
        u32le(&mut s, r.data.len() as u32);
        u32le(&mut s, 0);
        u32le(&mut s, 0);
    }
    for r in resources.iter() {
        s.extend_from_slice(&r.data);
        pad4(&mut s);
    }
    (s, entry)
}

fn coff_object(section: &[u8], reloc_offsets: &[u32]) -> Vec<u8> {
    const IMAGE_REL_AMD64_ADDR32NB: u16 = 3;
    let raw_ptr = 20 + 40;
    let reloc_ptr = raw_ptr + section.len() as u32;
    let sym_ptr = reloc_ptr + 10 * reloc_offsets.len() as u32;

    let mut o = Vec::new();
    u16le(&mut o, 0x8664); // Machine = AMD64
    u16le(&mut o, 1); // sections
    u32le(&mut o, 0); // timestamp
    u32le(&mut o, sym_ptr);
    u32le(&mut o, 2); // symbol + 1 aux
    u16le(&mut o, 0);
    u16le(&mut o, 0);

    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0); // VirtualSize
    u32le(&mut o, 0); // VirtualAddress
    u32le(&mut o, section.len() as u32);
    u32le(&mut o, raw_ptr);
    u32le(&mut o, reloc_ptr);
    u32le(&mut o, 0);
    u16le(&mut o, reloc_offsets.len() as u16);
    u16le(&mut o, 0);
    u32le(&mut o, 0x4030_0040); // initialised data, 4-byte aligned, readable

    o.extend_from_slice(section);
    for &r in reloc_offsets {
        u32le(&mut o, r);
        u32le(&mut o, 0); // symbol index of ".rsrc"
        u16le(&mut o, IMAGE_REL_AMD64_ADDR32NB);
    }
    // symbol table: the section symbol and its aux record
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0);
    u16le(&mut o, 1); // section number
    u16le(&mut o, 0);
    o.push(3); // IMAGE_SYM_CLASS_STATIC
    o.push(1); // one aux record
    u32le(&mut o, section.len() as u32); // aux: length
    u16le(&mut o, reloc_offsets.len() as u16);
    u16le(&mut o, 0);
    u32le(&mut o, 0);
    u16le(&mut o, 1); // aux: section number
    o.extend_from_slice(&[0, 0, 0, 0]); // aux: selection + 3 unused bytes
    u32le(&mut o, 4); // empty string table
    o
}

/// Generates the object file bytes (exposed for tests).
pub fn resource_object(version: &str, description: &str) -> Vec<u8> {
    let mut resources = Vec::new();
    let mut group = Vec::new();
    u16le(&mut group, 0);
    u16le(&mut group, 1);
    u16le(&mut group, ICON_SIZES.len() as u16);
    for (i, &size) in ICON_SIZES.iter().enumerate() {
        let id = i as u16 + 1;
        let dib = icon_dib(size);
        group.push(size as u8);
        group.push(size as u8);
        group.push(0);
        group.push(0);
        u16le(&mut group, 1);
        u16le(&mut group, 32);
        u32le(&mut group, dib.len() as u32);
        u16le(&mut group, id);
        resources.push(Resource { kind: RT_ICON, id, data: dib });
    }
    resources.push(Resource { kind: RT_GROUP_ICON, id: 1, data: group });
    resources.push(Resource { kind: RT_VERSION, id: 1, data: version_info(version, description) });
    resources.push(Resource { kind: RT_MANIFEST, id: 1, data: manifest(version) });
    let (section, relocs) = build_section(&mut resources);
    coff_object(&section, &relocs)
}

/// Call from `build.rs`. Does nothing for targets other than x86-64 Windows.
pub fn emit(description: &str) {
    println!("cargo:rerun-if-changed=build.rs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if os != "windows" || arch != "x86_64" {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("resources.o");
    std::fs::write(&out, resource_object(&version, description)).expect("write resources.o");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_has_coff_header_and_consistent_sizes() {
        let o = resource_object("0.1.0", "test");
        assert_eq!(&o[0..2], &0x8664u16.to_le_bytes());
        let sym_ptr = u32::from_le_bytes(o[8..12].try_into().unwrap()) as usize;
        // symbol table (2 x 18 bytes) + 4-byte string table end the file
        assert_eq!(o.len(), sym_ptr + 36 + 4);
    }

    #[test]
    fn icon_dib_sizes() {
        for s in ICON_SIZES {
            let d = icon_dib(s);
            let mask = (s.div_ceil(32) * 4 * s) as usize;
            assert_eq!(d.len(), 40 + (s * s * 4) as usize + mask);
        }
    }

    #[test]
    fn manifest_requests_as_invoker_and_has_four_part_version() {
        let m = String::from_utf8(manifest("0.1.0")).unwrap();
        assert!(m.contains("asInvoker"));
        assert!(m.contains("version=\"0.1.0.0\""));
    }
}
