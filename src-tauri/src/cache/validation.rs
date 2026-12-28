//! 轻量核验 B 站 DASH 音频缓存。只读 MP4 结构和分段索引，跳过媒体正文，避免整首加载或解码。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

/// 只打开普通文件，拒绝缓存目录内的符号链接。校验成功后将同一文件重置到开头供上传复用。
pub(crate) fn open_audio(path: &Path) -> Option<File> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    check_audio(&mut file, len)?;
    file.rewind().ok()?;
    Some(file)
}

/// 检查普通 M4A 和分片 MP4 的音轨与媒体数据。无损和杜比也可封装在 MP4 中，不限定 AAC 编码。
fn check_audio(file: &mut (impl Read + Seek), len: u64) -> Option<()> {
    let mut remaining = 0..len;
    let (kind, brand) = next_box(file, &mut remaining)?;
    if &kind != b"ftyp" || brand.end - brand.start < 8 {
        return None;
    }
    let mut audio = false;
    let mut media = false;
    let mut pending_fragment = false;
    while !remaining.is_empty() {
        let (kind, body) = next_box(file, &mut remaining)?;
        match &kind {
            b"moov" => audio |= has_audio_track(file, body, &[*b"trak", *b"mdia", *b"hdlr"])?,
            b"sidx" => check_segment_index(file, body, len)?,
            // 连续两个分段头意味着中间的媒体块丢失，不能被后续正常的分段掩盖。
            b"moof" if pending_fragment || body.is_empty() => return None,
            b"moof" => pending_fragment = true,
            b"mdat" if !body.is_empty() => {
                media = true;
                pending_fragment = false;
            }
            _ => {}
        }
    }
    (audio && media && !pending_fragment).then_some(())
}

/// 按父块边界读取下一块的类型与正文范围。兼容 64 位长度和持续到文件末尾的块，拒绝越界和截断。
fn next_box(
    file: &mut (impl Read + Seek),
    remaining: &mut Range<u64>,
) -> Option<([u8; 4], Range<u64>)> {
    let start = remaining.start;
    if remaining.end - start < 8 {
        return None;
    }
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut header = [0; 8];
    file.read_exact(&mut header).ok()?;
    let size = u32::from_be_bytes(header[..4].try_into().ok()?);
    let (header_len, size) = match size {
        0 => (8, remaining.end - start),
        1 => {
            let mut extended = [0; 8];
            file.read_exact(&mut extended).ok()?;
            (16, u64::from_be_bytes(extended))
        }
        n => (8, u64::from(n)),
    };
    if size < header_len || size > remaining.end - start {
        return None;
    }
    remaining.start += size;
    Some((
        header[4..].try_into().ok()?,
        start + header_len..remaining.start,
    ))
}

/// 仅沿固定的轨道层级读取处理器类型，避免将封面、标签或纯视频内容中的同名字节误认成音轨。
fn has_audio_track(
    file: &mut (impl Read + Seek),
    mut region: Range<u64>,
    path: &[[u8; 4]],
) -> Option<bool> {
    let Some((target, rest)) = path.split_first() else {
        // hdlr 的版本标志与预定义字段各占四字节，随后才是处理器类型。
        if region.end - region.start < 12 {
            return None;
        }
        file.seek(SeekFrom::Start(region.start + 8)).ok()?;
        let mut handler = [0; 4];
        file.read_exact(&mut handler).ok()?;
        return Some(&handler == b"soun");
    };
    while !region.is_empty() {
        let (kind, body) = next_box(file, &mut region)?;
        if &kind == target && has_audio_track(file, body, rest)? {
            return Some(true);
        }
    }
    Some(false)
}

