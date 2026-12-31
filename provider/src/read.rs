use crate::{decorate_for_target, Context};
use shopify_function_wasm_api_core::{
    read::{ErrorCode, NanBox, Val, ValueRef as NanBoxValueRef},
    InternedStringId,
};

mod input;

use input::{Input, Node};

decorate_for_target! {
    fn shopify_function_input_get() -> Val {
        Context::with(|context| {
            Input::new(&context.input_bytes)
                .root(&context.bump_allocator)
                .to_bits()
        })
    }
}

decorate_for_target! {
    fn shopify_function_input_get_obj_prop(
        scope: Val,
        ptr: usize,
        len: usize,
    ) -> Val {
        Context::with(|context| {
            match NanBox::from_bits(scope).try_decode() {
                Ok(NanBoxValueRef::Object { ptr: obj_ptr, .. }) => {
                    let query = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
                    let value = match Node::mut_from_raw(obj_ptr as _) {
                        Ok(value) => value,
                        Err(e) => return NanBox::error(e).to_bits(),
                    };
                    value
                        .get_property(
                            query,
                            Input::new(&context.input_bytes),
                            &context.bump_allocator,
                        )
                        .to_bits()
                }
                Ok(_) => NanBox::error(ErrorCode::NotAnObject).to_bits(),
                Err(_) => NanBox::error(ErrorCode::DecodeError).to_bits(),
            }
        })
    }
}

decorate_for_target! {
    fn shopify_function_input_get_interned_obj_prop(
        scope: Val,
        interned_string_id: InternedStringId,
    ) -> Val {
        Context::with(|context| {
            match NanBox::from_bits(scope).try_decode() {
                Ok(NanBoxValueRef::Object { ptr: obj_ptr, .. }) => {
                    let query = context.string_interner.get(interned_string_id);
                    let value = match Node::mut_from_raw(obj_ptr as _) {
                        Ok(value) => value,
                        Err(e) => return NanBox::error(e).to_bits(),
                    };
                    value
                        .get_property(
                            query,
                            Input::new(&context.input_bytes),
                            &context.bump_allocator,
                        )
                        .to_bits()
                }
                Ok(_) => NanBox::error(ErrorCode::NotAnObject).to_bits(),
                Err(_) => NanBox::error(ErrorCode::DecodeError).to_bits(),
            }
        })
    }
}

decorate_for_target! {
    fn shopify_function_input_get_at_index(
        scope: Val,
        index: usize,
    ) -> Val {
        Context::with(|context| {
            match NanBox::from_bits(scope).try_decode() {
                Ok(NanBoxValueRef::Array { ptr, .. } | NanBoxValueRef::Object { ptr, .. }) => {
                    let value = match Node::mut_from_raw(ptr as _) {
                        Ok(value) => value,
                        Err(e) => return NanBox::error(e).to_bits(),
                    };
                    value
                        .get_at_index(
                            index,
                            Input::new(&context.input_bytes),
                            &context.bump_allocator,
                        )
                        .to_bits()
                }
                Ok(_) => NanBox::error(ErrorCode::NotIndexable).to_bits(),
                Err(_) => NanBox::error(ErrorCode::ReadError).to_bits(),
            }
        })
    }
}

decorate_for_target! {
    fn shopify_function_input_get_obj_key_at_index(
        scope: Val,
        index: usize,
    ) -> Val {
        Context::with(|context| {
            match NanBox::from_bits(scope).try_decode() {
                Ok(NanBoxValueRef::Object { ptr, .. }) => {
                    let value = match Node::mut_from_raw(ptr as _) {
                        Ok(value) => value,
                        Err(e) => return NanBox::error(e).to_bits(),
                    };
                    value
                        .get_key_at_index(
                            index,
                            Input::new(&context.input_bytes),
                            &context.bump_allocator,
                        )
                        .to_bits()
                }
                Ok(_) => NanBox::error(ErrorCode::NotAnObject).to_bits(),
                Err(_) => NanBox::error(ErrorCode::ReadError).to_bits(),
            }
        })
    }
}

