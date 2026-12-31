//! A minisign key made by the test, and real signatures with it. minisign-verify can't sign, and no crate that can is on
//! our list, so this is Ed25519 (RFC 8032) and BLAKE2b (RFC 7693) written out. **For tests only**: it is slow and takes no
//! care to hide the secret. If it were wrong, minisign-verify would refuse its signatures and the tests would fail.

use sha2::{Digest, Sha512};

/// 256 bits, lowest first.
type Big = [u64; 4];

const ZERO: Big = [0; 4];
const ONE: Big = [1, 0, 0, 0];
/// 2^255 - 19, the numbers the curve's points are made of.
const P: Big = [0xffff_ffff_ffff_ffed, u64::MAX, u64::MAX, 0x7fff_ffff_ffff_ffff];
/// How many steps bring the base point back to where it started.
const L: Big = [0x5812_631a_5cf5_d3ed, 0x14de_f9de_a2f7_9cd6, 0, 0x1000_0000_0000_0000];
const BASE_X: Big = [0xc956_2d60_8f25_d51a, 0x692c_c760_9525_a7b2, 0xc0a4_e231_fdd6_dc5c, 0x2169_36d3_cd6e_53fe];
const BASE_Y: Big = [0x6666_6666_6666_6658, 0x6666_6666_6666_6666, 0x6666_6666_6666_6666, 0x6666_6666_6666_6666];

fn add(a: Big, b: Big) -> (Big, bool) {
    let mut carry = false;
    let mut out = ZERO;
    for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
        let (first, one) = a.overflowing_add(b);
        let (second, two) = first.overflowing_add(u64::from(carry));
        (*out, carry) = (second, one || two);
    }
    (out, carry)
}

fn sub(a: Big, b: Big) -> (Big, bool) {
    let mut borrow = false;
    let mut out = ZERO;
    for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
        let (first, one) = a.overflowing_sub(b);
        let (second, two) = first.overflowing_sub(u64::from(borrow));
        (*out, borrow) = (second, one || two);
    }
    (out, borrow)
}

fn mul(a: Big, b: Big) -> [u64; 8] {
    let mut out = [0u64; 8];
    for (i, a) in a.into_iter().enumerate() {
        let mut carry = 0u128;
        for (j, b) in b.into_iter().enumerate() {
            let t = u128::from(a) * u128::from(b) + u128::from(out[i + j]) + carry;
            out[i + j] = t as u64;
            carry = t >> 64;
        }
        out[i + 4] = carry as u64;
    }
    out
}

// Field numbers stay below 2^256, which is 38 more than twice P.

fn plus(a: Big, b: Big) -> Big {
    let (mut sum, carry) = add(a, b);
    if carry {
        let (again, carry) = add(sum, [38, 0, 0, 0]);
        sum = if carry { add(again, [38, 0, 0, 0]).0 } else { again };
    }
    sum
}

fn minus(a: Big, b: Big) -> Big {
    let (mut rest, borrow) = sub(a, b);
    if borrow {
        let (again, borrow) = sub(rest, [38, 0, 0, 0]);
        rest = if borrow { sub(again, [38, 0, 0, 0]).0 } else { again };
    }
    rest
}

fn times(a: Big, b: Big) -> Big {
    let wide = mul(a, b);
    let mut low = ZERO;
    let mut carry = 0u128;
    for (i, low) in low.iter_mut().enumerate() {
        let t = u128::from(wide[i]) + 38 * u128::from(wide[i + 4]) + carry;
        *low = t as u64;
        carry = t >> 64;
    }
    let (sum, over) = add(low, [38 * carry as u64, 0, 0, 0]);
    if over { add(sum, [38, 0, 0, 0]).0 } else { sum }
}

fn bit(number: &[u64], at: usize) -> u64 {
    (number[at / 64] >> (at % 64)) & 1
}

/// 1 / a, as a^(P-2).
fn inverse(a: Big) -> Big {
    let power = sub(P, [2, 0, 0, 0]).0;
    (0..256).rev().fold(ONE, |out, at| {
        let square = times(out, out);
        if bit(&power, at) == 1 { times(square, a) } else { square }
    })
}

fn modulo_l(number: &[u64]) -> Big {
    (0..number.len() * 64).rev().fold(ZERO, |rest, at| {
        let mut next = add(rest, rest).0;
        next[0] |= bit(number, at);
        let (less, borrow) = sub(next, L);
        if borrow { next } else { less }
    })
}

fn words<const N: usize>(bytes: &[u8]) -> [u64; N] {
    let mut out = [0u64; N];
    for (at, byte) in bytes.iter().enumerate() {
        out[at / 8] |= u64::from(*byte) << (8 * (at % 8));
    }
    out
}

