//! Reads the MessagePack input in place.
//!
//! A value is known by the position of its marker, and nothing is allocated for it until it is
//! returned to the guest. A returned string is the address of its marker. A returned object or
//! array is a [`Node`], which keeps the positions of the elements reached so far. Everything that
//! isn't asked for is only stepped over.

use crate::read::{ErrorCode, NanBox};
use bumpalo::{collections::Vec, Bump};
use rmp::Marker;
use std::num::NonZeroUsize;

#[derive(Clone, Copy)]
pub(crate) struct Input<'a> {
    bytes: &'a [u8],
}

/// An object or array that was returned to the guest.
pub(crate) struct Node<'a> {
    is_object: bool,
    len: usize,
    /// The position of the first element.
    start: usize,
    /// The elements reached so far, in order.
    elements: Vec<'a, Element<'a>>,
}

struct Element<'a> {
    key_position: usize,
    value: Value<'a>,
}

#[derive(Clone, Copy)]
enum Value<'a> {
    /// The position of a value that has no node.
    At(usize),
    /// An object or array that was returned before.
    Node(*mut Node<'a>),
}

/// In [`AFTER`], a marker with its length after it, or one that isn't used.
const LONG: u8 = u8::MAX;

/// The bytes and the values that follow each marker.
static AFTER: [(u8, u8); 256] = {
    let mut after = [(0, 0); 256];
    let mut marker = 0;
    while marker < 256 {
        after[marker] = match Marker::from_u8(marker as u8) {
            Marker::FixPos(_) | Marker::FixNeg(_) => (0, 0),
            Marker::Null | Marker::True | Marker::False => (0, 0),
            Marker::U8 | Marker::I8 => (1, 0),
            Marker::U16 | Marker::I16 => (2, 0),
            Marker::U32 | Marker::I32 | Marker::F32 => (4, 0),
            Marker::U64 | Marker::I64 | Marker::F64 => (8, 0),
            Marker::FixStr(len) => (len, 0),
            Marker::FixArray(len) => (0, len),
            Marker::FixMap(len) => (0, len * 2),
            _ => (LONG, 0),
        };
        marker += 1;
    }
    after
};