decorate_for_target! {
    fn shopify_function_input_get_val_len(scope: Val) -> usize {
        let v = NanBox::from_bits(scope);
        match v.try_decode() {
            Ok(NanBoxValueRef::String { ptr, .. }) => {
                input::str_from_raw(ptr as _).map_or(usize::MAX, <[u8]>::len)
            }
            Ok(NanBoxValueRef::Array { ptr, .. } | NanBoxValueRef::Object { ptr, .. }) => {
                Node::mut_from_raw(ptr as _).map_or(usize::MAX, |node| node.len())
            }
            _ => usize::MAX,
        }
    }
}

decorate_for_target! {
    fn shopify_function_input_get_utf8_str_addr(
        ptr: usize,
    ) -> usize {
        input::str_from_raw(ptr as _).map_or(0, |str| str.as_ptr() as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{initialize_from_msgpack_bytes, shopify_function_intern_utf8_str};
    use serde_json::json;

    /// Starts with an input, and returns its root.
    fn root(bytes: &[u8]) -> Val {
        initialize_from_msgpack_bytes(bytes.to_vec());
        shopify_function_input_get()
    }

    fn json_root(input: serde_json::Value) -> Val {
        root(&rmp_serde::to_vec(&input).unwrap())
    }

    fn property(scope: Val, key: &str) -> Val {
        shopify_function_input_get_obj_prop(scope, key.as_ptr() as usize, key.len())
    }

    fn intern(key: &str) -> InternedStringId {
        let id_and_ptr = shopify_function_intern_utf8_str(key.len());
        unsafe { std::ptr::copy(key.as_ptr(), id_and_ptr as usize as *mut u8, key.len()) };
        (id_and_ptr >> usize::BITS) as InternedStringId
    }

    fn at(scope: Val, index: usize) -> Val {
        shopify_function_input_get_at_index(scope, index)
    }

    fn key_at(scope: Val, index: usize) -> Val {
        shopify_function_input_get_obj_key_at_index(scope, index)
    }

    fn decode(value: Val) -> NanBoxValueRef {
        NanBox::from_bits(value).try_decode().unwrap()
    }

    #[track_caller]
    fn assert_number(value: Val, expected: f64) {
        assert_eq!(decode(value), NanBoxValueRef::Number(expected));
    }

    #[track_caller]
    fn assert_error(value: Val, expected: ErrorCode) {
        assert_eq!(decode(value), NanBoxValueRef::Error(expected));
    }

    #[track_caller]
    fn assert_text(value: Val, expected: &str) {
        let NanBoxValueRef::String { ptr, len } = decode(value) else {
            panic!("expected a string, got {:?}", decode(value));
        };
        assert_eq!(len, expected.len().min(NanBox::MAX_VALUE_LENGTH));
        assert_eq!(shopify_function_input_get_val_len(value), expected.len());
        let address = shopify_function_input_get_utf8_str_addr(ptr);
        let text = unsafe { std::slice::from_raw_parts(address as *const u8, expected.len()) };
        assert_eq!(text, expected.as_bytes());
    }

    #[test]
    fn test_null_and_bools() {
        assert_eq!(decode(root(&[0xc0])), NanBoxValueRef::Null);
        assert_eq!(decode(root(&[0xc2])), NanBoxValueRef::Bool(false));
        assert_eq!(decode(root(&[0xc3])), NanBoxValueRef::Bool(true));
    }

    #[test]
    fn test_numbers() {
        fn check<const N: usize>(marker: u8, cases: &[([u8; N], f64)]) {
            for (bytes, expected) in cases {
                assert_number(root(&[&[marker][..], bytes].concat()), *expected);
            }
        }
        macro_rules! limits {
            ($type:ty) => {
                &[<$type>::MIN, 0 as $type, 1 as $type, <$type>::MAX]
                    .map(|n| (n.to_be_bytes(), n as f64))
            };
        }
        for n in [0, 1, 127] {
            assert_number(root(&[n]), n as f64);
        }
        for n in [-32i8, -1] {
            assert_number(root(&[n as u8]), n as f64);
        }
        check(0xcc, limits!(u8));
        check(0xcd, limits!(u16));
        check(0xce, limits!(u32));
        check(0xcf, limits!(u64));
        check(0xd0, limits!(i8));
        check(0xd1, limits!(i16));
        check(0xd2, limits!(i32));
        check(0xd3, limits!(i64));
        check(0xca, limits!(f32));
        check(0xcb, limits!(f64));
    }

    #[test]
    fn test_strings_of_every_marker() {
        let lens = [0, 1, 31, 32, 255, 256, 16_383, 16_384, 65_535, 65_536];
        for len in lens {
            let text = "a".repeat(len);
            let list = json_root(json!([text, 1]));
            assert_text(at(list, 0), &text);
            assert_number(at(list, 1), 1.0);
        }
    }

    #[test]
    fn test_arrays_of_every_marker() {
        for len in [0, 1, 15, 16, 65_535, 65_536] {
            let list = json_root(json!((0..len).collect::<Vec<_>>()));
            assert!(matches!(decode(list), NanBoxValueRef::Array { .. }));
            assert_eq!(shopify_function_input_get_val_len(list), len);
            for index in [0, len / 2, len.saturating_sub(1)] {
                if index < len {
                    assert_number(at(list, index), index as f64);
                }
            }
            assert_error(at(list, len), ErrorCode::IndexOutOfBounds);
        }
    }

    #[test]
    fn test_objects_of_every_marker() {
        for len in [0, 1, 15, 16, 65_535, 65_536] {
            let entries = (0..len).map(|n| (format!("k{n:05}"), json!(n)));
            let object = json_root(serde_json::Value::Object(entries.collect()));
            assert!(matches!(decode(object), NanBoxValueRef::Object { .. }));
            assert_eq!(shopify_function_input_get_val_len(object), len);
            for index in [0, len / 2, len.saturating_sub(1)] {
                if index < len {
                    let key = format!("k{index:05}");
                    assert_number(property(object, &key), index as f64);
                    assert_number(at(object, index), index as f64);
                    assert_text(key_at(object, index), &key);
                }
            }
            assert_error(at(object, len), ErrorCode::IndexOutOfBounds);
            assert_error(key_at(object, len), ErrorCode::IndexOutOfBounds);
        }
    }

    #[test]
    fn test_markers_longer_than_needed() {
        // {"a": "b", "c": [1]}, with a 32-bit length everywhere.
        let bytes = [
            &[0xdf, 0, 0, 0, 2][..],
            &[0xdb, 0, 0, 0, 1, b'a', 0xdb, 0, 0, 0, 1, b'b'],
            &[0xdb, 0, 0, 0, 1, b'c', 0xdd, 0, 0, 0, 1, 1],
        ]
        .concat();
        let object = root(&bytes);
        assert_number(at(property(object, "c"), 0), 1.0);
        assert_text(property(object, "a"), "b");
    }

    #[test]
    fn test_property_by_text_and_by_interned_string() {
        let keys = [
            "",
            "i",
            "id",
            "tag",
            "cost",
            "lines",
            "quantity",
            "merchandise",
        ];
        let entries = keys.iter().enumerate();
        let object = json_root(serde_json::Value::Object(
            entries
                .map(|(n, key)| (key.to_string(), json!(n)))
                .collect(),
        ));
        for (n, key) in keys.iter().enumerate().rev() {
            assert_number(property(object, key), n as f64);
            let interned = shopify_function_input_get_interned_obj_prop(object, intern(key));
            assert_number(interned, n as f64);
        }
        for key in [
            "x",
            "limes",
            "quantitz",
            "Quantity",
            "quantity2",
            "merchandize",
        ] {
            assert_eq!(decode(property(object, key)), NanBoxValueRef::Null, "{key}");
            let interned = shopify_function_input_get_interned_obj_prop(object, intern(key));
            assert_eq!(decode(interned), NanBoxValueRef::Null, "{key}");
        }
    }

    #[test]
    fn test_first_of_two_equal_keys() {
        // {"a": 1, "a": 2}
        let object = root(&[0x82, 0xa1, b'a', 1, 0xa1, b'a', 2]);
        assert_number(property(object, "a"), 1.0);
        assert_number(at(object, 1), 2.0);
        assert_number(property(object, "a"), 1.0);
    }

    #[test]
    fn test_reading_on_after_a_value_that_was_partly_read() {
        let input = json_root(json!({
            "a": { "deep": [[1, 2], { "x": [3, 4, 5] }, 6], "after": 7 },
            "b": 8,
        }));
        let a = property(input, "a");
        let deep = property(a, "deep");
        assert_number(at(at(deep, 0), 0), 1.0);
        assert_number(at(property(at(deep, 1), "x"), 1), 4.0);
        assert_number(property(input, "b"), 8.0);
        // What was returned earlier can still be read, and is the same value.
        assert_number(at(deep, 2), 6.0);
        assert_number(property(a, "after"), 7.0);
        assert_eq!(property(input, "a"), a);
        assert_eq!(at(a, 1), deep);
    }

    #[test]
    fn test_values_of_the_wrong_kind() {
        let input = json_root(json!([[1], "text", 1, null, true]));
        assert_error(property(at(input, 0), "a"), ErrorCode::NotAnObject);
        assert_error(key_at(at(input, 0), 0), ErrorCode::NotAnObject);
        for index in 1..5 {
            let value = at(input, index);
            assert_error(at(value, 0), ErrorCode::NotIndexable);
            assert_error(property(value, "a"), ErrorCode::NotAnObject);
            assert_error(key_at(value, 0), ErrorCode::NotAnObject);
        }
        assert_eq!(shopify_function_input_get_val_len(at(input, 2)), usize::MAX);
    }

    #[test]
    fn test_input_that_ends_early() {
        let whole = rmp_serde::to_vec(&json!({ "a": ["text", 1000], "b": 2 })).unwrap();
        for end in 0..whole.len() {
            let value = root(&whole[..end]);
            match decode(value) {
                NanBoxValueRef::Object { .. } => {
                    assert_error(property(value, "b"), ErrorCode::ReadError)
                }
                _ => assert_error(value, ErrorCode::ReadError),
            }
        }
    }

    #[test]
    fn test_lengths_beyond_the_input() {
        let max = [0xff; 4];
        for marker in [0xdb, 0xdd, 0xdf] {
            assert_error(root(&[&[marker][..], &max].concat()), ErrorCode::ReadError);
            // The same as the first of two elements, which has to be stepped over.
            let list = root(&[&[0x92, marker][..], &max, &[0x8f, 1, 2]].concat());
            assert_error(at(list, 1), ErrorCode::ReadError);
        }
        // A key.
        let object = root(&[&[0x81, 0xdb][..], &max, &[1]].concat());
        assert_error(at(object, 0), ErrorCode::ReadError);
        assert_error(property(object, "a"), ErrorCode::ReadError);
    }

    #[test]
    fn test_markers_that_are_not_used() {
        for marker in [0xc1, 0xc4, 0xc7, 0xd4, 0xd8] {
            let list = root(&[0x92, marker, 1]);
            assert_error(at(list, 0), ErrorCode::ReadError);
            assert_error(at(list, 1), ErrorCode::ReadError);
        }
        // A key that isn't a string.
        assert_error(at(root(&[0x81, 1, 2]), 0), ErrorCode::ReadError);
    }
}
