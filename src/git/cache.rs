//! Minimal little-endian encoding for the on-disk log cache.

const MAGIC: &[u8; 8] = b"MXLOG\0\0\x01";

pub struct Writer(Vec<u8>);

impl Writer {
    pub fn new() -> Self {
        Self(MAGIC.to_vec())
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    pub fn number(&mut self, number: u32) {
        self.bytes(&number.to_le_bytes());
    }

    pub fn long(&mut self, number: i64) {
        self.bytes(&number.to_le_bytes());
    }

    pub fn text(&mut self, text: &str) {
        self.number(text.len() as u32);
        self.bytes(text.as_bytes());
    }

    pub fn finish(self) -> Vec<u8> {
        self.0
    }
}

pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn open(content: &'a [u8]) -> Option<Self> {
        content.strip_prefix(MAGIC).map(Self)
    }

    pub fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(bytes)
    }

    pub fn number(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(4)?.try_into().ok()?))
    }

    pub fn long(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.bytes(8)?.try_into().ok()?))
    }

    pub fn text(&mut self) -> Option<&'a str> {
        let length: usize = self.number()? as usize;
        std::str::from_utf8(self.bytes(length)?).ok()
    }
}
