//! Writes Protocol Buffers messages. Fields go by their number in the `.proto` files.

#[derive(Default)]
pub(super) struct Message(pub Vec<u8>);

impl Message {
    fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }

    fn key(&mut self, field: u64, wire_type: u64) {
        self.varint(field << 3 | wire_type);
    }

    /// An integer, boolean or enum.
    pub fn int(mut self, field: u64, value: u64) -> Self {
        self.key(field, 0);
        self.varint(value);
        self
    }

    pub fn double(mut self, field: u64, value: f64) -> Self {
        self.key(field, 1);
        self.0.extend(value.to_le_bytes());
        self
    }

    pub fn float(mut self, field: u64, value: f32) -> Self {
        self.key(field, 5);
        self.0.extend(value.to_le_bytes());
        self
    }

    /// Text or bytes.
    pub fn bytes(mut self, field: u64, value: impl AsRef<[u8]>) -> Self {
        self.key(field, 2);
        self.varint(value.as_ref().len() as u64);
        self.0.extend(value.as_ref());
        self
    }

    pub fn message(self, field: u64, value: Message) -> Self {
        self.bytes(field, value.0)
    }

    pub fn messages(self, field: u64, values: impl IntoIterator<Item = Message>) -> Self {
        values.into_iter().fold(self, |out, value| out.message(field, value))
    }

    pub fn texts<'a>(self, field: u64, values: impl IntoIterator<Item = &'a String>) -> Self {
        values.into_iter().fold(self, |out, value| out.bytes(field, value))
    }

    /// An entry of a map from text to messages.
    pub fn entry(self, field: u64, key: &str, value: Message) -> Self {
        self.message(field, Message::default().bytes(1, key).message(2, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of the Protocol Buffers documentation.
    #[test]
    fn follows_the_encoding() {
        let inner = Message::default().int(1, 150);
        assert_eq!(inner.0, [0x08, 0x96, 0x01]);
        let outer = Message::default().bytes(2, "testing").message(3, inner);
        assert_eq!(outer.0, [b"\x12\x07testing".as_slice(), b"\x1a\x03\x08\x96\x01"].concat());
    }
}
