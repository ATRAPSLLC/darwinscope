//! Imports integration tests.
//!
//! Two fixtures cover both bind encodings:
//!
//! - `hello-arm64-legacy` (built with `-Wl,-no_fixup_chains`) carries
//!   `LC_DYLD_INFO_ONLY` bind opcodes (decoded by goblin).
//! - `hello-arm64` (default modern link) carries
//!   `LC_DYLD_CHAINED_FIXUPS` (decoded by [`darwinscope::fixup`]
//!   and folded into [`MachoBinary::imports`]).
//!
//! Snapshot tests in `tests/snapshots.rs` cover the full per-row
//! values; tests here pin the merge invariants and the
//! file-offset / vm-address round-trip.

#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing
)]

use std::path::Path;

use darwinscope::MachoBinary;

const LEGACY_PATH: &str = "tests/samples/synthesized/hello-cli/hello-arm64-legacy";
const CHAINED_PATH: &str = "tests/samples/synthesized/hello-cli/hello-arm64";

fn read(path: &str) -> Vec<u8> {
    std::fs::read(Path::new(path)).unwrap()
}

#[test]
fn legacy_bind_opcodes_yield_puts() {
    let bytes = read(LEGACY_PATH);
    let bin = MachoBinary::parse(&bytes).unwrap();
    let imports: Vec<_> = bin.imports().collect();
    assert!(
        !imports.is_empty(),
        "legacy fixture must produce >0 imports"
    );
    let puts = imports
        .iter()
        .find(|i| i.name == "_puts")
        .expect("_puts must be bound");
    assert_eq!(puts.dylib, "/usr/lib/libSystem.B.dylib");
    assert!(!puts.is_lazy || puts.size == 8); // lazy stubs are 8 bytes
}

#[test]
fn legacy_bind_addresses_translate_to_file_offsets() {
    let bytes = read(LEGACY_PATH);
    let bin = MachoBinary::parse(&bytes).unwrap();
    for imp in bin.imports() {
        let off = bin
            .vm_to_file_offset(imp.address)
            .expect("import address must be mappable");
        assert_eq!(
            off, imp.offset,
            "import {} offset/address disagree",
            imp.name
        );
    }
}

#[test]
fn chained_fixup_binary_imports_includes_chained_binds() {
    let bytes = read(CHAINED_PATH);
    let bin = MachoBinary::parse(&bytes).unwrap();
    let imports: Vec<_> = bin.imports().collect();
    assert!(
        imports.iter().any(|i| i.name == "_puts"),
        "chained-fixup binary must yield _puts via the chained path; got {imports:?}"
    );
}

#[test]
fn chained_binary_imports_match_chained_binds() {
    let bytes = read(CHAINED_PATH);
    let bin = MachoBinary::parse(&bytes).unwrap();
    let chained_names: Vec<&str> = bin.chained_binds().map(|b| b.name()).collect();
    let import_names: Vec<&str> = bin.imports().map(|i| i.name).collect();
    for n in &chained_names {
        assert!(
            import_names.contains(n),
            "chained bind {n:?} missing from imports(); got {import_names:?}"
        );
    }
}

#[test]
fn chained_imports_offset_matches_vm_to_file_offset() {
    let bytes = read(CHAINED_PATH);
    let bin = MachoBinary::parse(&bytes).unwrap();
    for imp in bin.imports() {
        let computed = bin.vm_to_file_offset(imp.address).unwrap_or(0);
        assert_eq!(
            imp.offset, computed,
            "import {} address/offset mismatch",
            imp.name
        );
    }
}

#[test]
fn chained_imports_carry_dylib_path() {
    let bytes = read(CHAINED_PATH);
    let bin = MachoBinary::parse(&bytes).unwrap();
    let mut count = 0;
    for imp in bin.imports() {
        assert!(!imp.dylib.is_empty(), "import {} has empty dylib", imp.name);
        count += 1;
    }
    assert!(count >= 1);
}

/// The legacy fixture's bind rows are the rows goblin's interpreter
/// states for it (an independent decoder of the same opcodes).
#[test]
fn legacy_binds_match_goblin() {
    let bytes = read(LEGACY_PATH);
    let bin = MachoBinary::parse(&bytes).unwrap();
    let ours: Vec<_> = bin
        .imports()
        .map(|i| {
            (
                i.name,
                i.dylib,
                i.address,
                i.is_lazy,
                i.is_weak,
                i.addend,
                i.bind_offset,
            )
        })
        .collect();
    let goblin = goblin::mach::MachO::parse(&bytes, 0).unwrap();
    let theirs: Vec<_> = goblin
        .imports()
        .unwrap()
        .into_iter()
        .map(|i| {
            (
                i.name,
                i.dylib,
                i.address,
                i.is_lazy,
                i.is_weak,
                i.addend,
                i.start_of_sequence_offset,
            )
        })
        .collect();
    assert!(!theirs.is_empty());
    assert_eq!(ours, theirs);
}

