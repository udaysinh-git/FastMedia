use bytes::Bytes;
use fm_core::{AllocError, ByteSource, DecodeCtx, DecodeError, SNIFF_LEN};

const CHUNK: usize = 1 << 20;

/// Reads the first bytes of a file for sniffing.
pub fn read_head(src: &dyn ByteSource, ctx: &DecodeCtx) -> Result<Bytes, DecodeError> {
    if let Some(whole) = src.whole() {
        return Ok(whole.slice(..whole.len().min(SNIFF_LEN)));
    }
    let mut head = vec![0; SNIFF_LEN];
    let len = fill(src, 0, &mut head, ctx)?;
    head.truncate(len);
    Ok(head.into())
}

/// Reads the whole file, or takes the copy that is already in memory.
pub fn read_whole(src: &dyn ByteSource, ctx: &DecodeCtx) -> Result<Bytes, DecodeError> {
    if let Some(whole) = src.whole() {
        ctx.limits.check_input(whole.len() as u64)?;
        return Ok(whole);
    }
    let known = src.len();
    ctx.limits.check_input(known.unwrap_or(0))?;
    let mut file = Vec::new();
    // One byte more than the known size, so that the last read reports the end.
    reserve(&mut file, known.map_or(0, |k| k + 1))?;
    loop {
        let start = file.len();
        let rest = known.map_or(CHUNK as u64, |k| (k + 1).saturating_sub(start as u64));
        let chunk = rest.clamp(1, CHUNK as u64) as usize;
        reserve(&mut file, chunk as u64)?;
        file.resize(start + chunk, 0);
        let count = fill(src, start as u64, &mut file[start..], ctx)?;
        file.truncate(start + count);
        ctx.limits.check_input(file.len() as u64)?;
        if count < chunk {
            return Ok(file.into());
        }
    }
}

fn reserve(file: &mut Vec<u8>, bytes: u64) -> Result<(), DecodeError> {
    let error = AllocError { bytes };
    let additional = usize::try_from(bytes).map_err(|_| error)?;
    file.try_reserve(additional).map_err(|_| error)?;
    Ok(())
}

/// Fails when `bytes` of memory are not there right now. For crates that end the process when an
/// allocation of their own fails.
pub fn probe(bytes: u64) -> Result<(), DecodeError> {
    reserve(&mut Vec::new(), bytes)
}

pub fn u16_le(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

pub fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// Repeats short reads. Returns less than the length of `buf` only at the end of the file.
pub fn fill(
    src: &dyn ByteSource,
    offset: u64,
    buf: &mut [u8],
    ctx: &DecodeCtx,
) -> Result<usize, DecodeError> {
    let mut filled = 0;
    while filled < buf.len() {
        ctx.check()?;
        match src.read_at(offset + filled as u64, &mut buf[filled..], ctx.cancel)? {
            0 => break,
            count => filled += count,
        }
    }
    Ok(filled)
}

#[cfg(test)]
mod tests {
    use fm_core::{Cancel, Limits, VfsErrorKind};
    use fm_testkit::ScriptedSource;

    use super::*;

    fn data() -> Vec<u8> {
        (0..3 * CHUNK as u32 + 5).map(|i| (i % 251) as u8).collect()
    }

    fn read(source: &ScriptedSource, limits: &Limits) -> Result<Bytes, DecodeError> {
        read_whole(source, &DecodeCtx::new(&Cancel::new(), limits))
    }

    #[test]
    fn short_reads_give_the_whole_file() {
        let limits = Limits::for_open();
        let source = ScriptedSource::new(data()).short_reads(70_000);
        assert_eq!(read(&source, &limits).unwrap(), data());
        let source = ScriptedSource::new(data()).size_unknown();
        assert_eq!(read(&source, &limits).unwrap(), data());
        let source = ScriptedSource::new(vec![]);
        assert!(read(&source, &limits).unwrap().is_empty());
    }

    #[test]
    fn cancel_stops_after_the_current_read() {
        let limits = Limits::for_open();
        let source = ScriptedSource::new(data())
            .short_reads(1000)
            .cancel_at(5000);
        let result = read(&source, &limits);
        assert!(matches!(result, Err(DecodeError::Cancelled)));
        assert_eq!(source.bytes_read(), 6000);
    }

    #[test]
    fn errors_and_limits_are_reported() {
        let mut limits = Limits::for_open();
        let source = ScriptedSource::new(data()).fail_at(9, VfsErrorKind::ConnectionLost);
        let result = read(&source, &limits);
        assert!(
            matches!(result, Err(DecodeError::Source(e)) if e.kind == VfsErrorKind::ConnectionLost)
        );
        limits.max_input_bytes = 1000;
        let source = ScriptedSource::new(data());
        let known = read(&source, &limits);
        assert!(matches!(known, Err(DecodeError::TooLarge { .. })));
        assert_eq!(source.bytes_read(), 0);
        let unknown = read(&ScriptedSource::new(data()).size_unknown(), &limits);
        assert!(matches!(unknown, Err(DecodeError::TooLarge { .. })));
    }
}
