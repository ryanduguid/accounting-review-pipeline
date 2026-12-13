# Mutation score (decimal arithmetic)

Measured locally on 2026-12-13 UTC at [610b89445f8cf48cfd863b91357c6c1f36771d76](https://github.com/ryanduguid/accounting-review-pipeline/commit/610b89445f8cf48cfd863b91357c6c1f36771d76) · [packages/review-ready-gate/src/decimal.rs](https://github.com/ryanduguid/accounting-review-pipeline/blob/610b89445f8cf48cfd863b91357c6c1f36771d76/packages/review-ready-gate/src/decimal.rs).

**61.9%** from 194 caught, 114 missed and 5 timed out. Excluded for compilation errors in the mutated source · 26.

Selected tests passed in both the clean run and the baseline · 5.

| Mutation | Outcome |
| --- | --- |
| `src/decimal.rs:20:20: delete -` | CaughtMutant |
| `src/decimal.rs:21:33: replace + with -` | CaughtMutant |
| `src/decimal.rs:21:33: replace + with *` | CaughtMutant |
| `src/decimal.rs:21:26: replace - with +` | CaughtMutant |
| `src/decimal.rs:21:26: replace - with /` | CaughtMutant |
| `src/decimal.rs:22:32: replace + with -` | MissedMutant |
| `src/decimal.rs:22:32: replace + with *` | MissedMutant |
| `src/decimal.rs:22:25: replace - with +` | MissedMutant |
| `src/decimal.rs:22:25: replace - with /` | MissedMutant |
| `src/decimal.rs:26:35: replace - with +` | CaughtMutant |
| `src/decimal.rs:26:35: replace - with /` | CaughtMutant |
| `src/decimal.rs:26:25: delete -` | CaughtMutant |
| `src/decimal.rs:26:47: replace - with +` | MissedMutant |
| `src/decimal.rs:26:47: replace - with /` | MissedMutant |
| `src/decimal.rs:65:5: replace big -> BigUint with Default::default()` | CaughtMutant |
| `src/decimal.rs:69:5: replace ten_pow -> BigUint with Default::default()` | CaughtMutant |
| `src/decimal.rs:73:5: replace finite -> Decimal with Default::default()` | Unviable |
| `src/decimal.rs:89:9: replace Decimal::zero -> Decimal with Default::default()` | Unviable |
| `src/decimal.rs:94:9: replace Decimal::parse -> Result<Decimal, Signal> with Ok(Default::default())` | Unviable |
| `src/decimal.rs:98:19: replace == with != in Decimal::parse` | CaughtMutant |
| `src/decimal.rs:101:23: replace && with \|\| in Decimal::parse` | CaughtMutant |
| `src/decimal.rs:101:19: replace > with == in Decimal::parse` | CaughtMutant |
| `src/decimal.rs:101:19: replace > with < in Decimal::parse` | CaughtMutant |
| `src/decimal.rs:101:19: replace > with >= in Decimal::parse` | MissedMutant |
| `src/decimal.rs:101:29: replace <= with > in Decimal::parse` | CaughtMutant |
| `src/decimal.rs:115:9: replace Decimal::is_finite -> bool with true` | CaughtMutant |
| `src/decimal.rs:115:9: replace Decimal::is_finite -> bool with false` | CaughtMutant |
| `src/decimal.rs:115:19: replace == with != in Decimal::is_finite` | CaughtMutant |
| `src/decimal.rs:119:9: replace Decimal::is_zero -> bool with true` | CaughtMutant |
| `src/decimal.rs:119:9: replace Decimal::is_zero -> bool with false` | CaughtMutant |
| `src/decimal.rs:119:26: replace && with \|\| in Decimal::is_zero` | CaughtMutant |
| `src/decimal.rs:119:41: replace == with != in Decimal::is_zero` | CaughtMutant |
| `src/decimal.rs:123:9: replace Decimal::exponent -> i128 with 0` | MissedMutant |
| `src/decimal.rs:123:9: replace Decimal::exponent -> i128 with 1` | MissedMutant |
| `src/decimal.rs:123:9: replace Decimal::exponent -> i128 with -1` | MissedMutant |
| `src/decimal.rs:127:9: replace Decimal::is_integral -> bool with true` | MissedMutant |
| `src/decimal.rs:127:9: replace Decimal::is_integral -> bool with false` | MissedMutant |
| `src/decimal.rs:129:13: replace \|\| with && in Decimal::is_integral` | MissedMutant |
| `src/decimal.rs:128:13: replace \|\| with && in Decimal::is_integral` | MissedMutant |
| `src/decimal.rs:128:25: replace >= with < in Decimal::is_integral` | MissedMutant |
| `src/decimal.rs:129:84: replace >= with < in Decimal::is_integral` | Unviable |
| `src/decimal.rs:129:60: replace == with != in Decimal::is_integral` | MissedMutant |
| `src/decimal.rs:129:87: delete - in Decimal::is_integral` | MissedMutant |
| `src/decimal.rs:134:9: replace Decimal::format_places -> Option<String> with None` | CaughtMutant |
| `src/decimal.rs:134:9: replace Decimal::format_places -> Option<String> with Some(String::new())` | CaughtMutant |
| `src/decimal.rs:134:9: replace Decimal::format_places -> Option<String> with Some("xyzzy".into())` | CaughtMutant |
| `src/decimal.rs:134:12: delete ! in Decimal::format_places` | CaughtMutant |
| `src/decimal.rs:134:20: replace << with >> in Decimal::format_places` | CaughtMutant |
| `src/decimal.rs:140:30: replace + with - in Decimal::format_places` | MissedMutant |
| `src/decimal.rs:140:30: replace + with * in Decimal::format_places` | MissedMutant |
| `src/decimal.rs:143:34: replace > with == in Decimal::format_places` | CaughtMutant |
| `src/decimal.rs:143:34: replace > with < in Decimal::format_places` | CaughtMutant |
| `src/decimal.rs:143:34: replace > with >= in Decimal::format_places` | MissedMutant |
| `src/decimal.rs:143:30: replace + with - in Decimal::format_places` | MissedMutant |
| `src/decimal.rs:143:30: replace + with * in Decimal::format_places` | MissedMutant |
| `src/decimal.rs:143:21: replace + with - in Decimal::format_places` | MissedMutant |
| `src/decimal.rs:143:21: replace + with * in Decimal::format_places` | MissedMutant |
| `src/decimal.rs:143:38: replace << with >> in Decimal::format_places` | CaughtMutant |
| `src/decimal.rs:146:23: delete - in Decimal::format_places` | CaughtMutant |
| `src/decimal.rs:150:9: replace Decimal::is_signed -> bool with true` | MissedMutant |
| `src/decimal.rs:150:9: replace Decimal::is_signed -> bool with false` | MissedMutant |
| `src/decimal.rs:154:9: replace Decimal::copy_abs -> Decimal with Default::default()` | Unviable |
| `src/decimal.rs:155:13: delete field negative from struct Decimal expression in Decimal::copy_abs` | MissedMutant |
| `src/decimal.rs:161:9: replace Decimal::adjusted -> i128 with 0` | CaughtMutant |
| `src/decimal.rs:161:9: replace Decimal::adjusted -> i128 with 1` | CaughtMutant |
| `src/decimal.rs:161:9: replace Decimal::adjusted -> i128 with -1` | CaughtMutant |
| `src/decimal.rs:161:46: replace - with + in Decimal::adjusted` | CaughtMutant |
| `src/decimal.rs:161:46: replace - with / in Decimal::adjusted` | CaughtMutant |
| `src/decimal.rs:161:18: replace + with - in Decimal::adjusted` | CaughtMutant |
| `src/decimal.rs:161:18: replace + with * in Decimal::adjusted` | CaughtMutant |
| `src/decimal.rs:165:9: replace Decimal::negate -> Decimal with Default::default()` | Unviable |
| `src/decimal.rs:166:13: delete field negative from struct Decimal expression in Decimal::negate` | CaughtMutant |
| `src/decimal.rs:166:23: delete ! in Decimal::negate` | CaughtMutant |
| `src/decimal.rs:172:9: replace Decimal::add -> Outcome with Default::default()` | Unviable |
| `src/decimal.rs:176:9: replace Decimal::sub -> Outcome with Default::default()` | Unviable |
| `src/decimal.rs:180:9: replace Decimal::mul -> Decimal with Default::default()` | Unviable |
| `src/decimal.rs:180:38: replace ^ with \| in Decimal::mul` | MissedMutant |
| `src/decimal.rs:180:38: replace ^ with & in Decimal::mul` | MissedMutant |
| `src/decimal.rs:181:28: replace + with - in Decimal::mul` | MissedMutant |
| `src/decimal.rs:181:28: replace + with * in Decimal::mul` | CaughtMutant |
| `src/decimal.rs:182:27: replace \|\| with && in Decimal::mul` | MissedMutant |
| `src/decimal.rs:185:41: replace * with + in Decimal::mul` | CaughtMutant |
| `src/decimal.rs:185:41: replace * with / in Decimal::mul` | CaughtMutant |
| `src/decimal.rs:195:9: replace Decimal::div -> Decimal with Default::default()` | Unviable |
| `src/decimal.rs:199:38: replace ^ with \| in Decimal::div` | MissedMutant |
| `src/decimal.rs:199:38: replace ^ with & in Decimal::div` | MissedMutant |
| `src/decimal.rs:202:55: replace - with + in Decimal::div` | MissedMutant |
| `src/decimal.rs:202:55: replace - with / in Decimal::div` | CaughtMutant |
| `src/decimal.rs:207:83: replace + with - in Decimal::div` | CaughtMutant |
| `src/decimal.rs:207:83: replace + with * in Decimal::div` | MissedMutant |
| `src/decimal.rs:207:76: replace + with - in Decimal::div` | CaughtMutant |
| `src/decimal.rs:207:76: replace + with * in Decimal::div` | CaughtMutant |
| `src/decimal.rs:207:48: replace - with + in Decimal::div` | MissedMutant |
| `src/decimal.rs:207:48: replace - with / in Decimal::div` | MissedMutant |
| `src/decimal.rs:208:44: replace - with + in Decimal::div` | CaughtMutant |
| `src/decimal.rs:208:44: replace - with / in Decimal::div` | CaughtMutant |
| `src/decimal.rs:208:32: replace - with + in Decimal::div` | CaughtMutant |
| `src/decimal.rs:208:32: replace - with / in Decimal::div` | CaughtMutant |
| `src/decimal.rs:209:47: replace >= with < in Decimal::div` | Timeout |
| `src/decimal.rs:210:32: replace * with + in Decimal::div` | CaughtMutant |
| `src/decimal.rs:210:32: replace * with / in Decimal::div` | CaughtMutant |
| `src/decimal.rs:212:60: replace * with + in Decimal::div` | MissedMutant |
| `src/decimal.rs:212:60: replace * with / in Decimal::div` | MissedMutant |
| `src/decimal.rs:212:71: delete - in Decimal::div` | MissedMutant |
| `src/decimal.rs:214:12: delete ! in Decimal::div` | CaughtMutant |
| `src/decimal.rs:215:24: replace % with / in Decimal::div` | MissedMutant |
| `src/decimal.rs:215:24: replace % with + in Decimal::div` | MissedMutant |
| `src/decimal.rs:216:23: replace += with -= in Decimal::div` | MissedMutant |
| `src/decimal.rs:216:23: replace += with *= in Decimal::div` | MissedMutant |
| `src/decimal.rs:219:34: replace - with + in Decimal::div` | CaughtMutant |
| `src/decimal.rs:219:34: replace - with / in Decimal::div` | CaughtMutant |
| `src/decimal.rs:221:31: replace && with \|\| in Decimal::div` | CaughtMutant |
| `src/decimal.rs:221:23: replace < with == in Decimal::div` | CaughtMutant |
| `src/decimal.rs:221:23: replace < with > in Decimal::div` | CaughtMutant |
| `src/decimal.rs:221:23: replace < with <= in Decimal::div` | CaughtMutant |
| `src/decimal.rs:221:42: replace % with / in Decimal::div` | CaughtMutant |
| `src/decimal.rs:221:42: replace % with + in Decimal::div` | CaughtMutant |
| `src/decimal.rs:222:23: replace /= with %= in Decimal::div` | CaughtMutant |
| `src/decimal.rs:222:23: replace /= with *= in Decimal::div` | CaughtMutant |
| `src/decimal.rs:223:21: replace += with -= in Decimal::div` | CaughtMutant |
| `src/decimal.rs:223:21: replace += with *= in Decimal::div` | CaughtMutant |
| `src/decimal.rs:231:9: replace Decimal::abs -> Decimal with Default::default()` | Unviable |
| `src/decimal.rs:232:13: delete field negative from struct Decimal expression in Decimal::abs` | MissedMutant |
| `src/decimal.rs:240:9: replace Decimal::quantize -> Result<Decimal, Signal> with Ok(Default::default())` | Unviable |
| `src/decimal.rs:240:12: delete ! in Decimal::quantize` | CaughtMutant |
| `src/decimal.rs:246:35: replace \|\| with && in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:246:28: replace > with == in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:246:28: replace > with < in Decimal::quantize` | CaughtMutant |
| `src/decimal.rs:246:28: replace > with >= in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:246:64: replace > with == in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:246:64: replace > with < in Decimal::quantize` | CaughtMutant |
| `src/decimal.rs:246:64: replace > with >= in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:246:60: replace + with - in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:246:60: replace + with * in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:246:54: replace - with + in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:246:54: replace - with / in Decimal::quantize` | CaughtMutant |
| `src/decimal.rs:250:37: replace \|\| with && in Decimal::quantize` | CaughtMutant |
| `src/decimal.rs:250:30: replace > with == in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:250:30: replace > with < in Decimal::quantize` | CaughtMutant |
| `src/decimal.rs:250:30: replace > with >= in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:250:68: replace > with == in Decimal::quantize` | CaughtMutant |
| `src/decimal.rs:250:68: replace > with < in Decimal::quantize` | Unviable |
| `src/decimal.rs:250:68: replace > with >= in Decimal::quantize` | MissedMutant |
| `src/decimal.rs:258:9: replace Decimal::to_sci_string -> String with String::new()` | CaughtMutant |
| `src/decimal.rs:258:9: replace Decimal::to_sci_string -> String with "xyzzy".into()` | CaughtMutant |
| `src/decimal.rs:265:35: replace + with - in Decimal::to_sci_string` | CaughtMutant |
| `src/decimal.rs:265:35: replace + with * in Decimal::to_sci_string` | CaughtMutant |
| `src/decimal.rs:266:41: replace && with \|\| in Decimal::to_sci_string` | CaughtMutant |
| `src/decimal.rs:266:36: replace <= with > in Decimal::to_sci_string` | CaughtMutant |
| `src/decimal.rs:266:55: replace > with == in Decimal::to_sci_string` | CaughtMutant |
| `src/decimal.rs:266:55: replace > with < in Decimal::to_sci_string` | CaughtMutant |
| `src/decimal.rs:266:55: replace > with >= in Decimal::to_sci_string` | MissedMutant |
| `src/decimal.rs:266:57: delete - in Decimal::to_sci_string` | CaughtMutant |
| `src/decimal.rs:272:33: replace == with != in Decimal::to_sci_string` | CaughtMutant |
| `src/decimal.rs:284:9: replace Decimal::to_fixed_string -> Option<String> with None` | CaughtMutant |
| `src/decimal.rs:284:9: replace Decimal::to_fixed_string -> Option<String> with Some(String::new())` | CaughtMutant |
| `src/decimal.rs:284:9: replace Decimal::to_fixed_string -> Option<String> with Some("xyzzy".into())` | CaughtMutant |
| `src/decimal.rs:285:39: replace && with \|\| in Decimal::to_fixed_string` | CaughtMutant |
| `src/decimal.rs:285:51: replace > with == in Decimal::to_fixed_string` | CaughtMutant |
| `src/decimal.rs:285:51: replace > with < in Decimal::to_fixed_string` | CaughtMutant |
| `src/decimal.rs:285:51: replace > with >= in Decimal::to_fixed_string` | MissedMutant |
| `src/decimal.rs:290:34: replace + with - in Decimal::to_fixed_string` | CaughtMutant |
| `src/decimal.rs:290:34: replace + with * in Decimal::to_fixed_string` | CaughtMutant |
| `src/decimal.rs:291:49: replace + with - in Decimal::to_fixed_string` | CaughtMutant |
| `src/decimal.rs:291:49: replace + with * in Decimal::to_fixed_string` | MissedMutant |
| `src/decimal.rs:295:19: replace > with == in Decimal::to_fixed_string` | CaughtMutant |
| `src/decimal.rs:295:19: replace > with < in Decimal::to_fixed_string` | CaughtMutant |
| `src/decimal.rs:295:19: replace > with >= in Decimal::to_fixed_string` | MissedMutant |
| `src/decimal.rs:295:23: replace << with >> in Decimal::to_fixed_string` | CaughtMutant |
| `src/decimal.rs:303:9: replace Decimal::cmp_value -> Ordering with Default::default()` | Unviable |
| `src/decimal.rs:312:13: delete match arm (true, true) in Decimal::cmp_value` | MissedMutant |
| `src/decimal.rs:313:13: delete match arm (true, false) in Decimal::cmp_value` | MissedMutant |
| `src/decimal.rs:314:13: delete match arm (false, true) in Decimal::cmp_value` | MissedMutant |
| `src/decimal.rs:317:26: replace != with == in Decimal::cmp_value` | MissedMutant |
| `src/decimal.rs:327:38: replace + with - in Decimal::cmp_value` | Unviable |
| `src/decimal.rs:327:38: replace + with * in Decimal::cmp_value` | Unviable |
| `src/decimal.rs:327:59: replace - with + in Decimal::cmp_value` | MissedMutant |
| `src/decimal.rs:327:59: replace - with / in Decimal::cmp_value` | MissedMutant |
| `src/decimal.rs:344:9: replace <impl PartialEq for Decimal>::eq -> bool with true` | MissedMutant |
| `src/decimal.rs:344:9: replace <impl PartialEq for Decimal>::eq -> bool with false` | MissedMutant |
| `src/decimal.rs:344:31: replace == with != in <impl PartialEq for Decimal>::eq` | MissedMutant |
| `src/decimal.rs:350:9: replace <impl PartialOrd for Decimal>::partial_cmp -> Option<Ordering> with None` | MissedMutant |
| `src/decimal.rs:350:9: replace <impl PartialOrd for Decimal>::partial_cmp -> Option<Ordering> with Some(Default::default())` | Unviable |
| `src/decimal.rs:356:5: replace place_point -> (String, String) with (String::new(), String::new())` | CaughtMutant |
| `src/decimal.rs:356:5: replace place_point -> (String, String) with (String::new(), "xyzzy".into())` | CaughtMutant |
| `src/decimal.rs:356:5: replace place_point -> (String, String) with ("xyzzy".into(), String::new())` | CaughtMutant |
| `src/decimal.rs:356:5: replace place_point -> (String, String) with ("xyzzy".into(), "xyzzy".into())` | CaughtMutant |
| `src/decimal.rs:359:22: replace && with \|\| in place_point` | CaughtMutant |
| `src/decimal.rs:359:17: replace <= with > in place_point` | CaughtMutant |
| `src/decimal.rs:359:30: replace \|\| with && in place_point` | CaughtMutant |
| `src/decimal.rs:359:42: replace < with == in place_point` | CaughtMutant |
| `src/decimal.rs:359:42: replace < with > in place_point` | CaughtMutant |
| `src/decimal.rs:359:42: replace < with <= in place_point` | MissedMutant |
| `src/decimal.rs:364:24: replace >= with < in place_point` | CaughtMutant |
| `src/decimal.rs:378:5: replace parse_ascii -> Option<Decimal> with None` | CaughtMutant |
| `src/decimal.rs:378:5: replace parse_ascii -> Option<Decimal> with Some(Default::default())` | Unviable |
| `src/decimal.rs:379:9: delete match arm b'-' in parse_ascii` | CaughtMutant |
| `src/decimal.rs:380:9: delete match arm b'+' in parse_ascii` | CaughtMutant |
| `src/decimal.rs:387:49: replace + with - in parse_ascii` | CaughtMutant |
| `src/decimal.rs:387:49: replace + with * in parse_ascii` | CaughtMutant |
| `src/decimal.rs:391:52: replace + with - in parse_ascii` | CaughtMutant |
| `src/decimal.rs:391:52: replace + with * in parse_ascii` | CaughtMutant |
| `src/decimal.rs:395:56: replace \|\| with && in parse_ascii` | CaughtMutant |
| `src/decimal.rs:395:36: replace \|\| with && in parse_ascii` | CaughtMutant |
| `src/decimal.rs:395:31: replace == with != in parse_ascii` | CaughtMutant |
| `src/decimal.rs:395:18: replace + with - in parse_ascii` | CaughtMutant |
| `src/decimal.rs:395:18: replace + with * in parse_ascii` | CaughtMutant |
| `src/decimal.rs:395:39: delete ! in parse_ascii` | CaughtMutant |
| `src/decimal.rs:395:59: delete ! in parse_ascii` | CaughtMutant |
| `src/decimal.rs:401:7: replace - with + in parse_ascii` | CaughtMutant |
| `src/decimal.rs:401:7: replace - with / in parse_ascii` | CaughtMutant |
| `src/decimal.rs:405:12: delete ! in parse_ascii` | CaughtMutant |
| `src/decimal.rs:408:43: replace \|\| with && in parse_ascii` | CaughtMutant |
| `src/decimal.rs:408:32: replace > with == in parse_ascii` | CaughtMutant |
| `src/decimal.rs:408:32: replace > with < in parse_ascii` | CaughtMutant |
| `src/decimal.rs:408:32: replace > with >= in parse_ascii` | CaughtMutant |
| `src/decimal.rs:408:56: replace < with == in parse_ascii` | MissedMutant |
| `src/decimal.rs:408:56: replace < with > in parse_ascii` | CaughtMutant |
| `src/decimal.rs:408:56: replace < with <= in parse_ascii` | MissedMutant |
| `src/decimal.rs:417:5: replace special_value -> Option<Option<Decimal>> with None` | CaughtMutant |
| `src/decimal.rs:417:5: replace special_value -> Option<Option<Decimal>> with Some(None)` | CaughtMutant |
| `src/decimal.rs:417:5: replace special_value -> Option<Option<Decimal>> with Some(Some(Default::default()))` | Unviable |
| `src/decimal.rs:423:23: replace \|\| with && in special_value` | CaughtMutant |
| `src/decimal.rs:423:14: replace == with != in special_value` | CaughtMutant |
| `src/decimal.rs:423:32: replace == with != in special_value` | CaughtMutant |
| `src/decimal.rs:440:5: replace exponent_value -> Option<i128> with None` | CaughtMutant |
| `src/decimal.rs:440:5: replace exponent_value -> Option<i128> with Some(0)` | CaughtMutant |
| `src/decimal.rs:440:5: replace exponent_value -> Option<i128> with Some(1)` | CaughtMutant |
| `src/decimal.rs:440:5: replace exponent_value -> Option<i128> with Some(-1)` | CaughtMutant |
| `src/decimal.rs:441:9: delete match arm b'-' in exponent_value` | CaughtMutant |
| `src/decimal.rs:442:9: delete match arm b'+' in exponent_value` | CaughtMutant |
| `src/decimal.rs:445:26: replace \|\| with && in exponent_value` | MissedMutant |
| `src/decimal.rs:445:29: delete ! in exponent_value` | CaughtMutant |
| `src/decimal.rs:449:38: replace > with == in exponent_value` | MissedMutant |
| `src/decimal.rs:449:38: replace > with < in exponent_value` | CaughtMutant |
| `src/decimal.rs:449:38: replace > with >= in exponent_value` | MissedMutant |
| `src/decimal.rs:450:19: replace / with % in exponent_value` | MissedMutant |
| `src/decimal.rs:450:19: replace / with * in exponent_value` | Unviable |
| `src/decimal.rs:454:24: delete - in exponent_value` | CaughtMutant |
| `src/decimal.rs:458:5: replace all_zeros -> bool with true` | CaughtMutant |
| `src/decimal.rs:458:5: replace all_zeros -> bool with false` | MissedMutant |
| `src/decimal.rs:461:51: replace == with != in all_zeros` | CaughtMutant |
| `src/decimal.rs:465:5: replace exact_half -> bool with true` | MissedMutant |
| `src/decimal.rs:465:5: replace exact_half -> bool with false` | MissedMutant |
| `src/decimal.rs:465:46: replace && with \|\| in exact_half` | MissedMutant |
| `src/decimal.rs:465:31: replace == with != in exact_half` | MissedMutant |
| `src/decimal.rs:465:70: replace + with - in exact_half` | MissedMutant |
| `src/decimal.rs:465:70: replace + with * in exact_half` | MissedMutant |
| `src/decimal.rs:470:5: replace round_change -> i8 with 0` | CaughtMutant |
| `src/decimal.rs:470:5: replace round_change -> i8 with 1` | CaughtMutant |
| `src/decimal.rs:470:5: replace round_change -> i8 with -1` | CaughtMutant |
| `src/decimal.rs:476:13: delete - in round_change` | CaughtMutant |
| `src/decimal.rs:483:17: replace \|\| with && in round_change` | CaughtMutant |
| `src/decimal.rs:482:29: replace == with != in round_change` | CaughtMutant |
| `src/decimal.rs:487:41: replace && with \|\| in round_change` | CaughtMutant |
| `src/decimal.rs:488:17: delete - in round_change` | MissedMutant |
| `src/decimal.rs:497:5: replace rescale -> Decimal with Default::default()` | Unviable |
| `src/decimal.rs:500:18: replace >= with < in rescale` | CaughtMutant |
| `src/decimal.rs:503:43: replace + with - in rescale` | Unviable |
| `src/decimal.rs:503:43: replace + with * in rescale` | Unviable |
| `src/decimal.rs:503:68: replace - with + in rescale` | CaughtMutant |
| `src/decimal.rs:503:68: replace - with / in rescale` | CaughtMutant |
| `src/decimal.rs:507:59: replace - with + in rescale` | CaughtMutant |
| `src/decimal.rs:507:59: replace - with / in rescale` | CaughtMutant |
| `src/decimal.rs:507:47: replace + with - in rescale` | CaughtMutant |
| `src/decimal.rs:507:47: replace + with * in rescale` | CaughtMutant |
| `src/decimal.rs:508:13: replace < with == in rescale` | MissedMutant |
| `src/decimal.rs:508:13: replace < with > in rescale` | CaughtMutant |
| `src/decimal.rs:508:13: replace < with <= in rescale` | MissedMutant |
| `src/decimal.rs:509:57: replace - with + in rescale` | MissedMutant |
| `src/decimal.rs:509:57: replace - with / in rescale` | MissedMutant |
| `src/decimal.rs:518:16: replace == with != in rescale` | CaughtMutant |
| `src/decimal.rs:519:30: replace + with - in rescale` | CaughtMutant |
| `src/decimal.rs:519:30: replace + with * in rescale` | CaughtMutant |
| `src/decimal.rs:526:5: replace fix -> Outcome with Default::default()` | Unviable |
| `src/decimal.rs:533:62: replace - with + in fix` | CaughtMutant |
| `src/decimal.rs:533:62: replace - with / in fix` | CaughtMutant |
| `src/decimal.rs:533:50: replace + with - in fix` | CaughtMutant |
| `src/decimal.rs:533:50: replace + with * in fix` | CaughtMutant |
| `src/decimal.rs:539:18: replace >= with < in fix` | CaughtMutant |
| `src/decimal.rs:546:59: replace - with + in fix` | CaughtMutant |
| `src/decimal.rs:546:59: replace - with / in fix` | CaughtMutant |
| `src/decimal.rs:546:47: replace + with - in fix` | CaughtMutant |
| `src/decimal.rs:546:47: replace + with * in fix` | CaughtMutant |
| `src/decimal.rs:547:13: replace < with == in fix` | CaughtMutant |
| `src/decimal.rs:547:13: replace < with > in fix` | CaughtMutant |
| `src/decimal.rs:547:13: replace < with <= in fix` | MissedMutant |
| `src/decimal.rs:548:61: replace - with + in fix` | MissedMutant |
| `src/decimal.rs:548:61: replace - with / in fix` | MissedMutant |
| `src/decimal.rs:557:16: replace > with == in fix` | CaughtMutant |
| `src/decimal.rs:557:16: replace > with < in fix` | CaughtMutant |
| `src/decimal.rs:557:16: replace > with >= in fix` | MissedMutant |
| `src/decimal.rs:558:30: replace + with - in fix` | CaughtMutant |
| `src/decimal.rs:558:30: replace + with * in fix` | CaughtMutant |
| `src/decimal.rs:559:32: replace > with == in fix` | CaughtMutant |
| `src/decimal.rs:559:32: replace > with < in fix` | Unviable |
| `src/decimal.rs:559:32: replace > with >= in fix` | MissedMutant |
| `src/decimal.rs:561:21: replace += with -= in fix` | CaughtMutant |
| `src/decimal.rs:561:21: replace += with *= in fix` | CaughtMutant |
| `src/decimal.rs:570:26: replace != with == in fix` | CaughtMutant |
| `src/decimal.rs:575:5: replace add -> Outcome with Default::default()` | Unviable |
| `src/decimal.rs:576:20: replace && with \|\| in add` | CaughtMutant |
| `src/decimal.rs:578:31: replace && with \|\| in add` | MissedMutant |
| `src/decimal.rs:583:40: replace - with + in add` | MissedMutant |
| `src/decimal.rs:583:40: replace - with / in add` | MissedMutant |
| `src/decimal.rs:583:33: replace - with + in add` | CaughtMutant |
| `src/decimal.rs:583:33: replace - with / in add` | CaughtMutant |
| `src/decimal.rs:587:40: replace - with + in add` | MissedMutant |
| `src/decimal.rs:587:40: replace - with / in add` | MissedMutant |
| `src/decimal.rs:587:33: replace - with + in add` | CaughtMutant |
| `src/decimal.rs:587:33: replace - with / in add` | CaughtMutant |
| `src/decimal.rs:591:41: replace < with == in add` | MissedMutant |
| `src/decimal.rs:591:41: replace < with > in add` | Timeout |
| `src/decimal.rs:591:41: replace < with <= in add` | MissedMutant |
| `src/decimal.rs:596:25: replace + with - in add` | Timeout |
| `src/decimal.rs:596:25: replace + with * in add` | Timeout |
| `src/decimal.rs:596:28: delete - in add` | MissedMutant |
| `src/decimal.rs:596:72: replace - with + in add` | CaughtMutant |
| `src/decimal.rs:596:72: replace - with / in add` | CaughtMutant |
| `src/decimal.rs:596:65: replace - with + in add` | CaughtMutant |
| `src/decimal.rs:596:65: replace - with / in add` | CaughtMutant |
| `src/decimal.rs:597:51: replace < with == in add` | MissedMutant |
| `src/decimal.rs:597:51: replace < with > in add` | CaughtMutant |
| `src/decimal.rs:597:51: replace < with <= in add` | MissedMutant |
| `src/decimal.rs:597:47: replace - with + in add` | MissedMutant |
| `src/decimal.rs:597:47: replace - with / in add` | MissedMutant |
| `src/decimal.rs:597:35: replace + with - in add` | MissedMutant |
| `src/decimal.rs:597:35: replace + with * in add` | MissedMutant |
| `src/decimal.rs:600:36: replace * with + in add` | CaughtMutant |
| `src/decimal.rs:600:36: replace * with / in add` | CaughtMutant |
| `src/decimal.rs:600:55: replace - with + in add` | Timeout |
| `src/decimal.rs:600:55: replace - with / in add` | CaughtMutant |
| `src/decimal.rs:603:62: replace != with == in add` | MissedMutant |
| `src/decimal.rs:612:34: replace != with == in add` | MissedMutant |
| `src/decimal.rs:613:17: replace - with + in add` | MissedMutant |
| `src/decimal.rs:613:17: replace - with / in add` | CaughtMutant |
| `src/decimal.rs:615:17: replace + with - in add` | MissedMutant |
| `src/decimal.rs:615:17: replace + with * in add` | MissedMutant |
| `src/decimal.rs:625:9: replace <impl std::fmt::Display for Decimal>::fmt -> std::fmt::Result with Ok(Default::default())` | MissedMutant |

Rust mutation score v1 uses 100 × caught / (caught + missed + timed out), rounded down to one decimal place. No viable mutants gives N/A. Only the named production file is in scope. No extra exclusions.

## Reproduce the measurement

Use a disposable checkout of the measured commit on Linux x86-64 with Rust 1.100.1 and cargo-mutants 27.1.0. The run used default features and offline dependencies. The command temporarily changes the selected source file.

~~~sh
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_TERM_COLOR=never RUST_TEST_THREADS=1 CARGO_PROFILE_TEST_OPT_LEVEL=0
cd packages/review-ready-gate
cargo test --locked -p review-ready-gate --lib decimal::tests::
cargo mutants --no-config --no-shuffle --package review-ready-gate --file src/decimal.rs --cargo-arg=--locked --cargo-arg=--lib --cargo-test-arg=decimal::tests:: --in-place --timeout 90
~~~

## Updates

This is the last verified result for the scope above. To refresh it, run the manual mutation workflow on the default branch, check the evidence and submit the report and badge together for review. A failed run leaves the last verified result in place.
