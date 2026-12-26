//! Long runs of numbers in a binary format: a mesh's streams and a scatter
//! patch's copies cross the browser's module boundary as CBOR
//! (`rusty-web-wire`), where serde would write each number as an item of its
//! own and read it back one at a time. A format that is not human-readable
//! gets the run as one byte string, each value little-endian; a
//! human-readable one (JSON: scene snapshots, the product's calls) gets its
//! values as before. Reading takes what the format holds: JSON's array, or
//! the byte string. It cannot ask the format which one it is, because an
//! internally tagged enum's buffered content (`MeshPayloadSource`) reports
//! itself human-readable whatever the format.
//!
//! A cube mesh's faces mean nothing read by eye, and a scene has millions: a
//! human-readable format gets them as the base64 of their bytes ([`faces`]).

use serde::de::{Deserialize, Deserializer, SeqAccess, Visitor};
use serde::ser::{Serialize, Serializer};

/// A value of a fixed number of little-endian bytes.
pub trait Packed: Sized {
    const SIZE: usize;
    fn put(&self, bytes: &mut Vec<u8>);
    /// From `SIZE` bytes.
    fn get(bytes: &[u8]) -> Self;
}

macro_rules! packed_number {
    ($($number:ty),*) => {$(
        impl Packed for $number {
            const SIZE: usize = std::mem::size_of::<$number>();
            fn put(&self, bytes: &mut Vec<u8>) {
                bytes.extend_from_slice(&self.to_le_bytes());
            }
            fn get(bytes: &[u8]) -> Self {
                let mut le = [0; std::mem::size_of::<$number>()];
                le.copy_from_slice(bytes);
                <$number>::from_le_bytes(le)
            }
        }
    )*};
}
packed_number!(f32, u32, u16, u8);

impl<const COUNT: usize> Packed for [u32; COUNT] {
    const SIZE: usize = COUNT * u32::SIZE;
    fn put(&self, bytes: &mut Vec<u8>) {
        self.iter().for_each(|value| value.put(bytes));
    }
    fn get(bytes: &[u8]) -> Self {
        std::array::from_fn(|at| u32::get(&bytes[at * u32::SIZE..][..u32::SIZE]))
    }
}

impl Packed for [f32; 4] {
    const SIZE: usize = 4 * f32::SIZE;
    fn put(&self, bytes: &mut Vec<u8>) {
        self.iter().for_each(|value| value.put(bytes));
    }
    fn get(bytes: &[u8]) -> Self {
        std::array::from_fn(|at| f32::get(&bytes[at * f32::SIZE..][..f32::SIZE]))
    }
}

pub fn serialize<T: Packed + Serialize, S: Serializer>(
    values: &[T],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if serializer.is_human_readable() {
        return values.serialize(serializer);
    }
    let mut bytes = Vec::with_capacity(values.len() * T::SIZE);
    for value in values {
        value.put(&mut bytes);
    }
    serializer.serialize_bytes(&bytes)
}

/// [`serialize`] and [`deserialize`] for a cube mesh's faces.
pub(crate) mod faces {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::de::Error;

    use super::*;
    use crate::MeshStream;

    pub fn serialize<S: Serializer>(
        faces: &MeshStream<[u32; 2]>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if !serializer.is_human_readable() {
            return super::serialize(faces, serializer);
        }
        let mut bytes = Vec::with_capacity(faces.len() * <[u32; 2]>::SIZE);
        faces.iter().for_each(|face| face.put(&mut bytes));
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<MeshStream<[u32; 2]>, D::Error> {
        struct Faces;
        impl Visitor<'_> for Faces {
            type Value = Vec<[u32; 2]>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("faces of eight bytes, or the base64 of them")
            }

            fn visit_bytes<E>(self, bytes: &[u8]) -> Result<Self::Value, E> {
                let size = <[u32; 2]>::SIZE;
                Ok(bytes.chunks_exact(size).map(Packed::get).collect())
            }

            fn visit_str<E: Error>(self, text: &str) -> Result<Self::Value, E> {
                self.visit_bytes(&STANDARD.decode(text).map_err(E::custom)?)
            }
        }
        deserializer.deserialize_any(Faces).map(Into::into)
    }
}

pub fn deserialize<'de, T, D>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    T: Packed + Deserialize<'de>,
    D: Deserializer<'de>,
{
    struct Run<T>(std::marker::PhantomData<T>);
    impl<'de, T: Packed + Deserialize<'de>> Visitor<'de> for Run<T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a sequence of values, or their little-endian bytes")
        }

        fn visit_bytes<E>(self, bytes: &[u8]) -> Result<Vec<T>, E> {
            Ok(bytes.chunks_exact(T::SIZE).map(T::get).collect())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut values = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(1 << 16));
            while let Some(value) = seq.next_element()? {
                values.push(value);
            }
            Ok(values)
        }
    }
    deserializer.deserialize_any(Run(std::marker::PhantomData))
}