fn bytes(number: Big) -> [u8; 32] {
    let mut out = [0; 32];
    for (part, word) in out.chunks_mut(8).zip(number) {
        part.copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// A point as x = X/Z, y = Y/Z, with T = xy.
#[derive(Clone, Copy)]
struct Point {
    x: Big,
    y: Big,
    z: Big,
    t: Big,
}

/// One formula for adding any two points, also a point to itself.
fn join(p: Point, q: Point, twice_d: Big) -> Point {
    let a = times(minus(p.y, p.x), minus(q.y, q.x));
    let b = times(plus(p.y, p.x), plus(q.y, q.x));
    let c = times(times(p.t, twice_d), q.t);
    let d = times(plus(p.z, p.z), q.z);
    let (e, f, g, h) = (minus(b, a), minus(d, c), plus(d, c), plus(b, a));
    Point { x: times(e, f), y: times(g, h), z: times(f, g), t: times(e, h) }
}

/// The base point taken `count` times, packed into 32 bytes.
fn base_times(count: Big) -> [u8; 32] {
    let d = times(minus(ZERO, [121_665, 0, 0, 0]), inverse([121_666, 0, 0, 0]));
    let twice_d = plus(d, d);
    let base = Point { x: BASE_X, y: BASE_Y, z: ONE, t: times(BASE_X, BASE_Y) };
    let start = Point { x: ZERO, y: ONE, z: ONE, t: ZERO };
    let end = (0..256).rev().fold(start, |sum, at| {
        let double = join(sum, sum, twice_d);
        if bit(&count, at) == 1 { join(double, base, twice_d) } else { double }
    });
    let over_z = inverse(end.z);
    let whole = |mut n: Big| {
        while let (less, false) = sub(n, P) {
            n = less;
        }
        n
    };
    let x = whole(times(end.x, over_z));
    let mut out = bytes(whole(times(end.y, over_z)));
    out[31] |= ((x[0] & 1) as u8) << 7;
    out
}

fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    let mut hash = Sha512::new();
    for part in parts {
        hash.update(part);
    }
    hash.finalize().into()
}

fn blake2b(data: &[u8]) -> [u8; 64] {
    const IV: [u64; 8] = [
        0x6a09_e667_f3bc_c908,
        0xbb67_ae85_84ca_a73b,
        0x3c6e_f372_fe94_f82b,
        0xa54f_f53a_5f1d_36f1,
        0x510e_527f_ade6_82d1,
        0x9b05_688c_2b3e_6c1f,
        0x1f83_d9ab_fb41_bd6b,
        0x5be0_cd19_137e_2179,
    ];
    const ORDER: [[usize; 16]; 10] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
        [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
        [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
        [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
        [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
        [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
        [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
        [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
        [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    ];
    const MIXED: [[usize; 4]; 8] = [
        [0, 4, 8, 12],
        [1, 5, 9, 13],
        [2, 6, 10, 14],
        [3, 7, 11, 15],
        [0, 5, 10, 15],
        [1, 6, 11, 12],
        [2, 7, 8, 13],
        [3, 4, 9, 14],
    ];

    let mut h = IV;
    h[0] ^= 0x0101_0040;
    let blocks = data.len().div_ceil(128).max(1);
    for block in 0..blocks {
        let part = &data[block * 128..data.len().min((block + 1) * 128)];
        let m: [u64; 16] = words(part);
        let mut v = [0u64; 16];
        v[..8].copy_from_slice(&h);
        v[8..].copy_from_slice(&IV);
        v[12] ^= (block * 128 + part.len()) as u64;
        if block + 1 == blocks {
            v[14] = !v[14];
        }
        for round in 0..12 {
            let order = ORDER[round % 10];
            for (n, [a, b, c, d]) in MIXED.into_iter().enumerate() {
                for (word, first, second) in [(order[2 * n], 32, 24), (order[2 * n + 1], 16, 63)] {
                    v[a] = v[a].wrapping_add(v[b]).wrapping_add(m[word]);
                    v[d] = (v[d] ^ v[a]).rotate_right(first);
                    v[c] = v[c].wrapping_add(v[d]);
                    v[b] = (v[b] ^ v[c]).rotate_right(second);
                }
            }
        }
        for (i, h) in h.iter_mut().enumerate() {
            *h ^= v[i] ^ v[i + 8];
        }
    }
    let mut out = [0; 64];
    for (part, word) in out.chunks_mut(8).zip(h) {
        part.copy_from_slice(&word.to_le_bytes());
    }
    out
}

fn base64(data: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            let letter = if i <= chunk.len() { LETTERS[(n >> (18 - 6 * i)) as usize & 63] } else { b'=' };
            out.push(char::from(letter));
        }
    }
    out
}

pub struct TestKey {
    id: [u8; 8],
    secret: Big,
    prefix: [u8; 32],
    public: [u8; 32],
}

impl TestKey {
    /// The same `seed` gives the same key, so a failing test can be run again.
    pub fn new(seed: u8) -> Self {
        let hash = sha512(&[&[seed; 32]]);
        let mut secret: Big = words(&hash[..32]);
        secret[0] &= !7;
        secret[3] = (secret[3] & (u64::MAX >> 2)) | (1 << 62);
        let mut prefix = [0; 32];
        prefix.copy_from_slice(&hash[32..]);
        Self { id: [seed; 8], secret, prefix, public: base_times(secret) }
    }

    /// The base64 line of a `minisign.pub`.
    pub fn public(&self) -> String {
        base64(&[&b"Ed"[..], &self.id, &self.public].concat())
    }

    fn ed25519(&self, message: &[u8]) -> Vec<u8> {
        let r = modulo_l(&words::<8>(&sha512(&[&self.prefix, message])));
        let point = base_times(r);
        let k = modulo_l(&words::<8>(&sha512(&[&point, &self.public, message])));
        let mut wide = mul(k, self.secret);
        let mut carry = false;
        for (i, word) in wide.iter_mut().enumerate() {
            let (first, one) = word.overflowing_add(r.get(i).copied().unwrap_or(0));
            let (second, two) = first.overflowing_add(u64::from(carry));
            (*word, carry) = (second, one || two);
        }
        [point, bytes(modulo_l(&wide))].concat()
    }

    /// A `.minisig` file as `minisign -S` writes it, hashed first.
    pub fn sign(&self, data: &[u8]) -> String {
        let signature = self.ed25519(&blake2b(data));
        let comment = "test only";
        let global = self.ed25519(&[&signature[..], comment.as_bytes()].concat());
        format!(
            "untrusted comment: made by a test\n{}\ntrusted comment: {comment}\n{}\n",
            base64(&[&b"ED"[..], &self.id, &signature].concat()),
            base64(&global)
        )
    }
}
