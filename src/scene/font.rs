//! Private font lifetime follows the scene, no system font installation.
use crate::project::Project;
use windows::Win32::{
    Foundation::HANDLE,
    Graphics::Gdi::{AddFontMemResourceEx, RemoveFontMemResourceEx},
};
pub(super) struct Face {
    pub name: Vec<u16>,
    handle: HANDLE,
}
fn family(bytes: &[u8]) -> Option<Vec<u16>> {
    let word =
        |b: &[u8], i: usize| Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize);
    let record = bytes
        .get(12..)?
        .as_chunks::<16>()
        .0
        .iter()
        .take(word(bytes, 4)?.min(512))
        .find(|r| &r[..4] == b"name")?;
    let offset = u32::from_be_bytes(record[8..12].try_into().ok()?) as usize;
    let names = bytes.get(offset..)?;
    let strings = names.get(word(names, 4)?..)?;
    for entry in names
        .get(6..)?
        .as_chunks::<12>()
        .0
        .iter()
        .take(word(names, 2)?.min(2048))
    {
        if word(entry, 0)? != 3 || word(entry, 6)? != 1 {
            continue;
        }
        let start = word(entry, 10)?;
        let len = word(entry, 8)?;
        if !(2..=62).contains(&len) {
            continue;
        }
        let mut name: Vec<u16> = strings
            .get(start..start + len)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_be_bytes([p[0], p[1]]))
            .collect();
        if name.contains(&0) {
            continue;
        }
        name.push(0);
        return Some(name);
    }
    None
}
impl Face {
    pub fn load(project: &Project, path: &str) -> Option<Self> {
        let data = project.read(path, 4 << 20).ok()?;
        let name = family(&data)?;
        let mut count = 0;
        let handle = unsafe {
            AddFontMemResourceEx(
                data.as_ptr().cast(),
                data.len() as u32,
                None,
                &raw mut count,
            )
        };
        (!handle.is_invalid()).then(|| Self { name, handle })
    }
}
impl Drop for Face {
    fn drop(&mut self) {
        unsafe {
            let _ = RemoveFontMemResourceEx(self.handle);
        }
    }
}