#[test]
fn i386_symbol_stubs_expose_reserved_fields_indirect_symbols_and_dylib() {
    // Minimal 32-bit i386 Mach-O with:
    //   LC_SEGMENT (__TEXT with __text + __symbol_stub, reserved1=0, reserved2=5)
    //   LC_LOAD_DYLIB (/usr/lib/libSystem.B.dylib, ordinal 1)
    //   LC_SYMTAB (two undefined external symbols: _puts, _exit, both ordinal 1)
    //   LC_DYSYMTAB (indirect symbols: [0, 1, 0x8000_0000 (LOCAL)])
    const MH_MAGIC: u32 = 0xfeed_face;
    const CPU_TYPE_X86: u32 = 7;
    const MH_EXECUTE: u32 = 2;
    const MH_TWOLEVEL: u32 = 0x80;
    const LC_SEGMENT: u32 = 0x1;
    const LC_SYMTAB: u32 = 0x2;
    const LC_DYSYMTAB: u32 = 0xb;
    const LC_LOAD_DYLIB: u32 = 0xc;
    const S_SYMBOL_STUBS: u32 = 0x8;
    const S_ATTR_PURE_INSTRUCTIONS: u32 = 0x8000_0000;

    fn name16(s: &str) -> [u8; 16] {
        let mut buf = [0u8; 16];
        buf[..s.len()].copy_from_slice(s.as_bytes());
        buf
    }

    let text_off: u32 = 0x400;
    let stub_off: u32 = 0x420;
    let stub_size: u32 = 15; // 3 stubs * 5 bytes
    let symoff: u32 = 0x500;
    let indirectsymoff: u32 = 0x540;
    let stroff: u32 = 0x560;
    let strtab = b"\0_puts\0_exit\0";
    let dylib_path = b"/usr/lib/libSystem.B.dylib\0";
    let dylib_cmdsize = (24 + dylib_path.len() + 3) & !3;

    let mut cmds = Vec::new();
    // LC_SEGMENT: header (56) + 2 sections (2 * 68 = 136) = 192
    cmds.extend_from_slice(&LC_SEGMENT.to_le_bytes());
    cmds.extend_from_slice(&192u32.to_le_bytes());
    cmds.extend_from_slice(&name16("__TEXT"));
    cmds.extend_from_slice(&0x1000u32.to_le_bytes()); // vmaddr
    cmds.extend_from_slice(&0x1000u32.to_le_bytes()); // vmsize
    cmds.extend_from_slice(&0u32.to_le_bytes()); // fileoff
    cmds.extend_from_slice(&0x1000u32.to_le_bytes()); // filesize
    cmds.extend_from_slice(&5u32.to_le_bytes()); // maxprot
    cmds.extend_from_slice(&5u32.to_le_bytes()); // initprot
    cmds.extend_from_slice(&2u32.to_le_bytes()); // nsects
    cmds.extend_from_slice(&0u32.to_le_bytes()); // flags
    // Section 0: __text
    cmds.extend_from_slice(&name16("__text"));
    cmds.extend_from_slice(&name16("__TEXT"));
    cmds.extend_from_slice(&(0x1000 + text_off).to_le_bytes());
    cmds.extend_from_slice(&1u32.to_le_bytes());
    cmds.extend_from_slice(&text_off.to_le_bytes());
    cmds.extend_from_slice(&0u32.to_le_bytes()); // align
    cmds.extend_from_slice(&0u32.to_le_bytes()); // reloff
    cmds.extend_from_slice(&0u32.to_le_bytes()); // nreloc
    cmds.extend_from_slice(&S_ATTR_PURE_INSTRUCTIONS.to_le_bytes());
    cmds.extend_from_slice(&0u32.to_le_bytes()); // reserved1
    cmds.extend_from_slice(&0u32.to_le_bytes()); // reserved2
    // Section 1: __symbol_stub
    cmds.extend_from_slice(&name16("__symbol_stub"));
    cmds.extend_from_slice(&name16("__TEXT"));
    cmds.extend_from_slice(&(0x1000 + stub_off).to_le_bytes());
    cmds.extend_from_slice(&stub_size.to_le_bytes());
    cmds.extend_from_slice(&stub_off.to_le_bytes());
    cmds.extend_from_slice(&0u32.to_le_bytes());
    cmds.extend_from_slice(&0u32.to_le_bytes());
    cmds.extend_from_slice(&0u32.to_le_bytes());
    cmds.extend_from_slice(&(S_SYMBOL_STUBS | S_ATTR_PURE_INSTRUCTIONS).to_le_bytes());
    cmds.extend_from_slice(&0u32.to_le_bytes()); // reserved1 = start index in indirect table
    cmds.extend_from_slice(&5u32.to_le_bytes()); // reserved2 = stub stride (5 bytes)

    // LC_LOAD_DYLIB
    cmds.extend_from_slice(&LC_LOAD_DYLIB.to_le_bytes());
    cmds.extend_from_slice(&(dylib_cmdsize as u32).to_le_bytes());
    cmds.extend_from_slice(&24u32.to_le_bytes()); // name offset
    cmds.extend_from_slice(&0u32.to_le_bytes()); // timestamp
    cmds.extend_from_slice(&0u32.to_le_bytes()); // current_version
    cmds.extend_from_slice(&0u32.to_le_bytes()); // compatibility_version
    cmds.extend_from_slice(dylib_path);
    cmds.resize(cmds.len() + (dylib_cmdsize - 24 - dylib_path.len()), 0);

    // LC_SYMTAB (24 bytes)
    cmds.extend_from_slice(&LC_SYMTAB.to_le_bytes());
    cmds.extend_from_slice(&24u32.to_le_bytes());
    cmds.extend_from_slice(&symoff.to_le_bytes());
    cmds.extend_from_slice(&2u32.to_le_bytes()); // nsyms
    cmds.extend_from_slice(&stroff.to_le_bytes());
    cmds.extend_from_slice(&(strtab.len() as u32).to_le_bytes());

    // LC_DYSYMTAB (80 bytes)
    cmds.extend_from_slice(&LC_DYSYMTAB.to_le_bytes());
    cmds.extend_from_slice(&80u32.to_le_bytes());
    for _ in 0..12 {
        cmds.extend_from_slice(&0u32.to_le_bytes());
    }
    cmds.extend_from_slice(&indirectsymoff.to_le_bytes());
    cmds.extend_from_slice(&3u32.to_le_bytes()); // nindirectsyms
    for _ in 0..4 {
        cmds.extend_from_slice(&0u32.to_le_bytes());
    }

    let mut image = vec![0u8; 0x1000];
    // 32-bit mach_header (28 bytes)
    image[0..4].copy_from_slice(&MH_MAGIC.to_le_bytes());
    image[4..8].copy_from_slice(&CPU_TYPE_X86.to_le_bytes());
    image[8..12].copy_from_slice(&3u32.to_le_bytes()); // CPU_SUBTYPE_I386_ALL
    image[12..16].copy_from_slice(&MH_EXECUTE.to_le_bytes());
    image[16..20].copy_from_slice(&4u32.to_le_bytes()); // ncmds
    image[20..24].copy_from_slice(&(cmds.len() as u32).to_le_bytes());
    image[24..28].copy_from_slice(&MH_TWOLEVEL.to_le_bytes());
    image[28..28 + cmds.len()].copy_from_slice(&cmds);

    // __text: ret (0xc3), __symbol_stub: hlt (0xf4) * 15
    image[text_off as usize] = 0xc3;
    image[stub_off as usize..stub_off as usize + stub_size as usize].fill(0xf4);

    // Two 32-bit nlist entries (12 bytes each): n_strx, n_type=N_EXT(1), n_sect=0, n_desc=0x0100, n_value=0
    let mut write_nlist = |at: usize, strx: u32, desc: u16| {
        image[at..at + 4].copy_from_slice(&strx.to_le_bytes());
        image[at + 4] = 0x01; // N_UNDF | N_EXT
        image[at + 5] = 0;
        image[at + 6..at + 8].copy_from_slice(&desc.to_le_bytes());
        image[at + 8..at + 12].copy_from_slice(&0u32.to_le_bytes());
    };
    write_nlist(symoff as usize, 1, 0x0100); // "_puts", dylib ordinal 1
    write_nlist(symoff as usize + 12, 7, 0x0100); // "_exit", dylib ordinal 1

    // Indirect symbol table: [0, 1, INDIRECT_SYMBOL_LOCAL]
    let indirect = [0u32, 1u32, 0x8000_0000u32];
    for (i, entry) in indirect.iter().enumerate() {
        let at = indirectsymoff as usize + i * 4;
        image[at..at + 4].copy_from_slice(&entry.to_le_bytes());
    }
    image[stroff as usize..stroff as usize + strtab.len()].copy_from_slice(strtab);

    let bin = MachoBinary::parse(&image).unwrap();
    let stub_sect = bin
        .sections()
        .find(|s| s.sectname() == "__symbol_stub")
        .expect("__symbol_stub section present");
    assert_eq!(stub_sect.reserved1(), 0);
    assert_eq!(stub_sect.reserved2(), 5);
    assert_eq!(bin.indirect_symbols(), vec![0, 1, 0x8000_0000]);

    let sym0 = bin.symbol_at(0).expect("symbol 0");
    assert_eq!(sym0.name(), "_puts");
    assert_eq!(sym0.dylib_ordinal(), 1);
    let sym1 = bin.symbol_at(1).expect("symbol 1");
    assert_eq!(sym1.name(), "_exit");
    assert_eq!(sym1.dylib_ordinal(), 1);
    assert!(bin.symbol_at(2).is_none());

    assert_eq!(bin.dylib_at_ordinal(1), Some("/usr/lib/libSystem.B.dylib"));
    assert_eq!(bin.dylib_at_ordinal(0), None);
    assert_eq!(bin.dylib_at_ordinal(2), None);
}
