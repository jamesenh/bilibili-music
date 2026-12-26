//! 仅凭字节识别静态封面并限制解码规模，忽略网络和音频标签中不可信的 MIME 声明。

/// 标记、下载和上传均只接受不超过 2 MiB 的封面。
pub(crate) const MAX_COVER_BYTES: usize = 2 * 1024 * 1024;

/// 检查容器关键段、结束位置和像素大小，图像内容仍由 WebView 自带的解码器读取。
/// 未知格式、SVG、动画或不完整的图片返回空值，不能按文件后缀放行。
pub(crate) fn cover_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() > MAX_COVER_BYTES {
        return None;
    }
    let (mime, (width, height)) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ("image/png", png_size(&bytes[8..])?)
    } else if bytes.starts_with(b"\xff\xd8\xff") && bytes.ends_with(b"\xff\xd9") {
        ("image/jpeg", jpeg_size(&bytes[2..bytes.len() - 2])?)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12)? == b"WEBP" {
        if u32::from_le_bytes(bytes[4..8].try_into().ok()?) as usize != bytes.len() - 8 {
            return None;
        }
        ("image/webp", webp_size(&bytes[12..])?)
    } else {
        return None;
    };
    // 压缩字节很少的大画布仍可能占用大量内存，按每像素四字节限制到约 64 MiB。
    ((1..=8192).contains(&width) && (1..=8192).contains(&height) && width * height <= 4096 * 4096)
        .then_some(mime)
}

/// 遍历 PNG 块边界，要求 IHDR、图像数据与 IEND 齐全，拒绝动画控制块。
fn png_size(mut data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(b"\0\0\0\rIHDR") {
        return None;
    }
    let width = u32::from_be_bytes(data.get(8..12)?.try_into().ok()?);
    let height = u32::from_be_bytes(data.get(12..16)?.try_into().ok()?);
    data = data.get(25..)?;
    let mut image = false;
    while !data.is_empty() {
        let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let kind = data.get(4..8)?;
        data = data.get(size.checked_add(12)?..)?;
        match kind {
            b"acTL" | b"IHDR" => return None,
            b"IDAT" if size > 0 => image = true,
            b"IEND" => return (image && data.is_empty() && size == 0).then_some((width, height)),
            _ => {}
        }
    }
    None
}

/// JPEG 的尺寸位于帧头，跳过长度受控的元数据段，确认之后还存在扫描数据。
fn jpeg_size(mut data: &[u8]) -> Option<(u32, u32)> {
    let mut dimensions = None;
    while !data.is_empty() {
        data = data.strip_prefix(&[0xff])?;
        while data.first() == Some(&0xff) {
            data = &data[1..];
        }
        let (&kind, section) = data.split_first()?;
        let length = u16::from_be_bytes(section.get(..2)?.try_into().ok()?) as usize;
        let payload = section.get(2..length)?;
        data = section.get(length..)?;
        match kind {
            0xc0..=0xc2 if payload.len() >= 9 => {
                let height = u16::from_be_bytes([payload[1], payload[2]]);
                let width = u16::from_be_bytes([payload[3], payload[4]]);
                dimensions = Some((u32::from(width), u32::from(height)));
            }
            0xda if !data.is_empty() && payload.len() >= 6 => return dimensions,
            _ => {}
        }
    }
    None
}

/// WebP 容器使用偶数字节对齐，分别检查有损和无损帧的尺寸，并核对扩展画布。
fn webp_size(mut data: &[u8]) -> Option<(u32, u32)> {
    let mut canvas = None;
    let mut frame = None;
    while !data.is_empty() {
        let kind = data.get(..4)?;
        let size = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?) as usize;
        let end = size.checked_add(8)?;
        let payload = data.get(8..end)?;
        data = data.get(end + size % 2..)?;
        match kind {
            // 扩展头只能出现一次；第 1 位标志表示动画，画布宽高是 24 位的实际值减一。
            b"VP8X" if size == 10 && payload[0] & 2 == 0 && canvas.is_none() && frame.is_none() => {
                let dimension =
                    |n| u32::from_le_bytes([payload[n], payload[n + 1], payload[n + 2], 0]) + 1;
                canvas = Some((dimension(4), dimension(7)));
            }
            // 静态有损图应由关键帧开始，宽高最高两位为缩放标志。
            b"VP8 "
                if size > 10
                    && payload[0] & 1 == 0
                    && payload[3..6] == [0x9d, 1, 0x2a]
                    && frame.is_none() =>
            {
                let dimension =
                    |n| u32::from(u16::from_le_bytes([payload[n], payload[n + 1]]) & 0x3fff);
                frame = Some((dimension(6), dimension(8)));
            }
            // 无损图将两个 14 位尺寸减一后紧邻存放，当前格式的高三位版本号为零。
            b"VP8L"
                if size > 5 && payload[0] == 0x2f && payload[4] >> 5 == 0 && frame.is_none() =>
            {
                let packed = u32::from_le_bytes(payload[1..5].try_into().ok()?);
                frame = Some(((packed & 0x3fff) + 1, ((packed >> 14) & 0x3fff) + 1));
            }
            b"VP8X" | b"VP8 " | b"VP8L" | b"ANIM" | b"ANMF" => return None,
            _ => {}
        }
    }
    frame.filter(|size| canvas.is_none_or(|expected| expected == *size))
}
