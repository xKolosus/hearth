//! What the installer carries: Hearth's four programs, compressed, after its own bytes.
//!
//! ```text
//! [this program][file 1][file 2][file 3][file 4][index, JSON][trailer][signature, if any]
//! ```
//!
//! The index holds the version and, for every file, where it stands, its size and its SHA-256, packed and unpacked. The trailer has a fixed
//! size: the index's place and own SHA-256, then [`MAGIC`]. So a changed byte anywhere is noticed before anything is
//! written to disk, and a file cut short is told from a setup program that never had a payload, because bytes follow
//! the program's last section (see [`crate::pe`]).
//!
//! **Code signing.** `signtool` appends the certificate table to the end of the file, on an 8-byte boundary, and
//! writes its offset in the program's header. Sign after packing: the signature then covers the payload too. The
//! trailer is no longer at the end, so it is looked for right before the certificate table, past at most 7 bytes of
//! padding. The copy left in the install folder to uninstall with ([`Payload::program`]) is cut before the payload and
//! is not signed: to have it signed as well, it would have to be signed on its own and packed as a fifth file.

use crate::pe;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use hearth_core::gateway::sha256;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::Path;

/// The programs an installer carries. Nothing else is accepted from a payload, so an index cannot name a path.
pub const PROGRAMS: [&str; 4] = ["hearth-desktop.exe", "hearth.exe", "hearth-tray.exe", "hearth-mcp.exe"];

const MAGIC: &[u8; 16] = b"HearthPayload\0v1";
/// The index's offset and length (u64 each), its SHA-256, and the magic.
const TRAILER: usize = 8 + 8 + 32 + 16;
/// The certificate table starts on an 8-byte boundary.
const MAX_PADDING: usize = 7;
/// Far above any Hearth program: a damaged size must not ask for all the memory.
const MAX_FILE: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadError {
    /// The setup program as cargo builds it, before `pack`.
    Missing,
    /// Cut short or changed after it was packed.
    Damaged(String),
}

impl std::fmt::Display for PayloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PayloadError::Missing => f.write_str("This is not a finished installer: Hearth's programs are not in it."),
            PayloadError::Damaged(what) => write!(f, "This installer is damaged ({what}). Download it again."),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Index {
    version: String,
    files: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    name: String,
    /// From the start of the installer.
    offset: u64,
    packed: u64,
    /// Of the compressed bytes. A few bits of them mean nothing to the decompressor, so a change there would leave the
    /// program right and only this would notice.
    packed_sha256: String,
    size: u64,
    sha256: String,
}

/// One program, unpacked and checked.
#[derive(Debug)]
pub struct File {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// An installer's bytes with its index read and checked.
#[derive(Debug)]
pub struct Payload {
    bytes: Vec<u8>,
    index: Index,
    /// Where the program ends and the payload starts.
    start: usize,
}

impl Payload {
    pub fn open(bytes: Vec<u8>) -> Result<Payload, PayloadError> {
        let layout = pe::layout(&bytes).ok_or_else(|| damaged("not a program"))?;
        let Some(trailer) = find_trailer(&bytes, layout.signature) else {
            let end = layout.signature.unwrap_or(bytes.len());
            // A signed program without a payload has only padding between the two.
            return Err(if end > layout.program_end + MAX_PADDING { damaged("it is cut short") } else { PayloadError::Missing });
        };
        let field = |at: usize| u64::from_le_bytes(bytes[trailer + at..trailer + at + 8].try_into().expect("8 bytes"));
        let text = slice(&bytes[..trailer], field(0), field(8)).ok_or_else(|| damaged("its index is not there"))?;
        if sha256(text)[..] != bytes[trailer + 16..trailer + 48] {
            return Err(damaged("its index was changed"));
        }
        let index: Index = serde_json::from_slice(text).map_err(|_| damaged("its index cannot be read"))?;
        for name in PROGRAMS {
            if index.files.iter().filter(|f| f.name == name).count() != 1 {
                return Err(damaged(&format!("{name} is not in it")));
            }
        }
        if index.files.len() != PROGRAMS.len() {
            return Err(damaged("it holds files that are not Hearth's"));
        }
        Ok(Payload { start: layout.program_end, index, bytes })
    }

