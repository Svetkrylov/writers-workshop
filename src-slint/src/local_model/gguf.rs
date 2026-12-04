use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

const METADATA_SCAN_LIMIT: u64 = 32 * 1024 * 1024;
const MAX_FIELDS: u64 = 16_384;
const MAX_ARRAY_ITEMS: u64 = 524_288;

pub fn context_length(path: &Path) -> Option<u32> {
    let file = File::open(path).ok()?;
    let limit = file.metadata().ok()?.len().min(METADATA_SCAN_LIMIT);
    read_context(&mut BufReader::new(file), limit)
        .ok()
        .flatten()
}

fn read_context(reader: &mut (impl Read + Seek), limit: u64) -> io::Result<Option<u32>> {
    let mut magic = [0; 4];
    reader.read_exact(&mut magic)?;
    if &magic != b"GGUF" || !matches!(u32le(reader)?, 2 | 3) {
        return Ok(None);
    }
    let _tensor_count = u64le(reader)?;
    let fields = u64le(reader)?.min(MAX_FIELDS);
    let mut architecture = None;
    let mut contexts = Vec::new();
    for _ in 0..fields {
        let key = string(reader, limit, 1024)?;
        let kind = u32le(reader)?;
        match (key.as_str(), kind) {
            ("general.architecture", 8) => architecture = Some(string(reader, limit, 128)?),
            (_, 4 | 10) if key.ends_with(".context_length") => {
                let context = if kind == 4 {
                    u32le(reader)? as u64
                } else {
                    u64le(reader)?
                };
                if let Ok(context) = u32::try_from(context) {
                    if context > 0 {
                        contexts.push((key, context));
                    }
                }
            }
            _ => skip_value(reader, limit, kind)?,
        }
        if let Some(architecture) = architecture.as_ref() {
            if let Some((_, context)) = contexts
                .iter()
                .find(|(key, _)| key.strip_suffix(".context_length") == Some(architecture.as_str()))
            {
                return Ok(Some(*context));
            }
        }
    }
    Ok(None)
}

fn skip_value(reader: &mut (impl Read + Seek), limit: u64, kind: u32) -> io::Result<()> {
    match kind {
        8 => {
            let size = u64le(reader)?;
            advance(reader, limit, size)
        }
        9 => {
            let element = u32le(reader)?;
            let count = u64le(reader)?;
            if count > MAX_ARRAY_ITEMS {
                return Err(invalid());
            }
            if element == 8 {
                for _ in 0..count {
                    let size = u64le(reader)?;
                    advance(reader, limit, size)?;
                }
                Ok(())
            } else {
                advance(
                    reader,
                    limit,
                    scalar_size(element)?
                        .checked_mul(count)
                        .ok_or_else(invalid)?,
                )
            }
        }
        _ => advance(reader, limit, scalar_size(kind)?),
    }
}

fn scalar_size(kind: u32) -> io::Result<u64> {
    match kind {
        0 | 1 | 7 => Ok(1),
        2 | 3 => Ok(2),
        4 | 5 | 6 => Ok(4),
        10 | 11 | 12 => Ok(8),
        _ => Err(invalid()),
    }
}

fn string(reader: &mut (impl Read + Seek), limit: u64, max: u64) -> io::Result<String> {
    let size = u64le(reader)?;
    if size > max || reader.stream_position()?.saturating_add(size) > limit {
        return Err(invalid());
    }
    let mut bytes = vec![0; size as usize];
    reader.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| invalid())
}

fn advance(reader: &mut (impl Read + Seek), limit: u64, amount: u64) -> io::Result<()> {
    let next = reader
        .stream_position()?
        .checked_add(amount)
        .filter(|next| *next <= limit)
        .ok_or_else(invalid)?;
    reader.seek(SeekFrom::Start(next))?;
    Ok(())
}

fn u32le(reader: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn u64le(reader: &mut impl Read) -> io::Result<u64> {
    let mut bytes = [0; 8];
    reader.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "GGUF metadata outside supported bounds",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn write_string(out: &mut Vec<u8>, value: &str) {
        out.extend((value.len() as u64).to_le_bytes());
        out.extend(value.as_bytes());
    }

    #[test]
    fn uses_context_from_the_language_model_architecture() -> io::Result<()> {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(0u64.to_le_bytes());
        bytes.extend(4u64.to_le_bytes());
        write_string(&mut bytes, "vision.context_length");
        bytes.extend(4u32.to_le_bytes());
        bytes.extend(512u32.to_le_bytes());
        write_string(&mut bytes, "general.architecture");
        bytes.extend(8u32.to_le_bytes());
        write_string(&mut bytes, "gemma4");
        write_string(&mut bytes, "tokenizer.ggml.tokens");
        bytes.extend(9u32.to_le_bytes());
        bytes.extend(8u32.to_le_bytes());
        bytes.extend(1u64.to_le_bytes());
        write_string(&mut bytes, "word");
        write_string(&mut bytes, "gemma4.context_length");
        bytes.extend(4u32.to_le_bytes());
        bytes.extend(131_072u32.to_le_bytes());
        let len = bytes.len() as u64;
        assert_eq!(read_context(&mut Cursor::new(bytes), len)?, Some(131_072));
        Ok(())
    }
}