impl<'a> Input<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    fn marker(self, position: usize) -> Option<Marker> {
        self.bytes.get(position).map(|byte| Marker::from_u8(*byte))
    }

    #[inline(always)]
    fn read<const N: usize>(self, position: usize) -> Option<[u8; N]> {
        self.bytes.get(position..)?.first_chunk().copied()
    }

    #[inline(always)]
    fn read_u8(self, position: usize) -> Option<usize> {
        self.bytes.get(position).map(|n| *n as usize)
    }

    #[inline(always)]
    fn read_u16(self, position: usize) -> Option<usize> {
        self.read(position).map(|n| u16::from_be_bytes(n) as usize)
    }

    #[inline(always)]
    fn read_u32(self, position: usize) -> Option<usize> {
        self.read(position).map(|n| u32::from_be_bytes(n) as usize)
    }

    /// The position after `count` values. It is never zero, which lets it return in one register.
    fn step_over(self, mut position: usize, mut count: usize) -> Option<NonZeroUsize> {
        while count > 0 {
            let marker = *self.bytes.get(position)?;
            position += 1;
            count -= 1;
            let (bytes, values) = AFTER[marker as usize];
            if bytes != LONG {
                position += bytes as usize;
                count += values as usize;
                continue;
            }
            let (bytes, values) = match marker {
                0xd9 => (self.read_u8(position)?.checked_add(1)?, 0),
                0xda => (self.read_u16(position)?.checked_add(2)?, 0),
                0xdb => (self.read_u32(position)?.checked_add(4)?, 0),
                0xdc => (2, self.read_u16(position)?),
                0xdd => (4, self.read_u32(position)?),
                0xde => (2, self.read_u16(position)?.checked_mul(2)?),
                0xdf => (4, self.read_u32(position)?.checked_mul(2)?),
                _ => return None,
            };
            position = position.checked_add(bytes)?;
            count = count.checked_add(values)?;
            // Every value takes at least a byte. This also keeps the count from overflowing.
            if count > self.bytes.len() {
                return None;
            }
        }
        NonZeroUsize::new(position)
    }

    /// The text of the string at a position.
    #[inline(always)]
    fn str(self, position: usize) -> Option<&'a [u8]> {
        let next = position + 1;
        let (start, len) = match *self.bytes.get(position)? {
            marker @ 0xa0..=0xbf => (next, (marker & 0x1f) as usize),
            0xd9 => (next + 1, self.read_u8(next)?),
            0xda => (next + 2, self.read_u16(next)?),
            0xdb => (next + 4, self.read_u32(next)?),
            _ => return None,
        };
        self.bytes.get(start..)?.get(..len)
    }

    pub(crate) fn root(self, bump: &'a Bump) -> NanBox {
        self.encode(&mut Value::At(0), bump)
    }

    /// Returns a value to the guest. An object or array gets its node here.
    #[inline(always)]
    fn encode(self, value: &mut Value<'a>, bump: &'a Bump) -> NanBox {
        let position = match value {
            Value::At(position) => *position,
            // Safety: nodes live as long as the input.
            Value::Node(node) => return unsafe { &**node }.encode(),
        };
        self.encode_at(position, value, bump)
            .unwrap_or(NanBox::error(ErrorCode::ReadError))
    }

    #[inline(always)]
    fn encode_at(self, position: usize, value: &mut Value<'a>, bump: &'a Bump) -> Option<NanBox> {
        let next = position + 1;
        let number = match self.marker(position)? {
            Marker::Null => return Some(NanBox::null()),
            Marker::True => return Some(NanBox::bool(true)),
            Marker::False => return Some(NanBox::bool(false)),
            Marker::FixStr(_) | Marker::Str8 | Marker::Str16 | Marker::Str32 => {
                let address = self.bytes.as_ptr() as usize + position;
                return Some(NanBox::string(address, self.str(position)?.len()));
            }
            Marker::FixArray(len) => return self.node(false, len as usize, next, value, bump),
            Marker::Array16 => {
                return self.node(false, self.read_u16(next)?, next + 2, value, bump)
            }
            Marker::Array32 => {
                return self.node(false, self.read_u32(next)?, next + 4, value, bump)
            }
            Marker::FixMap(len) => return self.node(true, len as usize, next, value, bump),
            Marker::Map16 => return self.node(true, self.read_u16(next)?, next + 2, value, bump),
            Marker::Map32 => return self.node(true, self.read_u32(next)?, next + 4, value, bump),
            Marker::FixPos(n) => n as f64,
            Marker::FixNeg(n) => n as f64,
            Marker::U8 => u8::from_be_bytes(self.read(next)?) as f64,
            Marker::U16 => u16::from_be_bytes(self.read(next)?) as f64,
            Marker::U32 => u32::from_be_bytes(self.read(next)?) as f64,
            Marker::U64 => u64::from_be_bytes(self.read(next)?) as f64,
            Marker::I8 => i8::from_be_bytes(self.read(next)?) as f64,
            Marker::I16 => i16::from_be_bytes(self.read(next)?) as f64,
            Marker::I32 => i32::from_be_bytes(self.read(next)?) as f64,
            Marker::I64 => i64::from_be_bytes(self.read(next)?) as f64,
            Marker::F32 => f32::from_be_bytes(self.read(next)?) as f64,
            Marker::F64 => f64::from_be_bytes(self.read(next)?),
            _ => return None,
        };
        Some(NanBox::number(number))
    }

    #[inline(never)]
    fn node(
        self,
        is_object: bool,
        len: usize,
        start: usize,
        value: &mut Value<'a>,
        bump: &'a Bump,
    ) -> Option<NanBox> {
        // Every element takes at least a byte, so don't allocate for more than there can be.
        if len > self.bytes.len() {
            return None;
        }
        let node = bump.alloc(Node {
            is_object,
            len,
            start,
            elements: Vec::with_capacity_in(len, bump),
        });
        *value = Value::Node(node);
        Some(node.encode())
    }
}

