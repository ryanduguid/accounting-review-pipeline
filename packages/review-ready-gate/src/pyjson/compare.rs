// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::HashMap;

use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive};

use super::{Json, PyStr};

/// Python `==` between two parsed values. `nested` applies the identity
/// shortcut that container comparison uses: every NaN json.loads produces is
/// the same float object, so `[NaN] == [NaN]` while `NaN != NaN`.
pub fn py_eq(a: &Json, b: &Json, nested: bool) -> bool {
    use Json::*;
    match (a, b) {
        (Null, Null) => true,
        (Str(x), Str(y)) => x == y,
        (Array(x), Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q, true))
        }
        (Object(x), Object(y)) => objects_equal(x, y),
        _ => numbers_equal(a, b, nested),
    }
}

fn objects_equal(left: &[(PyStr, Json)], right: &[(PyStr, Json)]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    // Only index the keys if the two objects differ in field order.
    let mut positions = None;
    for (i, (key, value)) in left.iter().enumerate() {
        let j = if right[i].0 == *key {
            i
        } else {
            let index = positions.get_or_insert_with(|| {
                right
                    .iter()
                    .enumerate()
                    .map(|(j, (k, _))| (k, j))
                    .collect::<HashMap<_, _>>()
            });
            let Some(&j) = index.get(key) else {
                return false;
            };
            j
        };
        if py_eq(value, &right[j].1, true) {
            continue;
        }
        // The loader rejects duplicate keys, but callers can construct them.
        if !right
            .iter()
            .enumerate()
            .any(|(k, (other, item))| k != j && key == other && py_eq(value, item, true))
        {
            return false;
        }
    }
    true
}

fn numbers_equal(a: &Json, b: &Json, nested: bool) -> bool {
    use Json::*;
    match (a, b) {
        (Int(x), Int(y)) => x == y,
        (Bool(x), Bool(y)) => x == y,
        (Float(x), Float(y)) => x == y || (nested && x.is_nan() && y.is_nan()),
        (Bool(b), Int(i)) | (Int(i), Bool(b)) => i.to_u8() == Some(u8::from(*b)),
        (Bool(b), Float(f)) | (Float(f), Bool(b)) => *f == f64::from(u8::from(*b)),
        (Int(i), Float(f)) | (Float(f), Int(i)) => {
            f.fract() == 0.0 && BigInt::from_f64(*f).as_ref() == Some(i)
        }
        _ => false,
    }
}
