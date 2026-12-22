// Outlook's winmail.dat: the files it wraps.
const SIGNATURE: u32 = 0x223E_9F78;
const REND_DATA: u16 = 0x9002;
const TITLE: u16 = 0x8010;
const DATA: u16 = 0x800F;
const MAPI: u16 = 0x9005;

pub fn is_tnef(name: &str, mime: &str) -> bool {
    name.eq_ignore_ascii_case("winmail.dat") || mime.eq_ignore_ascii_case("application/ms-tnef")
}

// Each file's name and bytes; None when it is not TNEF.
pub fn files(bytes: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if u32_at(0)? != SIGNATURE {
        return None;
    }
    let (mut files, mut at) = (Vec::<(String, Vec<u8>)>::new(), 6);
    while at + 9 <= bytes.len() {
        let id = u32_at(at + 1)? as u16;
        let len = u32_at(at + 5)? as usize;
        let data = bytes.get(at + 9..at + 9 + len)?;
        match id {
            REND_DATA => files.push((String::new(), Vec::new())),
            TITLE => {
                if let Some(file) = files.last_mut().filter(|file| file.0.is_empty()) {
                    file.0 = String::from_utf8_lossy(data.split(|byte| *byte == 0).next().unwrap_or_default()).into();
                }
            }
            DATA => {
                if let Some(file) = files.last_mut() {
                    file.1 = data.to_vec();
                }
            }
            MAPI => {
                if let (Some(file), Some(long)) = (files.last_mut(), long_name(data)) {
                    file.0 = long;
                }
            }
            _ => {}
        }
        at += 9 + len + 2;
    }
    files.retain(|(_, data)| !data.is_empty());
    for (at, file) in files.iter_mut().enumerate() {
        if file.0.trim().is_empty() {
            file.0 = format!("attachment {}", at + 1);
        }
    }
    Some(files)
}

// shortcut: finds PR_ATTACH_LONG_FILENAME by its tag, not by walking every property; walk them if names come out wrong.
fn long_name(props: &[u8]) -> Option<String> {
    for (tag, wide) in [([0x1F, 0x00, 0x07, 0x37], true), ([0x1E, 0x00, 0x07, 0x37], false)] {
        let Some(at) = props.windows(4).position(|window| window == tag) else { continue };
        let at = at + 4;
        let len = u32::from_le_bytes(props.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let data = props.get(at + 8..at + 8 + len)?;
        let name = match wide {
            true => String::from_utf16_lossy(
                &data.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect::<Vec<_>>(),
            ),
            false => String::from_utf8_lossy(data).into_owned(),
        };
        let name = name.trim_end_matches('\0').to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attribute(level: u8, id: u32, data: &[u8]) -> Vec<u8> {
        let mut out = vec![level];
        out.extend(id.to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out.extend(data.iter().map(|byte| *byte as u16).sum::<u16>().to_le_bytes());
        out
    }

    #[test]
    fn takes_the_files_out() {
        let mut blob = SIGNATURE.to_le_bytes().to_vec();
        blob.extend(1u16.to_le_bytes());
        blob.extend(attribute(1, 0x0001_8004, b"Plans\0"));
        blob.extend(attribute(2, 0x0006_9002, &[0; 14]));
        blob.extend(attribute(2, 0x0001_8010, b"REPORT~1.PDF\0"));
        blob.extend(attribute(2, 0x0006_800F, b"%PDF"));
        let wide = b"Quarterly report.pdf\0";
        let mut props = 1u32.to_le_bytes().to_vec();
        props.extend([0x1E, 0x00, 0x07, 0x37]);
        props.extend(1u32.to_le_bytes());
        props.extend((wide.len() as u32).to_le_bytes());
        props.extend(wide);
        blob.extend(attribute(2, 0x0006_9005, &props));
        blob.extend(attribute(2, 0x0006_9002, &[0; 14]));
        blob.extend(attribute(2, 0x0001_8010, b"notes.txt\0"));
        blob.extend(attribute(2, 0x0006_800F, b"hi"));
        let files = files(&blob).unwrap();
        assert_eq!(
            files,
            [("Quarterly report.pdf".to_string(), b"%PDF".to_vec()), ("notes.txt".to_string(), b"hi".to_vec())]
        );
        assert!(super::files(b"not tnef").is_none());
        let wide: Vec<u8> = "Plan.pdf\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut props = vec![0x1F, 0x00, 0x07, 0x37, 1, 0, 0, 0];
        props.extend((wide.len() as u32).to_le_bytes());
        props.extend(wide);
        assert_eq!(long_name(&props).as_deref(), Some("Plan.pdf"));
        assert!(is_tnef("WINMAIL.DAT", "application/octet-stream"));
    }
}
