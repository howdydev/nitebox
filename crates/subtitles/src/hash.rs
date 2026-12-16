//! The OpenSubtitles "movie hash": file size plus the 64-bit little-endian
//! word sums of the first and last 64 KiB. A match means the subtitle was
//! made for this exact file, so its timing fits.

use std::io::{self, Read, Seek, SeekFrom};

const CHUNK: u64 = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum HashError {
    #[error("file is smaller than 128 KiB")]
    TooSmall,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Hash a seekable file (e.g. a local file or a finished torrent file).
/// Returns 16 lower-case hex digits.
pub fn movie_hash<R: Read + Seek>(mut r: R) -> Result<String, HashError> {
    let size = r.seek(SeekFrom::End(0))?;
    if size < CHUNK * 2 {
        return Err(HashError::TooSmall);
    }
    let mut hash = size;
    let mut buf = vec![0u8; CHUNK as usize];
    for start in [0, size - CHUNK] {
        r.seek(SeekFrom::Start(start))?;
        r.read_exact(&mut buf)?;
        let (words, _) = buf.as_chunks::<8>();
        for word in words {
            hash = hash.wrapping_add(u64::from_le_bytes(*word));
        }
    }
    Ok(format!("{hash:016x}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn zero_file_hash_is_its_size() {
        let data = vec![0u8; 200_000];
        assert_eq!(
            movie_hash(Cursor::new(data)).unwrap(),
            format!("{:016x}", 200_000)
        );
    }

    #[test]
    fn sums_words_of_head_and_tail() {
        let mut data = vec![0u8; 300_000];
        data[0] = 1; // first word of the head
        data[300_000 - 8] = 2; // last word of the tail
        data[1] = 1; // second byte of the head: adds 256
        data[100_000] = 9; // in the middle: not hashed
        assert_eq!(
            movie_hash(Cursor::new(data)).unwrap(),
            format!("{:016x}", 300_000 + 1 + 256 + 2)
        );
    }

    #[test]
    fn too_small() {
        assert!(matches!(
            movie_hash(Cursor::new(vec![0u8; 100])),
            Err(HashError::TooSmall)
        ));
    }
}
