/// Build a plain ISO-BMFF box: u32 size + fourcc + payload.
pub fn mp4_box(fourcc: [u8; 4], payload: Vec<u8>) -> Vec<u8> {
    let size = checked_box_size(payload.len()).expect("MP4 box payload exceeds 32-bit box size");
    let mut out = Vec::with_capacity(size as usize);
    append_box(&mut out, fourcc, |out| out.extend(payload));
    out
}

pub(crate) fn append_box(out: &mut Vec<u8>, fourcc: [u8; 4], payload: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&fourcc);
    payload(out);
    let size =
        checked_box_size(out.len() - start - 8).expect("MP4 box payload exceeds 32-bit box size");
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

pub(crate) fn append_full_box(
    out: &mut Vec<u8>,
    fourcc: [u8; 4],
    version_flags: u32,
    payload: impl FnOnce(&mut Vec<u8>),
) {
    append_box(out, fourcc, |out| {
        out.extend_from_slice(&version_flags.to_be_bytes());
        payload(out);
    });
}

fn checked_box_size(payload_len: usize) -> Result<u32, &'static str> {
    payload_len
        .checked_add(8)
        .and_then(|size| u32::try_from(size).ok())
        .ok_or("MP4 box payload exceeds 32-bit box size")
}

/// Build a "full box": version byte + 24-bit flags precede the payload.
pub fn full_box(fourcc: [u8; 4], version: u8, flags: u32, payload: Vec<u8>) -> Vec<u8> {
    let size = checked_box_size(payload.len().saturating_add(4))
        .expect("MP4 full-box payload exceeds 32-bit box size");
    let mut out = Vec::with_capacity(size as usize);
    let version_flags = u32::from(version) << 24 | (flags & 0x00ff_ffff);
    append_full_box(&mut out, fourcc, version_flags, |out| out.extend(payload));
    out
}

/// Chainable big-endian byte builder for box payloads.
#[derive(Default)]
pub struct Payload(Vec<u8>);

impl Payload {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    pub fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_box_is_size_fourcc_payload() {
        let b = mp4_box(*b"ftyp", vec![1, 2, 3, 4]);
        assert_eq!(b.len(), 12);
        assert_eq!(&b[0..4], &12u32.to_be_bytes());
        assert_eq!(&b[4..8], b"ftyp");
        assert_eq!(&b[8..], &[1, 2, 3, 4]);
    }

    #[test]
    fn full_box_prepends_version_and_flags() {
        let b = full_box(*b"tfdt", 1, 0x000002, vec![9]);
        assert_eq!(b.len(), 13);
        assert_eq!(b[8], 1); // version
        assert_eq!(&b[9..12], &[0x00, 0x00, 0x02]); // 24-bit flags
        assert_eq!(b[12], 9);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn plain_box_size_rejects_payloads_that_need_a_large_size_header() {
        let err = checked_box_size(u32::MAX as usize).unwrap_err();
        assert_eq!(err, "MP4 box payload exceeds 32-bit box size");
    }

    #[test]
    fn payload_builder_emits_big_endian() {
        let mut p = Payload::new();
        p.u8(1).u16(2).u32(3).u64(4).bytes(b"ab").i32(-1);
        assert_eq!(
            p.into_vec(),
            vec![1, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 4, b'a', b'b', 0xFF, 0xFF, 0xFF, 0xFF]
        );
    }
}
