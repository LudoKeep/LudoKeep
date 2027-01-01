//! Supply missing sa_modern settings labels in a temporary game view.
//! Existing translations and game files stay untouched.
use super::*;
const LABELS: &str = "SCN Screen
GFX Graphics
DDP View Distance
STY Visual Style
IFC Interface
HPG HUD
MON Monitor
WMD Display Mode
WMF Full Screen
WMB Borderless
WMW Windowed
VSY Vertical Sync
FPC Frame Pacing
RSC Render Scale
RND Renderer
SUW Startup Window
SWS Show
SWK Skip
GPR Graphics Preset
SHQ Shadow Quality
PTQ Particle Quality
VGQ Vegetation Quality
RFQ Reflections
CLQ Cloud Quality
TXF Texture Filtering
SMG Smooth Gradients
FVL Very Low
FML Medium Low
SHD Disabled
PVL Very Low
PLO Low
PMD Medium
PHI High
PUL Ultra
PMX Maximum
PCU Custom
STP Subtitles
MNS Menu Style
HAS HUD Aspect
HSC HUD Scale
DRP Discord Status
SKI Skip Intro
TRV Traffic Variety
KTR Keep Traffic
GLS Gallery
POV Performance Overlay
OVS Simple
OVD Detailed
SSZ Text Size
SCL Text Colour
SBG Background
SOP Opacity
CL0 White
CL1 Yellow
CL2 Cyan
CL3 Green
CL4 Orange
CL5 Pink
CL6 Black
CL7 Grey
CL8 Dark Blue
DTF Draw to Fog
GRD Grass Distance
CSD Vehicle Spawn Distance
PSD Pedestrian Spawn Distance
SMM Streaming Memory
SMA Automatic
SMN GB
SMB MB
PSV PS2 Visuals
VEC Vector Art
DNX Monitor changes apply on restart
RST Restart to apply all changes";
fn key(name: &str) -> u32 {
    let mut crc = u32::MAX;
    for c in name.bytes() {
        crc ^= c as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
        }
    }
    crc
}
fn num(b: &[u8], p: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?) as usize)
}
fn patch(b: &[u8]) -> Option<Vec<u8>> {
    if b.len() > 16 * 1024 * 1024
        || !b.starts_with(b"\x04\0\x08\0TABL")
        || b.get(12..16)? != b"MAIN"
    {
        return None;
    }
    let tables = num(b, 8)?;
    let start = num(b, 20)?;
    if !(12..=60000).contains(&tables)
        || !tables.is_multiple_of(12)
        || start < 12 + tables
        || b.get(start..start + 4)? != b"TKEY"
    {
        return None;
    }
    let bytes = num(b, start + 4)?;
    let end = start + 8 + bytes;
    if !bytes.is_multiple_of(8) || b.get(end..end + 4)? != b"TDAT" {
        return None;
    }
    let mut keys = std::collections::BTreeMap::new();
    let tail = end + 8 + num(b, end + 4)?;
    let mut text = b.get(end + 8..tail)?.to_vec();
    for k in b.get(start + 8..end)?.as_chunks::<8>().0 {
        let offset = num(k, 0)?;
        if offset >= text.len() || keys.insert(num(k, 4)? as u32, offset).is_some() {
            return None;
        }
    }
    for line in LABELS.lines() {
        let (id, label) = line.split_once(' ')?;
        let h = key(&format!("FED_{id}"));
        if keys.get(&h).is_some_and(|&offset| text[offset] != 0) {
            continue;
        }
        keys.insert(h, text.len());
        text.extend(label.as_bytes());
        text.push(0);
    }
    let delta = 8 * keys.len() - bytes + text.len() - num(b, end + 4)?;
    if delta == 0 {
        return None;
    }
    let mut out = b[..start + 4].to_vec();
    for idx in (32..12 + tables).step_by(12) {
        let old = num(b, idx)?;
        if old < tail || old >= b.len() {
            return None;
        }
        out[idx..idx + 4].copy_from_slice(&((old + delta) as u32).to_le_bytes());
    }
    out.extend(((keys.len() * 8) as u32).to_le_bytes());
    for (hash, offset) in keys {
        out.extend((offset as u32).to_le_bytes());
        out.extend(hash.to_le_bytes());
    }
    out.extend(b"TDAT");
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(text);
    out.extend(&b[tail..]);
    Some(out)
}
pub fn view(data: &Path) -> Result<Option<tempfile::TempDir>> {
    use std::os::unix::fs::symlink;
    let text = data.join("text");
    if !text.is_dir() {
        return Ok(None);
    }
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("text");
    fs::create_dir(&dir)?;
    let mut changed = false;
    for entry in fs::read_dir(&text)? {
        let e = entry?;
        let target = dir.join(e.file_name());
        if e.file_type()?.is_file()
            && e.path()
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("gxt"))
            && e.metadata()?.len() <= 16 * 1024 * 1024
            && let Some(bytes) = patch(&fs::read(e.path())?)
        {
            fs::write(target, bytes)?;
            changed = true;
        } else {
            symlink(e.path(), target)?;
        }
    }
    if !changed {
        return Ok(None);
    }
    for entry in fs::read_dir(data)? {
        let e = entry?;
        if !e.file_name().eq_ignore_ascii_case("text") {
            symlink(e.path(), tmp.path().join(e.file_name()))?;
        }
    }
    Ok(Some(tmp))
}
#[cfg(test)]
#[test]
fn verify_menu() -> Result<()> {
    assert!(patch(&[]).is_none());
    let Some(input) = std::env::var_os("LK_MENU_FIXTURE") else {
        return Ok(());
    };
    let t = view(Path::new(&input))?.context("Expected missing text labels")?;
    let dest = Path::new(&input).parent().unwrap().join("patched");
    fs::create_dir(&dest)?;
    for e in fs::read_dir(t.path().join("text"))? {
        let e = e?;
        assert!(patch(&fs::read(e.path())?).is_none());
        fs::copy(e.path(), dest.join(e.file_name()))?;
    }
    Ok(())
}
