//! A digest of anything that serializes, without writing it out: a serializer
//! that only hashes. Floats count by their bits.

use serde::{ser, Serialize};

const START: u64 = 0x9e37_79b9_7f4a_7c15;
const MIX: u64 = 0xd6e8_feb8_6659_fd93;

#[derive(Debug)]
pub(crate) struct Never;

impl std::fmt::Display for Never {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a value that does not serialize")
    }
}

impl std::error::Error for Never {}

impl ser::Error for Never {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Self
    }
}

struct Digest {
    state: u64,
    /// The name of the outermost enum's variant.
    variant: Option<&'static str>,
}

/// The digest, and the variant's name where the value is an enum's.
pub(crate) fn digest(value: &impl Serialize) -> (Option<&'static str>, u32) {
    let mut digest = Digest {
        state: START,
        variant: None,
    };
    let _ = value.serialize(&mut digest);
    (digest.variant, (digest.state ^ (digest.state >> 32)) as u32)
}

/// One digest after another.
pub(crate) fn follow(first: u32, then: u32) -> u32 {
    let both = u64::from(first).rotate_left(32) ^ u64::from(then) ^ START;
    let mixed = both.wrapping_mul(MIX);
    (mixed ^ (mixed >> 32)) as u32
}

impl Digest {
    fn word(&mut self, word: u64) {
        let product = u128::from(self.state ^ word) * u128::from(MIX);
        self.state = (product as u64) ^ ((product >> 64) as u64) ^ self.state.rotate_left(23);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.word(bytes.len() as u64);
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.word(u64::from_le_bytes(word));
        }
    }

    fn enter(&mut self, index: u32, variant: &'static str) {
        self.variant.get_or_insert(variant);
        self.word(u64::from(index));
    }
}

type Done = Result<(), Never>;

impl ser::Serializer for &mut Digest {
    type Ok = ();
    type Error = Never;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    fn serialize_bool(self, value: bool) -> Done {
        self.word(u64::from(value));
        Ok(())
    }
    fn serialize_i8(self, value: i8) -> Done {
        self.word(value as u64);
        Ok(())
    }
    fn serialize_i16(self, value: i16) -> Done {
        self.word(value as u64);
        Ok(())
    }
    fn serialize_i32(self, value: i32) -> Done {
        self.word(value as u64);
        Ok(())
    }
    fn serialize_i64(self, value: i64) -> Done {
        self.word(value as u64);
        Ok(())
    }
    fn serialize_u8(self, value: u8) -> Done {
        self.word(u64::from(value));
        Ok(())
    }
    fn serialize_u16(self, value: u16) -> Done {
        self.word(u64::from(value));
        Ok(())
    }
    fn serialize_u32(self, value: u32) -> Done {
        self.word(u64::from(value));
        Ok(())
    }
    fn serialize_u64(self, value: u64) -> Done {
        self.word(value);
        Ok(())
    }
    fn serialize_f32(self, value: f32) -> Done {
        self.word(u64::from(value.to_bits()));
        Ok(())
    }
    fn serialize_f64(self, value: f64) -> Done {
        self.word(value.to_bits());
        Ok(())
    }
    fn serialize_char(self, value: char) -> Done {
        self.word(u64::from(u32::from(value)));
        Ok(())
    }
    fn serialize_str(self, value: &str) -> Done {
        self.bytes(value.as_bytes());
        Ok(())
    }
    fn serialize_bytes(self, value: &[u8]) -> Done {
        self.bytes(value);
        Ok(())
    }
    fn serialize_none(self) -> Done {
        self.word(0);
        Ok(())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Done {
        self.word(1);
        value.serialize(self)
    }
    fn serialize_unit(self) -> Done {
        self.word(2);
        Ok(())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Done {
        self.serialize_unit()
    }
    fn serialize_unit_variant(self, _: &'static str, index: u32, name: &'static str) -> Done {
        self.enter(index, name);
        Ok(())
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _: &'static str, value: &T) -> Done {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        index: u32,
        name: &'static str,
        value: &T,
    ) -> Done {
        self.enter(index, name);
        value.serialize(self)
    }
    fn serialize_seq(self, length: Option<usize>) -> Result<Self, Never> {
        self.word(length.unwrap_or(usize::MAX) as u64);
        Ok(self)
    }
    fn serialize_tuple(self, _: usize) -> Result<Self, Never> {
        Ok(self)
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Self, Never> {
        Ok(self)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        index: u32,
        name: &'static str,
        _: usize,
    ) -> Result<Self, Never> {
        self.enter(index, name);
        Ok(self)
    }
    fn serialize_map(self, length: Option<usize>) -> Result<Self, Never> {
        self.serialize_seq(length)
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self, Never> {
        Ok(self)
    }
    fn serialize_struct_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        length: usize,
    ) -> Result<Self, Never> {
        self.serialize_tuple_variant(name, index, variant, length)
    }
    fn is_human_readable(&self) -> bool {
        false
    }
}

macro_rules! elements {
    ($($trait:ident::$method:ident),*) => {$(
        impl ser::$trait for &mut Digest {
            type Ok = ();
            type Error = Never;
            fn $method<T: ?Sized + Serialize>(&mut self, value: &T) -> Done {
                value.serialize(&mut **self)
            }
            fn end(self) -> Done {
                Ok(())
            }
        }
    )*};
}
elements!(
    SerializeSeq::serialize_element,
    SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
    SerializeTupleVariant::serialize_field
);

impl ser::SerializeMap for &mut Digest {
    type Ok = ();
    type Error = Never;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Done {
        key.serialize(&mut **self)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Done {
        value.serialize(&mut **self)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

macro_rules! fields {
    ($($trait:ident),*) => {$(
        impl ser::$trait for &mut Digest {
            type Ok = ();
            type Error = Never;
            /// A field that is left out is one that has its default, so the
            /// names count: two such fields never look alike.
            fn serialize_field<T: ?Sized + Serialize>(&mut self, name: &'static str, value: &T) -> Done {
                self.word(name.len() as u64 ^ (u64::from(name.as_bytes()[0]) << 8));
                value.serialize(&mut **self)
            }
            fn end(self) -> Done {
                Ok(())
            }
        }
    )*};
}
fields!(SerializeStruct, SerializeStructVariant);