    pub fn version(&self) -> &str {
        &self.index.version
    }

    /// The setup program itself, without the payload.
    pub fn program(&self) -> &[u8] {
        &self.bytes[..self.start]
    }

    /// Bytes on disk once installed.
    pub fn installed_size(&self) -> u64 {
        self.index.files.iter().map(|f| f.size).sum::<u64>() + self.start as u64
    }

    /// Every program, unpacked and checked against the index: all of them or an error, before anything is written.
    pub fn unpack(&self) -> Result<Vec<File>, PayloadError> {
        self.index.files.iter().map(|e| self.unpack_one(e)).collect()
    }

    fn unpack_one(&self, e: &Entry) -> Result<File, PayloadError> {
        let packed = slice(&self.bytes, e.offset, e.packed).ok_or_else(|| damaged(&format!("{} is cut short", e.name)))?;
        if e.size > MAX_FILE {
            return Err(damaged(&format!("{} has an impossible size", e.name)));
        }
        if hex(&sha256(packed)) != e.packed_sha256 {
            return Err(damaged(&format!("{} was changed", e.name)));
        }
        let mut bytes = Vec::with_capacity(e.size as usize);
        // One byte past the promised size is enough to notice too much.
        let read = ZlibDecoder::new(packed).take(e.size + 1).read_to_end(&mut bytes);
        if read.is_err() || bytes.len() as u64 != e.size || hex(&sha256(&bytes)) != e.sha256 {
            return Err(damaged(&format!("{} was changed", e.name)));
        }
        Ok(File { name: e.name.clone(), bytes })
    }
}

fn damaged(what: &str) -> PayloadError {
    PayloadError::Damaged(what.to_string())
}

fn slice(bytes: &[u8], offset: u64, len: u64) -> Option<&[u8]> {
    let from = usize::try_from(offset).ok()?;
    bytes.get(from..from.checked_add(usize::try_from(len).ok()?)?)
}

/// The trailer's offset: at the end of the file, or right before its signature.
fn find_trailer(bytes: &[u8], signature: Option<usize>) -> Option<usize> {
    let (end, padding) = match signature {
        Some(at) => (at.min(bytes.len()), MAX_PADDING),
        None => (bytes.len(), 0),
    };
    (0..=padding).find_map(|pad| {
        let end = end.checked_sub(pad)?;
        (bytes[..end].ends_with(MAGIC)).then(|| end.checked_sub(TRAILER)).flatten()
    })
}

/// A finished installer: `me` (this program; a payload it already has is left out) with the programs in `from`.
pub fn pack(me: &[u8], from: &Path, version: &str) -> Result<Vec<u8>, String> {
    if crate::version::parse(version).is_none() {
        return Err(format!("{version:?} is not a version like 0.2.0"));
    }
    let layout = pe::layout(me).ok_or("this program cannot be read")?;
    if layout.signature.is_some() {
        return Err("pack an unsigned hearth-setup, then sign the result".into());
    }
    let mut out = me[..layout.program_end].to_vec();
    let mut files = Vec::new();
    for name in PROGRAMS {
        let path = from.join(name);
        let bytes = std::fs::read(&path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        let offset = out.len() as u64;
        let mut z = ZlibEncoder::new(&mut out, Compression::best());
        z.write_all(&bytes).and_then(|()| z.finish().map(drop)).map_err(|e| format!("Could not pack {name}: {e}"))?;
        files.push(Entry {
            name: name.into(),
            offset,
            packed: out.len() as u64 - offset,
            packed_sha256: hex(&sha256(&out[offset as usize..])),
            size: bytes.len() as u64,
            sha256: hex(&sha256(&bytes)),
        });
    }
    let index = serde_json::to_vec(&Index { version: version.into(), files }).map_err(|e| e.to_string())?;
    let offset = out.len() as u64;
    out.extend(&index);
    out.extend(offset.to_le_bytes());
    out.extend((index.len() as u64).to_le_bytes());
    out.extend(sha256(&index));
    out.extend(MAGIC);
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::pe::fake_program;

    /// Made-up programs in a folder, each with its own text.
    pub fn release(dir: &Path, mark: &str) {
        for name in PROGRAMS {
            std::fs::write(dir.join(name), format!("{name} {mark} ").repeat(200)).unwrap();
        }
    }

    /// A packed installer of made-up programs.
    pub fn packed(version: &str) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        release(dir.path(), version);
        pack(&fake_program(0), dir.path(), version).unwrap()
    }

    #[test]
    fn what_is_packed_comes_back_the_same() {
        let p = Payload::open(packed("0.2.0")).unwrap();
        assert_eq!(p.version(), "0.2.0");
        assert_eq!(p.program(), &fake_program(0)[..]);
        let files = p.unpack().unwrap();
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), PROGRAMS);
        assert!(files.iter().all(|f| f.bytes == format!("{} 0.2.0 ", f.name).repeat(200).into_bytes()));
        let sizes: usize = files.iter().map(|f| f.bytes.len()).sum();
        assert_eq!(p.installed_size() as usize, sizes + p.program().len());
        // Packing a finished installer again starts from the bare program.
        let dir = tempfile::tempdir().unwrap();
        release(dir.path(), "0.2.0");
        assert_eq!(pack(&packed("0.1.0"), dir.path(), "0.2.0").unwrap(), packed("0.2.0"));
    }

    #[test]
    fn a_changed_byte_anywhere_in_the_payload_is_refused() {
        let good = packed("0.2.0");
        let start = fake_program(0).len();
        for at in start..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0x20;
            let refused = Payload::open(bad).and_then(|p| p.unpack().map(drop));
            assert!(matches!(refused, Err(PayloadError::Damaged(_))), "byte {at}: {refused:?}");
        }
    }

    #[test]
    fn a_cut_installer_is_told_from_one_without_a_payload() {
        let good = packed("0.2.0");
        let bare = fake_program(0).len();
        assert_eq!(Payload::open(good[..bare].to_vec()).unwrap_err(), PayloadError::Missing);
        for cut in [good.len() - 1, good.len() - TRAILER, bare + 100] {
            let e = Payload::open(good[..cut].to_vec()).unwrap_err();
            assert!(matches!(e, PayloadError::Damaged(_)), "cut at {cut}: {e}");
        }
        assert!(PayloadError::Missing.to_string().contains("not a finished installer"));
    }

    #[test]
    fn the_payload_is_found_before_a_signature() {
        for padding in 0..=MAX_PADDING {
            let mut signed = packed("0.2.0");
            signed.extend(vec![0; padding]);
            let at = signed.len() as u32;
            signed[..0x400].copy_from_slice(&fake_program(at));
            signed.extend(b"the certificate table");
            let p = Payload::open(signed).unwrap_or_else(|e| panic!("{padding} bytes of padding: {e}"));
            assert_eq!(p.unpack().unwrap().len(), 4);
        }
        let mut bare = fake_program(0x400);
        bare.extend(b"the certificate table");
        assert_eq!(Payload::open(bare).unwrap_err(), PayloadError::Missing);
    }

    #[test]
    fn pack_wants_all_four_programs_and_a_version() {
        let dir = tempfile::tempdir().unwrap();
        release(dir.path(), "x");
        assert!(pack(&fake_program(0), dir.path(), "next").unwrap_err().contains("not a version"));
        std::fs::remove_file(dir.path().join("hearth-mcp.exe")).unwrap();
        assert!(pack(&fake_program(0), dir.path(), "0.2.0").unwrap_err().contains("hearth-mcp.exe"));
    }
}
