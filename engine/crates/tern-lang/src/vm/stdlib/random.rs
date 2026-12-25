//! `random`: the generator of CPython (the Mersenne Twister), seeded and turned into numbers and
//! choices the way `random.py` does it, so that a seed gives the same game on both.

use std::any::Any;
use std::hash::{BuildHasher, Hasher};

use crate::ast::BinOp;

use super::super::Vm;
use super::super::args::takes;
use super::super::error::{ExcKind, VmResult, error, overflow, type_error, value_error};
use super::super::native::{ClassSpec, Construct};
use super::super::object::Object;
use super::super::value::{Args, Native, Value};
use super::Attributes;

type R = VmResult<Value>;

const N: usize = 624;
const M: usize = 397;

/// The state of one generator.
#[derive(Clone)]
struct Twister {
    state: [u32; N],
    index: usize,
    /// The second number of the last pair that `gauss` made.
    next_gauss: Option<f64>,
}

impl Twister {
    fn from_key(key: &[u32]) -> Twister {
        let mut mt = Twister {
            state: [0; N],
            index: N,
            next_gauss: None,
        };
        mt.seed(key);
        mt
    }

    /// `init_by_array` of the reference code of the Mersenne Twister.
    fn seed(&mut self, key: &[u32]) {
        let s = &mut self.state;
        s[0] = 19_650_218;
        for i in 1..N {
            s[i] = 1_812_433_253u32
                .wrapping_mul(s[i - 1] ^ (s[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        let (mut i, mut j) = (1, 0);
        for _ in 0..N.max(key.len()) {
            s[i] = (s[i] ^ (s[i - 1] ^ (s[i - 1] >> 30)).wrapping_mul(1_664_525))
                .wrapping_add(key[j])
                .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= N {
                s[0] = s[N - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
        }
        for _ in 0..N - 1 {
            s[i] = (s[i] ^ (s[i - 1] ^ (s[i - 1] >> 30)).wrapping_mul(1_566_083_941))
                .wrapping_sub(i as u32);
            i += 1;
            if i >= N {
                s[0] = s[N - 1];
                i = 1;
            }
        }
        s[0] = 0x8000_0000;
        self.index = N;
        self.next_gauss = None;
    }

    fn next(&mut self) -> u32 {
        let s = &mut self.state;
        if self.index >= N {
            for k in 0..N {
                let y = (s[k] & 0x8000_0000) | (s[(k + 1) % N] & 0x7fff_ffff);
                let odd = if y & 1 == 1 { 0x9908_b0df } else { 0 };
                s[k] = s[(k + M) % N] ^ (y >> 1) ^ odd;
            }
            self.index = 0;
        }
        let mut y = s[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// A float in `[0, 1)` with 53 random bits.
    fn random(&mut self) -> f64 {
        let a = self.next() >> 5;
        let b = self.next() >> 6;
        (f64::from(a) * 67_108_864.0 + f64::from(b)) * (1.0 / 9_007_199_254_740_992.0)
    }

    /// `getrandbits` for up to 64 bits: the low words first.
    fn bits(&mut self, mut k: u32) -> u64 {
        if k == 0 {
            return 0;
        }
        if k <= 32 {
            return u64::from(self.next() >> (32 - k));
        }
        let mut result = 0;
        let mut shift = 0;
        while k > 0 {
            let mut word = self.next();
            if k < 32 {
                word >>= 32 - k;
            }
            result |= u64::from(word) << shift;
            shift += 32;
            k = k.saturating_sub(32);
        }
        result
    }

    /// An integer in `[0, n)`; `n` is not zero.
    fn below(&mut self, n: u64) -> u64 {
        let k = 64 - n.leading_zeros();
        loop {
            let r = self.bits(k);
            if r < n {
                return r;
            }
        }
    }
}

/// SHA-512, which `seed` uses on strings.
fn sha512(data: &[u8]) -> [u8; 64] {
    #[rustfmt::skip]
    const K: [u64; 80] = [
        0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
        0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
        0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
        0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
        0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
        0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
        0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
        0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
        0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
        0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
        0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
        0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
        0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
        0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
        0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
        0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
        0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
        0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
        0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
        0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
    ];
    #[rustfmt::skip]
    let mut h: [u64; 8] = [
        0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
        0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 128 != 112 {
        message.push(0);
    }
    message.extend_from_slice(&(data.len() as u128 * 8).to_be_bytes());
    for block in message.chunks_exact(128) {
        let mut w = [0u64; 80];
        for (word, bytes) in w.iter_mut().zip(block.chunks_exact(8)) {
            *word = u64::from_be_bytes(bytes.try_into().expect("eight bytes"));
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut last] = h;
        for i in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let choose = (e & f) ^ (!e & g);
            let first = last
                .wrapping_add(s1)
                .wrapping_add(choose)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let second = s0.wrapping_add(majority);
            last = g;
            g = f;
            f = e;
            e = d.wrapping_add(first);
            d = c;
            c = b;
            b = a;
            a = first.wrapping_add(second);
        }
        for (total, part) in h.iter_mut().zip([a, b, c, d, e, f, g, last]) {
            *total = total.wrapping_add(part);
        }
    }
    let mut digest = [0; 64];
    for (bytes, word) in digest.chunks_exact_mut(8).zip(h) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
    digest
}

/// The words of an integer, the low one first, without zeros at the top.
fn words(n: u64) -> Vec<u32> {
    let high = (n >> 32) as u32;
    if high == 0 {
        vec![n as u32]
    } else {
        vec![n as u32, high]
    }
}

/// The words of the big number that `seed` makes of a text: its bytes and their digest.
fn text_key(text: &str) -> Vec<u32> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.extend_from_slice(&sha512(text.as_bytes()));
    let mut key: Vec<u32> = bytes
        .rchunks(4)
        .map(|chunk| chunk.iter().fold(0, |word, &b| word << 8 | u32::from(b)))
        .collect();
    while key.len() > 1 && key.last() == Some(&0) {
        key.pop();
    }
    key
}

/// Words from the randomness of the system: the keys of the hashers of the standard library.
fn entropy() -> Vec<u32> {
    (0..8)
        .map(|i| {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u32(i);
            hasher.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos(),
            );
            hasher.finish() as u32
        })
        .collect()
}

impl Vm {
    /// The key that `seed(value)` makes.
    fn seed_key(&mut self, value: Value) -> VmResult<Vec<u32>> {
        let value = self.unwrap_int(value);
        if let Some(text) = self.text(value) {
            self.check_memory(text.len())?;
            return Ok(text_key(&text));
        }
        Ok(match value {
            Value::Undefined | Value::None => entropy(),
            Value::Int(i) => words(i.unsigned_abs()),
            Value::Bool(b) => words(u64::from(b)),
            Value::Float(_) => match self.hash_of(value)? {
                Ok(hash) => words(hash),
                Err(_) => return Err(type_error("unhashable seed")),
            },
            _ => {
                return Err(type_error(
                    "The only supported seed types are:\n\
                     None, int, float, str, bytes, and bytearray.",
                ));
            }
        })
    }
}

/// The method of a class of the program that the draws of its objects go through, as CPython's
/// `Random.__init_subclass__` picks them: a subclass that overrides `random()` or `getrandbits()`
/// changes what all the other methods give.
enum Source {
    /// The generator itself.
    Own,
    Random,
    GetRandBits,
}

impl Vm {
    /// The first of `random` and `getrandbits` that the classes of the program of an object define,
    /// and whether one of them defines `random`.
    fn draws(&mut self, object: Value) -> (Source, bool) {
        let names = ["getrandbits", "random"].map(|name| self.symbols.intern(name));
        let mut source = None;
        let mut random = false;
        for &class in &self.class(self.class_of(object)).mro {
            let data = self.class(class);
            // From here on are the classes of the interpreter.
            if data.builtin {
                break;
            }
            let bits = data.attrs.get(names[0]);
            let number = data.attrs.get(names[1]);
            random |= number.is_some();
            if source.is_none() {
                source = match (bits, number) {
                    (Some(_), _) => Some(Source::GetRandBits),
                    (None, Some(_)) => Some(Source::Random),
                    (None, None) => None,
                };
            }
        }
        (source.unwrap_or(Source::Own), random)
    }
}

/// What `self.random()` of the class of the program gives.
fn called_random(vm: &mut Vm, args: &Args) -> VmResult<f64> {
    let method = vm.get_attribute(args.get(0), "random")?;
    let roots = vm.root_all(&[method]);
    let result = vm.call_value(method, &[]);
    vm.roots.truncate(roots);
    vm.real_arg(result?)
}

/// `self.random()`, the number that `uniform`, `gauss` and `choices` are made of.
fn number(vm: &mut Vm, args: &Args) -> VmResult<f64> {
    match vm.draws(args.get(0)).1 {
        true => called_random(vm, args),
        false => Ok(twister(vm, args)?.random()),
    }
}

/// CPython's `_randbelow`: a number from 0 up to `n`, which is not 0.
fn below(vm: &mut Vm, args: &Args, n: u64) -> VmResult<u64> {
    match vm.draws(args.get(0)).0 {
        Source::Own => Ok(twister(vm, args)?.below(n)),
        Source::GetRandBits => {
            let bits = Value::Int(i64::from(64 - n.leading_zeros()));
            let method = vm.get_attribute(args.get(0), "getrandbits")?;
            let roots = vm.root_all(&[method]);
            let found = loop {
                let result = vm.call_value(method, &[bits])?;
                let drawn = vm.index_arg(result)?;
                if let Ok(drawn) = u64::try_from(drawn)
                    && drawn < n
                {
                    break drawn;
                }
                vm.work(1)?;
            };
            vm.roots.truncate(roots);
            Ok(found)
        }
        Source::Random => {
            const STEPS: u64 = 1 << 53;
            if n >= STEPS {
                return Ok((called_random(vm, args)? * n as f64).floor() as u64);
            }
            let limit = (STEPS - STEPS % n) as f64 / STEPS as f64;
            let mut r = called_random(vm, args)?;
            while r >= limit {
                vm.work(1)?;
                r = called_random(vm, args)?;
            }
            Ok((r * STEPS as f64).floor() as u64 % n)
        }
    }
}

fn twister<'a>(vm: &'a mut Vm, args: &Args) -> VmResult<&'a mut Twister> {
    let value = args.get(0);
    let kind = vm.type_name(value);
    vm.payload_mut::<Twister>(value)
        .ok_or_else(|| type_error(format!("expected a random.Random, not '{kind}'")))
}

/// The arguments after the generator, matched to these parameters.
fn parameters(
    args: &Args,
    name: &str,
    positional: &[&str],
    required: usize,
) -> VmResult<Vec<Value>> {
    args.bind(&format!("Random.{name}"), 1, positional, required, &[])
}

fn seed(vm: &mut Vm, args: Args) -> R {
    let values = args.bind("Random.seed", 1, &["a", "version"], 0, &[])?;
    let key = vm.seed_key(values[0])?;
    twister(vm, &args)?.seed(&key);
    Ok(Value::None)
}

fn init(vm: &mut Vm, args: Args) -> R {
    let values = args.bind("Random.__init__", 1, &["x"], 0, &[])?;
    let key = match values[0] {
        Value::Undefined | Value::None => vm.unseeded_key(),
        value => vm.seed_key(value)?,
    };
    twister(vm, &args)?.seed(&key);
    Ok(Value::None)
}

fn random(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("Random.random")?;
    takes("Random.random", args.positional.len() - 1, 0, 0)?;
    Ok(Value::Float(twister(vm, &args)?.random()))
}

fn getrandbits(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("Random.getrandbits")?;
    takes("Random.getrandbits", args.positional.len() - 1, 1, 1)?;
    let k = vm.index_arg(args.positional[1])?;
    if k < 0 {
        return Err(value_error("Cannot convert negative int"));
    }
    if k > 63 {
        return Err(overflow());
    }
    Ok(Value::Int(twister(vm, &args)?.bits(k as u32) as i64))
}

fn randrange(vm: &mut Vm, args: Args) -> R {
    let values = parameters(&args, "randrange", &["start", "stop", "step"], 1)?;
    let start = vm.index_arg(values[0])?;
    let stop = match values[1] {
        Value::Undefined | Value::None => None,
        value => Some(vm.index_arg(value)?),
    };
    let step = match values[2] {
        Value::Undefined => None,
        value => Some(value),
    };
    let Some(stop) = stop else {
        if step.is_some() {
            return Err(type_error("Missing a non-None stop argument"));
        }
        if start > 0 {
            let r = below(vm, &args, start as u64)?;
            return Ok(Value::Int(r as i64));
        }
        return Err(value_error("empty range for randrange()"));
    };
    let width = i128::from(stop) - i128::from(start);
    let step = match step {
        Some(value) => vm.index_arg(value)?,
        None => 1,
    };
    let count = match step {
        0 => return Err(value_error("zero step for randrange()")),
        1 if width <= 0 => {
            return Err(value_error(format!(
                "empty range in randrange({start}, {stop})"
            )));
        }
        1 => width,
        _ => {
            let step = i128::from(step);
            let rounded = width + step - step.signum();
            // Rounding down, as `//` does.
            let count =
                rounded / step - i128::from(rounded % step != 0 && (rounded < 0) != (step < 0));
            if count <= 0 {
                return Err(value_error(format!(
                    "empty range in randrange({start}, {stop}, {step})"
                )));
            }
            count
        }
    };
    let count = u64::try_from(count).map_err(|_| overflow())?;
    let r = below(vm, &args, count)?;
    let result = i128::from(start) + i128::from(step) * i128::from(r);
    i64::try_from(result)
        .map(Value::Int)
        .map_err(|_| overflow())
}

fn randint(vm: &mut Vm, args: Args) -> R {
    let values = parameters(&args, "randint", &["a", "b"], 2)?;
    let a = vm.index_arg(values[0])?;
    let b = vm.index_arg(values[1])?;
    if b < a {
        return Err(value_error(format!("empty range in randint({a}, {b})")));
    }
    let count = u64::try_from(i128::from(b) - i128::from(a) + 1).map_err(|_| overflow())?;
    let r = below(vm, &args, count)?;
    Ok(Value::Int(a.wrapping_add(r as i64)))
}

fn choice(vm: &mut Vm, args: Args) -> R {
    let values = parameters(&args, "choice", &["seq"], 1)?;
    let length = vm.length_of(values[0])?;
    if length == 0 {
        return Err(error(
            ExcKind::IndexError,
            "Cannot choose from an empty sequence",
        ));
    }
    let at = below(vm, &args, length)?;
    vm.get_item(values[0], Value::Int(at as i64))
}

fn shuffle(vm: &mut Vm, args: Args) -> R {
    let values = parameters(&args, "shuffle", &["x"], 1)?;
    let sequence = values[0];
    let length = vm.length_of(sequence)?;
    for i in (1..length).rev() {
        let j = below(vm, &args, i + 1)?;
        let (i, j) = (Value::Int(i as i64), Value::Int(j as i64));
        let roots = vm.roots.len();
        let first = vm.get_item(sequence, j)?;
        vm.roots.push(first);
        let second = vm.get_item(sequence, i)?;
        vm.roots.push(second);
        // `x[i], x[j] = x[j], x[i]`
        vm.set_item(sequence, i, first)?;
        vm.set_item(sequence, j, second)?;
        vm.roots.truncate(roots);
        vm.work(1)?;
    }
    Ok(Value::None)
}

fn sample(vm: &mut Vm, args: Args) -> R {
    let values = args.bind("Random.sample", 1, &["population", "k"], 2, &["counts"])?;
    let (population, counts) = (values[0], values[2]);
    let is_sequence = vm.text(population).is_some()
        || matches!(
            vm.heap.object(population),
            Some(Object::List(_) | Object::Tuple(_) | Object::Range(_) | Object::Deque(_))
        );
    if !is_sequence {
        return Err(type_error(
            "Population must be a sequence.  For dicts or sets, use sorted(d).",
        ));
    }
    let n = vm.length_of(population)?;
    let k = vm.index_arg(values[1])?;
    if !matches!(counts, Value::Undefined | Value::None) {
        return sample_counts(vm, &args, population, n, k, counts);
    }
    let k = u64::try_from(k)
        .ok()
        .filter(|&k| k <= n)
        .ok_or_else(|| value_error("Sample larger than population or is negative"))?;
    let chosen = positions(vm, &args, n, k)?;
    let roots = vm.roots.len();
    for at in chosen {
        vm.work(1)?;
        let item = vm.get_item(population, Value::Int(at as i64))?;
        vm.roots.push(item);
    }
    let result = vm.roots.split_off(roots);
    Ok(vm.list(result))
}

/// The positions that `sample` takes of `n` items, in order.
fn positions(vm: &mut Vm, args: &Args, n: u64, k: u64) -> VmResult<Vec<u64>> {
    vm.check_memory((k as usize).saturating_mul(32))?;
    // CPython keeps a pool when that takes less room than a set of the chosen ones.
    let mut set_size = 21.0;
    if k > 5 {
        set_size += 4f64.powf(((k * 3) as f64).log(4.0).ceil());
    }
    let mut result = Vec::with_capacity(k as usize);
    if (n as f64) <= set_size {
        let mut pool: Vec<u64> = (0..n).collect();
        for i in 0..k {
            let j = below(vm, args, n - i)? as usize;
            result.push(pool[j]);
            pool[j] = pool[(n - i - 1) as usize];
            vm.work(1)?;
        }
    } else {
        let mut selected = std::collections::HashSet::new();
        for _ in 0..k {
            let mut j = below(vm, args, n)?;
            while !selected.insert(j) {
                j = below(vm, args, n)?;
            }
            result.push(j);
            vm.work(1)?;
        }
    }
    Ok(result)
}

fn sample_counts(vm: &mut Vm, args: &Args, population: Value, n: u64, k: i64, counts: Value) -> R {
    let counts = vm.sequence_items(counts)?;
    let mut cumulative = Vec::with_capacity(counts.len());
    let mut total = 0i64;
    for count in counts {
        let count = match vm.unwrap_int(count) {
            Value::Int(i) => i,
            Value::Bool(b) => i64::from(b),
            _ => return Err(type_error("Counts must be integers")),
        };
        total = total.checked_add(count).ok_or_else(overflow)?;
        cumulative.push(total);
    }
    if cumulative.len() as u64 != n {
        return Err(value_error(
            "The number of counts does not match the population",
        ));
    }
    if total < 0 {
        return Err(value_error("Counts must be non-negative"));
    }
    let k = u64::try_from(k)
        .ok()
        .filter(|&k| k <= total as u64)
        .ok_or_else(|| value_error("Sample larger than population or is negative"))?;
    let chosen = positions(vm, args, total as u64, k)?;
    let roots = vm.roots.len();
    for selected in chosen {
        let at = cumulative.partition_point(|&c| c <= selected as i64);
        let item = vm.get_item(population, Value::Int(at as i64))?;
        vm.roots.push(item);
    }
    let result = vm.roots.split_off(roots);
    Ok(vm.list(result))
}

fn choices(vm: &mut Vm, args: Args) -> R {
    let values = args.bind(
        "Random.choices",
        1,
        &["population", "weights"],
        1,
        &["cum_weights", "k"],
    )?;
    let population = values[0];
    let given = |value: Value| (!matches!(value, Value::Undefined | Value::None)).then_some(value);
    let (weights, cumulative) = (given(values[1]), given(values[2]));
    let n = vm.length_of(population)?;
    let k = match given(values[3]) {
        Some(k) => vm.index_arg(k)?,
        None => 1,
    };
    let k = usize::try_from(k).unwrap_or(0);
    vm.check_memory(k.saturating_mul(32))?;
    let cumulative: Option<Vec<f64>> = match (cumulative, weights) {
        (Some(_), Some(_)) => {
            return Err(type_error(
                "Cannot specify both weights and cumulative weights",
            ));
        }
        (Some(cumulative), None) => {
            let items = vm.sequence_items(cumulative)?;
            let mut totals = Vec::with_capacity(items.len());
            for item in items {
                totals.push(vm.float_arg(item)?);
            }
            Some(totals)
        }
        (None, Some(weights)) => {
            if let Value::Int(k) = weights {
                return Err(type_error(format!(
                    "The number of choices must be a keyword argument: k={k}"
                )));
            }
            let roots = vm.roots.len();
            let items = vm.sequence_items(weights)?;
            vm.roots.extend_from_slice(&items);
            let mut totals = Vec::with_capacity(items.len());
            let mut total = Value::Int(0);
            for (i, &item) in items.iter().enumerate() {
                total = if i == 0 {
                    item
                } else {
                    vm.binary_op(BinOp::Add, total, item, false)?
                };
                vm.roots.push(total);
                totals.push(vm.float_arg(total)?);
            }
            vm.roots.truncate(roots);
            Some(totals)
        }
        (None, None) => None,
    };
    let chosen: Vec<u64> = match cumulative {
        None => {
            let mut chosen = Vec::with_capacity(k);
            for _ in 0..k {
                let r = number(vm, &args)?;
                chosen.push((r * n as f64).floor() as u64);
                vm.work(1)?;
            }
            chosen
        }
        Some(totals) => {
            if totals.len() as u64 != n {
                return Err(value_error(
                    "The number of weights does not match the population",
                ));
            }
            let total = totals.last().copied().unwrap_or(0.0);
            if total <= 0.0 {
                return Err(value_error("Total of weights must be greater than zero"));
            }
            if !total.is_finite() {
                return Err(value_error("Total of weights must be finite"));
            }
            let mut chosen = Vec::with_capacity(k);
            for _ in 0..k {
                let r = number(vm, &args)? * total;
                let at = totals[..totals.len() - 1].partition_point(|&c| c <= r);
                chosen.push(at as u64);
                vm.work(1)?;
            }
            chosen
        }
    };
    let roots = vm.roots.len();
    for at in chosen {
        vm.work(1)?;
        let item = vm.get_item(population, Value::Int(at as i64))?;
        vm.roots.push(item);
    }
    let result = vm.roots.split_off(roots);
    Ok(vm.list(result))
}

fn uniform(vm: &mut Vm, args: Args) -> R {
    let values = parameters(&args, "uniform", &["a", "b"], 2)?;
    let roots = vm.roots.len();
    let (a, b) = (values[0], values[1]);
    // `a + (b - a) * random()`, with the errors of those operators.
    let width = vm.binary_op(BinOp::Sub, b, a, false)?;
    vm.roots.push(width);
    let r = Value::Float(number(vm, &args)?);
    let part = vm.binary_op(BinOp::Mul, width, r, false)?;
    vm.roots.push(part);
    let result = vm.binary_op(BinOp::Add, a, part, false);
    vm.roots.truncate(roots);
    result
}

fn gauss(vm: &mut Vm, args: Args) -> R {
    let values = parameters(&args, "gauss", &["mu", "sigma"], 0)?;
    let mu = match values[0] {
        Value::Undefined => 0.0,
        value => vm.float_arg(value)?,
    };
    let sigma = match values[1] {
        Value::Undefined => 1.0,
        value => vm.float_arg(value)?,
    };
    let z = match twister(vm, &args)?.next_gauss.take() {
        Some(z) => z,
        None => {
            let angle = number(vm, &args)? * std::f64::consts::TAU;
            let radius = (-2.0 * (1.0 - number(vm, &args)?).ln()).sqrt();
            twister(vm, &args)?.next_gauss = Some(angle.sin() * radius);
            angle.cos() * radius
        }
    };
    Ok(Value::Float(mu + z * sigma))
}

fn repr(vm: &mut Vm, args: Args) -> R {
    let object = args.get(0);
    let text = vm.default_repr(object);
    Ok(vm.string(text))
}

fn make(vm: &mut Vm) -> VmResult<Box<dyn Any>> {
    let key = vm.unseeded_key();
    Ok(Box::new(Twister::from_key(&key)))
}

static RANDOM: ClassSpec = ClassSpec {
    subclassable: true,
    construct: Construct::Payload(make),
    methods: &[
        Native {
            name: "__init__",
            func: init,
        },
        Native {
            name: "seed",
            func: seed,
        },
        Native {
            name: "random",
            func: random,
        },
        Native {
            name: "getrandbits",
            func: getrandbits,
        },
        Native {
            name: "randrange",
            func: randrange,
        },
        Native {
            name: "randint",
            func: randint,
        },
        Native {
            name: "choice",
            func: choice,
        },
        Native {
            name: "choices",
            func: choices,
        },
        Native {
            name: "shuffle",
            func: shuffle,
        },
        Native {
            name: "sample",
            func: sample,
        },
        Native {
            name: "uniform",
            func: uniform,
        },
        Native {
            name: "gauss",
            func: gauss,
        },
        Native {
            name: "__repr__",
            func: repr,
        },
    ],
    ..ClassSpec::new("Random")
};

impl Vm {
    /// The key of a generator that nothing seeded: that of the host, else the system's.
    fn unseeded_key(&mut self) -> Vec<u32> {
        match self.random_seed {
            Some(seed) => words(seed),
            None => entropy(),
        }
    }

    /// Makes `random` give the same numbers in every run, unless the script seeds it itself: a
    /// host that records or tests games does.
    pub fn set_random_seed(&mut self, seed: u64) {
        self.random_seed = Some(seed);
    }
}

/// What a generator of `random` will give from now on: see [`Vm::random_state`].
#[derive(Clone)]
pub struct RandomState(Box<Twister>);

impl std::fmt::Debug for RandomState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RandomState")
    }
}

impl Vm {
    pub(in crate::vm) fn generator_state(&self, object: Value) -> Option<RandomState> {
        self.payload::<Twister>(object)
            .map(|twister| RandomState(Box::new(twister.clone())))
    }

    pub(in crate::vm) fn set_generator_state(&mut self, object: Value, state: &RandomState) {
        if let Some(twister) = self.payload_mut::<Twister>(object) {
            *twister = (*state.0).clone();
        }
    }

    /// The state of a `random.Random`, or of an object of a class derived from it, for its copy.
    pub(super) fn copied_generator(&self, object: Value) -> Option<Box<dyn std::any::Any>> {
        self.payload::<Twister>(object)
            .map(|twister| Box::new(twister.clone()) as Box<dyn std::any::Any>)
    }
}

pub(super) fn setup(vm: &mut Vm) -> Attributes {
    let class = vm.make_native_class(&RANDOM, "random", None);
    vec![("Random", Value::Obj(class))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha512_of_the_standard_vectors() {
        let hex = |d: [u8; 64]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert!(hex(sha512(b"abc")).starts_with("ddaf35a193617aba"));
        assert!(hex(sha512(b"")).starts_with("cf83e1357eefb8bd"));
        assert!(hex(sha512(&[b'a'; 200])).len() == 128);
    }

    #[test]
    fn a_seed_gives_the_numbers_of_cpython() {
        // `random.seed(0); random.random()` and `random.seed(42); ...`
        assert_eq!(Twister::from_key(&words(0)).random(), 0.8444218515250481);
        assert_eq!(Twister::from_key(&words(42)).random(), 0.6394267984578837);
    }
}