/// 从当前 sidx 正文起点核对索引声明的字节数，识别在完整分段边界中断的下载。分段后可能有其他合法块。
fn check_segment_index(file: &mut (impl Read + Seek), body: Range<u64>, len: u64) -> Option<()> {
    // 版本 0 的起始时间和偏移各占四字节，版本 1 各占八字节。
    let mut head = [0; 32];
    let mut index = file.take(body.end - body.start);
    index.read_exact(&mut head[..24]).ok()?;
    let (offset, header_len) = match head[0] {
        0 => (
            u64::from(u32::from_be_bytes(head[16..20].try_into().ok()?)),
            24,
        ),
        1 => {
            index.read_exact(&mut head[24..]).ok()?;
            (u64::from_be_bytes(head[20..28].try_into().ok()?), 32)
        }
        _ => return None,
    };
    let count = u16::from_be_bytes(head[header_len - 2..header_len].try_into().ok()?);
    if index.limit() < u64::from(count) * 12 {
        return None;
    }
    let mut available = (len - body.end).checked_sub(offset)?;
    for _ in 0..count {
        let mut entry = [0; 12];
        index.read_exact(&mut entry).ok()?;
        // 最高位标记引用类型，其余 31 位才是该段占用的字节数。
        let size = u32::from_be_bytes(entry[..4].try_into().ok()?) & 0x7fff_ffff;
        available = available.checked_sub(u64::from(size))?;
    }
    Some(())
}

/// 构造固定的 MP4 测试块，长度包含块头，供回环服务和磁盘样本使用。
#[cfg(test)]
fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let size = (body.len() as u32 + 8).to_be_bytes();
    [size.as_slice(), kind, body].concat()
}

/// 构造含音轨标记和指定媒体正文的最小结构样本。测试只验证容器，不依赖外部编码器或用户音频。
#[cfg(test)]
pub(crate) fn audio_sample(payload: &[u8]) -> Vec<u8> {
    let mut handler = [0; 24];
    handler[8..12].copy_from_slice(b"soun");
    let mut track = mp4_box(b"hdlr", &handler);
    for kind in [b"mdia", b"trak", b"moov"] {
        track = mp4_box(kind, &track);
    }
    [
        mp4_box(b"ftyp", b"M4A \0\0\0\0"),
        track,
        mp4_box(b"mdat", payload),
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    //! 使用内存样本验证错误页面、音轨类型、截断和 DASH 分段边界。
    use std::io::Cursor;

    use super::{audio_sample, check_audio, mp4_box};

    /// 让内存游标与实际文件走同一套结构检查。
    fn valid(bytes: &[u8]) -> bool {
        check_audio(&mut Cursor::new(bytes), bytes.len() as u64).is_some()
    }

    /// 只有完整音轨和非空媒体数据才能命中，伪造扩展名、文件头或填充长度均无效。
    #[test]
    fn rejects_non_audio_and_truncated_boxes() {
        let audio = audio_sample(b"data");
        assert!(valid(&audio));
        for len in 0..audio.len() {
            assert!(!valid(&audio[..len]), "截断到 {len} 字节时应拒绝");
        }
        assert!(!valid(&[0xab; 4096]));
        assert!(!valid(&audio_sample(b"")));
        let mut video = audio.clone();
        let at = video.windows(4).position(|bytes| bytes == b"soun").unwrap();
        video[at..at + 4].copy_from_slice(b"vide");
        assert!(!valid(&video));

        let mut broken = audio.clone();
        broken[16..20].copy_from_slice(&7u32.to_be_bytes());
        assert!(!valid(&broken));
        let mut extended = audio;
        extended.extend_from_slice(b"\0\0\0\x01free");
        extended.extend_from_slice(&16u64.to_be_bytes());
        assert!(valid(&extended));
        extended.extend_from_slice(b"\0\0\0\x01mdat");
        extended.extend_from_slice(&u64::MAX.to_be_bytes());
        assert!(!valid(&extended));
    }

    /// 对两种 sidx 版本都要识别缺失的整段，即使上一个 mdat 恰好完整。
    #[test]
    fn validates_dash_segments_against_index() {
        let mut init = audio_sample(b"");
        init.truncate(init.len() - 8);
        let fragment = [mp4_box(b"moof", b"meta"), mp4_box(b"mdat", b"data")].concat();
        for (version, header_len) in [(0, 24), (1, 32)] {
            let mut index = vec![0; header_len];
            index[0] = version;
            index[header_len - 1] = 2;
            for _ in 0..2 {
                index.extend_from_slice(&(fragment.len() as u32).to_be_bytes());
                index.extend_from_slice(&[0; 8]);
            }
            let mut file = [init.clone(), mp4_box(b"sidx", &index), fragment.clone()].concat();
            assert!(!valid(&file));
            file.extend_from_slice(&fragment);
            assert!(valid(&file));
            file.extend_from_slice(&mp4_box(b"moof", b"meta"));
            assert!(!valid(&file));
            file.extend_from_slice(&fragment);
            assert!(!valid(&file));
        }
    }
}
