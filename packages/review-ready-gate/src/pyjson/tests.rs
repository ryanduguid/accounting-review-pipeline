// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

#[test]
fn shape_checks_borrow_entries_and_require_the_exact_keys() {
    let record = Json::object([("phase", Json::str("review")), ("count", Json::int(1))]);
    assert!(record.has_exact_keys(&["count", "phase"]));
    assert!(!record.has_exact_keys(&["phase"]));
    assert!(!record.has_exact_keys(&["phase", "missing"]));
    assert!(record.as_array().is_none());

    let array = Json::Array(vec![record]);
    let entries = array.as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].at("phase").is_str("review"));
    assert!(!array.has_exact_keys(&[]));
    assert!(array.keys().is_none());
    assert!(Json::object([]).has_exact_keys(&[]));
}

#[test]
fn nesting_limit_counts_open_containers() {
    let status = crate::cli::command_thread(|| {
        for (open, close) in [("[", "]"), (r#"{"a":"#, "}")] {
            let nested = |depth| format!("{}null{}", open.repeat(depth), close.repeat(depth));
            for depth in [500, MAX_DEPTH] {
                let text = nested(depth);
                let value = loads(&text).unwrap();
                assert_eq!(canonical(&value), text);
                assert!(py_eq(&value, &loads(&text).unwrap(), false));
            }
            assert!(matches!(
                loads(&nested(MAX_DEPTH + 1)),
                Err(LoadError::Crash(_))
            ));
        }
        0
    });
    assert_eq!(status, 0);
}

#[test]
fn malformed_documents_refuse_without_partial_values() {
    for text in [
        "\u{feff}{}",
        "{\"a\":1,}",
        "[1,]",
        "\"\u{1}\"",
        "01",
        "1.",
        "1e+x",
        "[1 2]",
        r#"{"a" 1}"#,
        r#"{"a":1 "b":2}"#,
        r#""\x""#,
        "\"\\u1234",
        "nul",
        "nüll",
        "trUe",
        "fals",
        "Na",
        "Infinit",
        "-Inf",
        "-I0",
        "[truex]",
    ] {
        assert_eq!(loads(text).unwrap_err(), LoadError::Invalid, "{text:?}");
    }
}

#[test]
fn duplicate_keys_are_checked_when_the_object_closes() {
    let nested = loads(r#"{"a":{"b":1,"b":2}, x}"#);
    assert_eq!(
        nested.unwrap_err(),
        LoadError::DuplicateKey(PyStr::from("b"))
    );
    let unfinished = loads(r#"{"a":1,"a":2, x}"#);
    assert_eq!(unfinished.unwrap_err(), LoadError::Invalid);
}

#[test]
fn integer_limit_excludes_the_sign() {
    let digits = "1".repeat(MAX_INT_DIGITS);
    assert!(loads(&format!("-{digits}")).is_ok());
    assert!(matches!(
        loads(&format!("[{digits}1]")),
        Err(LoadError::Crash(_))
    ));
}

#[test]
fn strings_preserve_code_points_and_use_python_escapes() {
    for (input, points, encoded) in [
        (
            r#""é\n😀""#,
            &[0xe9, 10, 0x1f600][..],
            r#""\u00e9\n\ud83d\ude00""#,
        ),
        (r#""\ud800x""#, &[0xd800, 0x78][..], r#""\ud800x""#),
        (r#""\ud83d\ude00""#, &[0x1f600], r#""\ud83d\ude00""#),
        (
            r#""\"\\\/\b\t\n\f\r""#,
            &[34, 92, 47, 8, 9, 10, 12, 13],
            r#""\"\\/\b\t\n\f\r""#,
        ),
    ] {
        let value = loads(input).unwrap();
        assert_eq!(value.as_pystr().unwrap().0, points);
        assert_eq!(canonical(&value), encoded);
    }
}

#[test]
fn unicode_keys_and_invalid_escapes_use_whole_characters() {
    let value = loads(r#"{"金額":-1.25,"é":"✓"}"#).unwrap();
    assert_eq!(
        canonical(&value),
        r#"{"\u00e9":"\u2713","\u91d1\u984d":-1.25}"#
    );
    for text in [r#""\é""#, r#""\u123é""#, r#""\ud800\u中abc""#, "1é", "é"] {
        assert_eq!(loads(text).unwrap_err(), LoadError::Invalid, "{text:?}");
    }
}

#[test]
fn constructed_objects_can_match_a_later_occurrence_of_a_key() {
    let a = Json::object([("x", Json::int(1)), ("x", Json::int(1))]);
    let b = Json::object([("x", Json::int(2)), ("x", Json::int(1))]);
    assert!(py_eq(&a, &b, false));
    assert!(!py_eq(&b, &a, false));
}

#[test]
fn numeric_arrays_round_trip_with_python_float_spelling() {
    let value = loads("[-12.50,0.0,Infinity,-Infinity,null,1e5,1.5E+2]").unwrap();
    let expected = "[-12.5,0.0,Infinity,-Infinity,null,100000.0,150.0]";
    assert_eq!(canonical(&value), expected);
    assert!(py_eq(&value, &loads(expected).unwrap(), false));
}

#[test]
fn layouts_preserve_array_order_and_sort_only_when_requested() {
    let value = loads(r#"{"z":[2,1],"a":{"y":true,"b":null}}"#).unwrap();
    assert_eq!(
        dumps(&value, false),
        r#"{"z": [2, 1], "a": {"y": true, "b": null}}"#
    );
    assert_eq!(
        dumps(&value, true),
        r#"{"a": {"b": null, "y": true}, "z": [2, 1]}"#
    );
    let sorted = r#"{"a":{"b":null,"y":true},"z":[2,1]}"#;
    assert_eq!(canonical(&value), sorted);
    assert_eq!(canonical(&loads(sorted).unwrap()), sorted);
}

#[test]
fn dumps_follows_cpython() {
    let value =
        loads("{\"b\":[1,2.5,\"\\u00e9\\ud800\\ud83d\\ude00\\u007f\"],\"a\":{},\"c\":[]}").unwrap();
    assert_eq!(
        canonical(&value),
        "{\"a\":{},\"b\":[1,2.5,\"\\u00e9\\ud800\\ud83d\\ude00\\u007f\"],\"c\":[]}"
    );
    assert_eq!(
        pretty(&value),
        "{\n  \"a\": {},\n  \"b\": [\n    1,\n    2.5,\n    \"\\u00e9\\ud800\\ud83d\\ude00\\u007f\"\n  ],\n  \"c\": []\n}"
    );
}

#[test]
fn equally_short_float_spellings_use_the_even_upper_candidate() {
    let value = 1.0 + 3.0 * 2f64.powi(-17);
    let lower = "10000228881835937";
    assert_eq!(format!("{lower}e-16").parse::<f64>().unwrap(), value);
    assert_eq!(
        shortest_half_even(value, lower.to_owned(), -16),
        "10000228881835938"
    );
    assert_eq!(float_repr(value), "1.0000228881835938");
}

#[test]
fn float_repr_matches_cpython_corpus() {
    // CPython 3.15 repr, indexed by the exact bits of each double.
    for row in include_str!("../../tests/data/float_repr.txt").lines() {
        let (bits, expected) = row.split_once(' ').unwrap();
        let value = f64::from_bits(u64::from_str_radix(bits, 16).unwrap());
        assert_eq!(float_repr(value), expected, "bits {bits}");
    }
}

#[test]
#[should_panic(expected = "key absent checked present")]
fn at_panics_for_an_absent_key() {
    Json::object([("present", Json::Null)]).at("absent");
}

#[test]
fn equality_follows_python_in_both_orders() {
    for (left, right, equal) in [
        ("NaN", "NaN", false),
        ("[NaN]", "[NaN]", true),
        (r#"{"a": NaN}"#, r#"{"a": NaN}"#, true),
        ("[1, true]", "[1.0, 1]", true),
        (r#"{"a":1,"b":2}"#, r#"{"b":2,"a":1}"#, true),
        (r#"{"a":1,"b":2}"#, r#"{"b":1,"a":2}"#, false),
        (r#"{"a":1}"#, r#"{"b":1}"#, false),
        (r#"{"a":1}"#, "{}", false),
        ("true", "true", true),
        ("false", "true", false),
        ("true", "1.0", true),
        ("false", "-0.0", true),
        ("true", "1.5", false),
        ("false", "0", true),
        ("true", "257", false),
        ("false", "-1", false),
        ("1", "1.5", false),
        ("0", "Infinity", false),
        ("9007199254740992", "9007199254740992.0", true),
        ("9007199254740993", "9007199254740992.0", false),
        ("1", r#""1""#, false),
    ] {
        let a = loads(left).unwrap();
        let b = loads(right).unwrap();
        assert_eq!(py_eq(&a, &b, false), equal, "{left} == {right}");
        assert_eq!(py_eq(&b, &a, false), equal, "{right} == {left}");
    }
}
