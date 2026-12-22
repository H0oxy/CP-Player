//! Fragmented MP4 readers walk every moof to seek. For single-track DASH
//! files with one flat sidx, keep complete fragments at either end and
//! shorten their in-memory index. Never write a recording to disk.
use super::ranges::Parts;

fn word(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

pub(super) fn compact(parts: &mut Parts, expected: f64) -> Option<f64> {
    let head = &parts.head;
    if parts.tail.is_empty()
        || head.get(4..8)? != b"ftyp"
        || head.len() + parts.tail.len() >= parts.len as usize
    {
        return None;
    }
    let mut at = 0;
    let index = loop {
        let size = word(head, at)? as usize;
        if size < 8 {
            return None;
        }
        let atom = head.get(at..at + size)?;
        match &atom[4..8] {
            b"sidx" => break atom,
            b"ftyp" | b"moov" | b"free" => at += size,
            _ => return None,
        }
    };
    let header = match index.get(8)? {
        0 => 32,
        1 => 40,
        _ => return None,
    };
    // Only the simple case with media immediately following the index.
    if index.get(20..header - 4)?.iter().any(|&v| v != 0) {
        return None;
    }
    let scale = u64::from(word(index, 16)?);
    let count = (word(index, header - 4)? & 0xffff) as usize;
    if scale == 0 || count == 0 || header + 12 * count != index.len() {
        return None;
    }
    let mut pos = (at + index.len()) as u64;
    let tail_pos = parts.len - parts.tail.len() as u64;
    let mut first = 0;
    let mut last = count;
    let mut head_end = 0;
    let mut tail_start = 0;
    let (mut intro, mut outro, mut total) = (0u64, 0u64, 0u64);
    for (i, entry) in index[header..].as_chunks::<12>().0.iter().enumerate() {
        let bytes = word(entry, 0)?;
        let ticks = u64::from(word(entry, 4)?);
        if !(8..=0x7fff_ffff).contains(&bytes) || ticks == 0 {
            return None;
        }
        let end = pos + u64::from(bytes);
        if end > parts.len {
            return None;
        }
        total += ticks;
        if end <= head.len() as u64 {
            first = i + 1;
            head_end = end as usize;
            intro += ticks;
        } else if pos >= tail_pos {
            if last == count {
                last = i;
                tail_start = (pos - tail_pos) as usize;
            }
            outro += ticks;
        }
        pos = end;
    }
    let duration = total as f64 / scale as f64;
    if intro < 24 * scale
        || outro < 24 * scale
        || first >= last
        || (expected > 0. && (duration - expected).abs() > 1.)
        || head.get(at + index.len() + 4..at + index.len() + 8)? != b"moof"
        || parts.tail.get(tail_start + 4..tail_start + 8)? != b"moof"
    {
        return None;
    }
    let new_count = count - (last - first);
    let new_size = (header + 12 * new_count) as u32;
    let tail = parts.tail.get(tail_start..(pos - tail_pos) as usize)?;
    let head = &mut parts.head;
    head.truncate(head_end);
    head[at..at + 4].copy_from_slice(&new_size.to_be_bytes());
    head[at + header - 2..at + header].copy_from_slice(&(new_count as u16).to_be_bytes());
    head.drain(at + header + 12 * first..at + header + 12 * last);
    // Present adjacent fragments as one continuous source without copying the tail.
    parts.tail.truncate(tail_start + tail.len());
    parts.tail.drain(..tail_start);
    parts.len = (parts.head.len() + parts.tail.len()) as u64;
    Some((intro + outro) as f64 / scale as f64)
}