impl<'a> Node<'a> {
    pub(crate) fn mut_from_raw(raw: *mut Self) -> Result<&'a mut Self, ErrorCode> {
        // Safety: the guest only holds nodes of this input.
        unsafe { raw.as_mut() }.ok_or(ErrorCode::ReadError)
    }

    fn encode(&self) -> NanBox {
        let ptr = self as *const _ as usize;
        if self.is_object {
            NanBox::obj(ptr, self.len)
        } else {
            NanBox::array(ptr, self.len)
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// The position after the elements reached so far.
    fn end_of_reached(&self, input: Input<'a>) -> Option<NonZeroUsize> {
        match self.elements.last().map(|element| element.value) {
            None => NonZeroUsize::new(self.start),
            Some(Value::At(position)) => input.step_over(position, 1),
            Some(Value::Node(node)) => {
                // Safety: nodes live as long as the input.
                let node = unsafe { &*node };
                let left = node.len - node.elements.len();
                let values = if node.is_object { left * 2 } else { left };
                input.step_over(node.end_of_reached(input)?.get(), values)
            }
        }
    }

    /// Reaches the next element, and returns its key in an object.
    #[inline(always)]
    fn reach_next(&mut self, input: Input<'a>) -> Option<&'a [u8]> {
        let position = self.end_of_reached(input)?.get();
        let (key, value) = if self.is_object {
            let key = input.str(position)?;
            let end = key.as_ptr() as usize + key.len() - input.bytes.as_ptr() as usize;
            (key, end)
        } else {
            (&[][..], position)
        };
        self.elements.push(Element {
            key_position: position,
            value: Value::At(value),
        });
        Some(key)
    }

    #[inline(always)]
    fn element(&mut self, index: usize, input: Input<'a>) -> Result<&mut Element<'a>, ErrorCode> {
        if index >= self.len {
            return Err(ErrorCode::IndexOutOfBounds);
        }
        while self.elements.len() <= index {
            self.reach_next(input).ok_or(ErrorCode::ReadError)?;
        }
        Ok(&mut self.elements[index])
    }

    pub(crate) fn get_at_index(
        &mut self,
        index: usize,
        input: Input<'a>,
        bump: &'a Bump,
    ) -> NanBox {
        match self.element(index, input) {
            Ok(element) => input.encode(&mut element.value, bump),
            Err(error) => NanBox::error(error),
        }
    }

    pub(crate) fn get_key_at_index(
        &mut self,
        index: usize,
        input: Input<'a>,
        bump: &'a Bump,
    ) -> NanBox {
        match self.element(index, input) {
            Ok(element) => input.encode(&mut Value::At(element.key_position), bump),
            Err(error) => NanBox::error(error),
        }
    }

    pub(crate) fn get_property(&mut self, key: &[u8], input: Input<'a>, bump: &'a Bump) -> NanBox {
        for element in self.elements.iter_mut() {
            if input
                .str(element.key_position)
                .is_some_and(|name| is_same(name, key))
            {
                return input.encode(&mut element.value, bump);
            }
        }
        while self.elements.len() < self.len {
            match self.reach_next(input) {
                None => return NanBox::error(ErrorCode::ReadError),
                Some(name) if is_same(name, key) => {
                    let index = self.elements.len() - 1;
                    return input.encode(&mut self.elements[index].value, bump);
                }
                Some(_) => {}
            }
        }
        NanBox::null()
    }
}

/// Compares four bytes at a time. `==` would call `memcmp`, which costs more than most keys are
/// long.
#[inline]
fn is_same(a: &[u8], b: &[u8]) -> bool {
    let (a_words, a_rest) = a.as_chunks::<4>();
    let (b_words, b_rest) = b.as_chunks::<4>();
    a.len() == b.len()
        && a_words
            .iter()
            .zip(b_words)
            .all(|(a, b)| u32::from_ne_bytes(*a) == u32::from_ne_bytes(*b))
        && a_rest.iter().zip(b_rest).all(|(a, b)| a == b)
}

/// The text of a string the guest holds, by the address of its marker.
pub(crate) fn str_from_raw<'a>(raw: *const u8) -> Option<&'a [u8]> {
    if raw.is_null() {
        return None;
    }
    // Safety: the guest only holds strings that were within the input when they were returned.
    unsafe {
        let (header, len) = match *raw {
            0xd9 => (2, *raw.add(1) as usize),
            0xda => (3, u16::from_be_bytes(*raw.add(1).cast()) as usize),
            0xdb => (5, u32::from_be_bytes(*raw.add(1).cast()) as usize),
            marker => (1, (marker & 0x1f) as usize),
        };
        Some(std::slice::from_raw_parts(raw.add(header), len))
    }
}
