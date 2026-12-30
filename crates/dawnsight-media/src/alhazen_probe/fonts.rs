//! Bounded, playback-only Matroska font discovery. Never trust an attachment
//! name as a path. Skip the payload of all other attachments and clusters.
use super::{mkv_id as id, read_ebml_header, read_uint};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const ATTACHMENTS: u32 = 0x1941_A469;
const FILE: u32 = 0x61A7;
const DATA: u32 = 0x465C;
const MAX_FONT: u64 = 24 << 20;
const MAX_TOTAL: u64 = 48 << 20;

struct Scan {
    file: File,
    remaining: u64,
    headers: u32,
    fonts: Vec<Vec<u8>>,
    seen: Vec<u64>,
}
impl Scan {
    fn element(&mut self, at: u64, limit: u64) -> Option<(u32, u64, u64)> {
        self.headers = self.headers.checked_sub(1)?;
        self.file.seek(SeekFrom::Start(at)).ok()?;
        let h = read_ebml_header(&mut self.file, limit)?;
        let end = h.data_start.checked_add(h.size?)?;
        (end <= limit).then_some((h.id, h.data_start, end))
    }
    fn attachment(&mut self, mut pos: u64, end: u64) -> Option<()> {
        while pos < end && self.fonts.len() < 16 && self.remaining >= 12 {
            let (kind, body, next) = self.element(pos, end)?;
            pos = next;
            if kind != DATA {
                continue;
            }
            let len = next - body;
            if !(12..=MAX_FONT.min(self.remaining)).contains(&len) {
                continue;
            }
            let mut sig = [0; 4];
            self.file.read_exact(&mut sig).ok()?;
            if !matches!(&sig, b"\x00\x01\x00\x00" | b"OTTO" | b"ttcf" | b"true") {
                continue;
            }
            // Charge even malformed font attempts against the read budget.
            self.remaining -= len;
            let mut data = vec![0; len as usize];
            data[..4].copy_from_slice(&sig);
            self.file.read_exact(&mut data[4..]).ok()?;
            let count = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
            if &sig == b"ttcf"
                && (!(1..=64).contains(&count) || 12 + count as usize * 4 > data.len())
            {
                continue;
            }
            self.fonts.push(data);
            break;
        }
        Some(())
    }
    fn files(&mut self, mut pos: u64, end: u64) -> Option<()> {
        while pos < end && self.fonts.len() < 16 && self.remaining >= 12 {
            let (kind, start, next) = self.element(pos, end)?;
            if kind == FILE {
                self.attachment(start, next);
            }
            pos = next;
        }
        Some(())
    }
    fn seek_entry(&mut self, mut pos: u64, end: u64) -> Option<(u32, u64)> {
        let (mut kind, mut offset) = (None, None);
        while pos < end {
            let (tag, start, next) = self.element(pos, end)?;
            match tag {
                id::SEEK_ID if next - start <= 4 => {
                    kind = read_uint(&mut self.file, next - start).map(|n| n as u32)
                }
                id::SEEK_POSITION => offset = read_uint(&mut self.file, next - start),
                _ => {}
            }
            pos = next;
        }
        Some((kind?, offset?))
    }
    fn index(&mut self, mut pos: u64, end: u64, base: u64, limit: u64) -> Option<()> {
        if self.seen.len() >= 4 || self.seen.contains(&pos) {
            return None;
        }
        self.seen.push(pos);
        while pos < end {
            let (kind, start, next) = self.element(pos, end)?;
            pos = next;
            if kind != id::SEEK {
                continue;
            }
            let Some((tag, rel)) = self.seek_entry(start, next) else {
                continue;
            };
            if !matches!(tag, ATTACHMENTS | id::SEEK_HEAD) {
                continue;
            }
            let Some(at) = base.checked_add(rel).filter(|at| *at < limit) else {
                continue;
            };
            let Some((actual, body, stop)) = self.element(at, limit) else {
                continue;
            };
            if actual != tag {
                continue;
            }
            if tag == ATTACHMENTS {
                self.files(body, stop);
            } else {
                self.index(body, stop, base, limit);
            }
            if !self.fonts.is_empty() {
                break;
            }
        }
        Some(())
    }
    fn scan(&mut self) -> Option<()> {
        let len = self.file.metadata().ok()?.len();
        let (id, _, at) = self.element(0, len)?;
        if id != id::EBML {
            return None;
        }
        let seg = read_ebml_header_after_seek(&mut self.file, at, len)?;
        if seg.id != id::SEGMENT {
            return None;
        }
        let base = seg.data_start;
        let end = seg.size.map_or(len, |n| base.saturating_add(n).min(len));
        let mut pos = base;
        // A short unindexed file can put attachments after its clusters. Bound
        // this fallback even if the file is corrupt or a long film has no fonts.
        for _ in 0..64 {
            if pos >= end || !self.fonts.is_empty() {
                break;
            }
            let (kind, start, next) = self.element(pos, end)?;
            match kind {
                ATTACHMENTS => {
                    self.files(start, next);
                    break;
                }
                id::SEEK_HEAD => {
                    self.index(start, next, base, end);
                }
                _ => {}
            }
            pos = next;
        }
        Some(())
    }
}
fn read_ebml_header_after_seek(file: &mut File, at: u64, end: u64) -> Option<super::EbmlHeader> {
    file.seek(SeekFrom::Start(at)).ok()?;
    read_ebml_header(file, end)
}
/// Resolve local font data in memory. Call only on the subtitle worker.
pub fn attachment_fonts(path: &Path) -> Vec<Vec<u8>> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let mut scan = Scan {
        file,
        remaining: MAX_TOTAL,
        headers: 4096,
        fonts: vec![],
        seen: vec![],
    };
    scan.scan();
    scan.fonts
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
        assert!(body.len() < 16383);
        [id, &(0x4000 | body.len() as u16).to_be_bytes(), body].concat()
    }
    fn file(data: &[u8]) -> Vec<u8> {
        let name = element(&[0x46, 0x6e], b"../../file.ttf");
        element(
            &[0x61, 0xa7],
            &[element(&[0x46, 0x5c], data), name].concat(),
        )
    }
    fn read(body: &[u8]) -> Vec<Vec<u8>> {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(&element(&id::EBML.to_be_bytes(), &[])).unwrap();
        f.write_all(&id::SEGMENT.to_be_bytes()).unwrap();
        f.write_all(&[0xff]).unwrap();
        f.write_all(body).unwrap();
        attachment_fonts(f.path())
    }
    fn target(kind: u32, offset: u64) -> Vec<u8> {
        let id = element(&id::SEEK_ID.to_be_bytes()[2..], &kind.to_be_bytes());
        let pos = element(&id::SEEK_POSITION.to_be_bytes()[2..], &offset.to_be_bytes());
        element(
            &id::SEEK_HEAD.to_be_bytes(),
            &element(&id::SEEK.to_be_bytes()[2..], &[id, pos].concat()),
        )
    }
    #[test]
    fn late_attachments_seek_past_unknown_cluster_and_looping_head() {
        let font = b"OTTO0123456789";
        let attachments = element(&ATTACHMENTS.to_be_bytes(), &file(font));
        let first = target(id::SEEK_HEAD, 0);
        let gap = [0x1f, 0x43, 0xb6, 0x75, 0xff, 0, 0, 0];
        let at = first.len() * 2 + gap.len();
        assert_eq!(
            read(
                &[
                    first,
                    target(ATTACHMENTS, at as u64),
                    gap.to_vec(),
                    attachments
                ]
                .concat()
            ),
            [font]
        );
        assert!(read(&target(ATTACHMENTS, u64::MAX)).is_empty());
    }
    #[test]
    fn reject_unknown_truncated_and_oversized_collections_but_keep_good_neighbours() {
        let ok = b"\0\x01\0\0abcdefgh";
        let attachments = element(
            &ATTACHMENTS.to_be_bytes(),
            &[
                file(b"bad signature"),
                file(b"ttcfABCD\xff\xff\xff\xff"),
                file(ok),
            ]
            .concat(),
        );
        assert_eq!(read(&attachments), [ok]);
        for end in 0..attachments.len() {
            assert!(read(&attachments[..end]).is_empty())
        }
        let cluster = element(&id::CLUSTER.to_be_bytes(), b"not a real block");
        let extra = element(&ATTACHMENTS.to_be_bytes(), &file(ok).repeat(25));
        assert_eq!(read(&[cluster, extra].concat()).len(), 16);
    }
}
