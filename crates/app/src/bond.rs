//! The little binary format Windows keeps some of its settings in (Bond's "Compact Binary", first
//! version). It is read whole into fields and written back from them, so whoever changes one value
//! can first check that the rest comes out byte for byte as it was.

/// What a field holds. Numbers keep the kind they were written as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    U8(u8),
    I8(i8),
    /// 16, 32 or 64 bits, by the format's own number for the kind.
    Unsigned(u8, u64),
    Signed(u8, i64),
    Struct(Vec<Field>),
    /// A list of single bytes; the kind of its elements, and the bytes.
    Bytes(u8, Vec<u8>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub id: u16,
    pub value: Value,
}

const BOOL: u8 = 2;
const UINT8: u8 = 3;
const UINT64: u8 = 6;
const STRUCT: u8 = 10;
const LIST: u8 = 11;
const INT8: u8 = 14;
pub const INT16: u8 = 15;
pub const INT32: u8 = 16;
const INT64: u8 = 17;

/// What every such value starts with: "CB", version 1.
const MAGIC: [u8; 4] = [0x43, 0x42, 1, 0];

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn byte(&mut self) -> Option<u8> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*first)
    }
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    fn fields(&mut self, depth: u8) -> Option<Vec<Field>> {
        let mut out = vec![];
        loop {
            let head = self.byte()?;
            let kind = head & 0x1f;
            if head == 0 {
                return Some(out);
            }
            let id = match head >> 5 {
                6 => u16::from(self.byte()?),
                7 => u16::from_le_bytes([self.byte()?, self.byte()?]),
                id => u16::from(id),
            };
            let value = match kind {
                BOOL => Value::Bool(self.byte()? != 0),
                UINT8 => Value::U8(self.byte()?),
                INT8 => Value::I8(self.byte()?.cast_signed()),
                4..=UINT64 => Value::Unsigned(kind, self.varint()?),
                INT16..=INT64 => {
                    let v = self.varint()?;
                    Value::Signed(kind, (v >> 1).cast_signed() ^ -(v & 1).cast_signed())
                }
                STRUCT if depth < 8 => Value::Struct(self.fields(depth + 1)?),
                LIST => {
                    let of = self.byte()?;
                    let n = usize::try_from(self.varint()?).ok()?;
                    if !matches!(of, UINT8 | INT8) || n > self.0.len() {
                        return None;
                    }
                    let (list, rest) = self.0.split_at(n);
                    self.0 = rest;
                    Value::Bytes(of, list.to_vec())
                }
                // Text, maps, fractions: nothing kept here has them.
                _ => return None,
            };
            out.push(Field { id, value });
        }
    }
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v & 0x7f) as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put(fields: &[Field], out: &mut Vec<u8>) {
    for f in fields {
        let kind = match &f.value {
            Value::Bool(_) => BOOL,
            Value::U8(_) => UINT8,
            Value::I8(_) => INT8,
            Value::Unsigned(k, _) | Value::Signed(k, _) => *k,
            Value::Struct(_) => STRUCT,
            Value::Bytes(..) => LIST,
        };
        match f.id {
            0..=5 => out.push((f.id as u8) << 5 | kind),
            6..=0xff => out.extend([6 << 5 | kind, f.id as u8]),
            _ => {
                out.push(7 << 5 | kind);
                out.extend(f.id.to_le_bytes());
            }
        }
        match &f.value {
            Value::Bool(b) => out.push(u8::from(*b)),
            Value::U8(b) => out.push(*b),
            Value::I8(b) => out.push(b.cast_unsigned()),
            Value::Unsigned(_, v) => varint(*v, out),
            Value::Signed(_, v) => varint((v << 1 ^ v >> 63).cast_unsigned(), out),
            Value::Struct(inner) => put(inner, out),
            Value::Bytes(of, list) => {
                out.push(*of);
                varint(list.len() as u64, out);
                out.extend(list);
            }
        }
    }
    out.push(0);
}

/// The fields of a value. `None` unless writing them again gives exactly the same bytes, up to the
/// zeros Windows leaves at the end.
pub fn read(bytes: &[u8]) -> Option<(Vec<Field>, usize)> {
    let mut r = Reader(bytes.strip_prefix(&MAGIC)?);
    let fields = r.fields(0)?;
    let zeros = r.0.len();
    if r.0.iter().any(|b| *b != 0) || write(&fields, zeros) != bytes {
        return None;
    }
    Some((fields, zeros))
}

pub fn write(fields: &[Field], zeros: usize) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    put(fields, &mut out);
    out.resize(out.len() + zeros, 0);
    out
}

pub fn get(fields: &[Field], id: u16) -> Option<&Value> {
    fields.iter().find(|f| f.id == id).map(|f| &f.value)
}

/// Sets a field, or takes it out, keeping them in the order of their numbers.
pub fn set(fields: &mut Vec<Field>, id: u16, value: Option<Value>) {
    fields.retain(|f| f.id != id);
    if let Some(value) = value {
        let at = fields.iter().position(|f| f.id > id).unwrap_or(fields.len());
        fields.insert(at, Field { id, value });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_come_back_as_they_were() {
        let fields = vec![
            Field { id: 0, value: Value::Bool(true) },
            Field { id: 1, value: Value::Signed(INT32, -300) },
            Field { id: 7, value: Value::Unsigned(UINT64, u64::MAX) },
            Field { id: 40, value: Value::Signed(INT16, 4000) },
            Field { id: 300, value: Value::Struct(vec![Field { id: 0, value: Value::I8(-3) }]) },
            Field { id: 301, value: Value::Bytes(INT8, vec![1, 0, 255]) },
        ];
        let bytes = write(&fields, 2);
        assert_eq!(read(&bytes), Some((fields, 2)));
    }

    #[test]
    fn what_is_not_understood_is_refused() {
        assert_eq!(read(b""), None);
        assert_eq!(read(&[0x43, 0x42, 2, 0, 0]), None);
        // A text, a list longer than the rest, something after the end, a cut.
        assert_eq!(read(&[0x43, 0x42, 1, 0, 9, 1, b'a', 0]), None);
        assert_eq!(read(&[0x43, 0x42, 1, 0, 11, 14, 90, 1, 0]), None);
        assert_eq!(read(&[0x43, 0x42, 1, 0, 0, 5]), None);
        assert_eq!(read(&[0x43, 0x42, 1, 0, 2]), None);
        // The same number written the long way would not come out the same.
        assert_eq!(read(&[0x43, 0x42, 1, 0, 6, 0x81, 0x00, 0]), None);
    }

    #[test]
    fn fields_stay_in_order() {
        let mut f = vec![Field { id: 0, value: Value::Bool(true) }, Field { id: 20, value: Value::Bool(true) }];
        set(&mut f, 10, Some(Value::Bool(false)));
        assert_eq!(f.iter().map(|f| f.id).collect::<Vec<_>>(), [0, 10, 20]);
        set(&mut f, 0, None);
        assert_eq!(f.iter().map(|f| f.id).collect::<Vec<_>>(), [10, 20]);
        assert_eq!(get(&f, 10), Some(&Value::Bool(false)));
    }
}
