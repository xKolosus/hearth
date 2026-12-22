//! Where a Windows program ends inside its file: the installer's payload stands after the program's own bytes, and a
//! code signature after the payload.

/// The two places a packed program needs to know about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// The end of the last section: anything after it is not the program.
    pub program_end: usize,
    /// Where the signature (the certificate table) starts, in a signed file.
    pub signature: Option<usize>,
}

/// Reads the layout of the 64-bit program in `file`; `None` if it is not one.
pub fn layout(file: &[u8]) -> Option<Layout> {
    let header = u32_at(file, 0x3C)? as usize;
    if file.get(header..header + 4)? != b"PE\0\0" {
        return None;
    }
    let coff = header + 4;
    let sections = u16_at(file, coff + 2)? as usize;
    let optional = coff + 20;
    if u16_at(file, optional)? != 0x20B {
        return None;
    }
    let first_section = optional + u16_at(file, coff + 16)? as usize;
    let mut program_end = 0;
    for i in 0..sections {
        let section = first_section + i * 40;
        let size = u32_at(file, section + 16)? as usize;
        program_end = program_end.max(u32_at(file, section + 20)? as usize + size);
    }
    // The fifth data directory; unlike the others its address is an offset into the file.
    let security = optional + 112 + 4 * 8;
    let signature = u32_at(file, security)? as usize;
    Some(Layout { program_end, signature: (signature != 0).then_some(signature) })
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

/// A tiny made-up program for the tests: headers and one section, `signature` as its certificate table's offset.
#[cfg(test)]
pub fn fake_program(signature: u32) -> Vec<u8> {
    let mut b = vec![0u8; 0x400];
    b[0x3C] = 0x80;
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    b[0x86] = 1; // one section
    b[0x94] = 240; // the optional header's size
    b[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
    b[0x98 + 112 + 32..0x98 + 112 + 36].copy_from_slice(&signature.to_le_bytes());
    let section = 0x98 + 240;
    b[section + 16..section + 20].copy_from_slice(&0x200u32.to_le_bytes());
    b[section + 20..section + 24].copy_from_slice(&0x200u32.to_le_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_says_where_it_ends_and_whether_it_is_signed() {
        assert_eq!(layout(&fake_program(0)), Some(Layout { program_end: 0x400, signature: None }));
        assert_eq!(layout(&fake_program(0x500)).unwrap().signature, Some(0x500));
        assert_eq!(layout(b"not a program"), None);
        assert_eq!(layout(&fake_program(0)[..0x90]), None, "a cut header");
    }

    #[cfg(windows)]
    #[test]
    fn a_real_program_holds_nothing_after_its_sections() {
        let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(layout(&me).unwrap().program_end, me.len());
    }
}
