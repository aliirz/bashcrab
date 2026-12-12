//! CPython 3 `random.Random` parity (MT19937 + `init_by_array` seeding).
//!
//! Used so `--shuffle` matches mini-swe-agent:
//! `instances.sort(...); random.seed(42); random.shuffle(instances)`.

const N: usize = 624;
const M: usize = 397;
const MATRIX_A: u32 = 0x9908_b0df;
const UPPER_MASK: u32 = 0x8000_0000;
const LOWER_MASK: u32 = 0x7fff_ffff;

/// CPython-compatible Mersenne Twister (`_random.Random`).
#[derive(Clone, Debug)]
pub struct PythonRandom {
    mt: [u32; N],
    index: usize,
}

impl PythonRandom {
    /// Equivalent to `random.Random(seed)` / `random.seed(seed)` for a non-negative `int`.
    pub fn new(seed: u64) -> Self {
        let mut key = Vec::new();
        let mut n = seed;
        if n == 0 {
            key.push(0u32);
        } else {
            while n > 0 {
                key.push((n & 0xffff_ffff) as u32);
                n >>= 32;
            }
        }
        Self::from_key(&key)
    }

    fn from_key(key: &[u32]) -> Self {
        let mut mt = [0u32; N];
        mt[0] = 19650218;
        for i in 1..N {
            mt[i] = 1812433253u32
                .wrapping_mul(mt[i - 1] ^ (mt[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        let mut i = 1usize;
        let mut j = 0usize;
        let mut k = N.max(key.len());
        while k > 0 {
            mt[i] = (mt[i] ^ ((mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1664525)))
                .wrapping_add(key[j])
                .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
            k -= 1;
        }
        k = N - 1;
        while k > 0 {
            mt[i] = (mt[i] ^ ((mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1566083941)))
                .wrapping_sub(i as u32);
            i += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
            k -= 1;
        }
        mt[0] = 0x8000_0000;
        Self { mt, index: N }
    }

    fn twist(&mut self) {
        for i in 0..N {
            let x = (self.mt[i] & UPPER_MASK) | (self.mt[(i + 1) % N] & LOWER_MASK);
            let mut x_a = x >> 1;
            if !x.is_multiple_of(2) {
                x_a ^= MATRIX_A;
            }
            self.mt[i] = self.mt[(i + M) % N] ^ x_a;
        }
        self.index = 0;
    }

    /// `getrandbits(32)`.
    pub fn getrandbits32(&mut self) -> u32 {
        if self.index >= N {
            self.twist();
        }
        let mut y = self.mt[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^= y >> 18;
        y
    }

    /// CPython `Random.random()` — 53 bits of float in `[0, 1)`.
    pub fn random(&mut self) -> f64 {
        let a = self.getrandbits32() >> 5;
        let b = self.getrandbits32() >> 6;
        (a as f64 * 67108864.0 + b as f64) / 9007199254740992.0
    }

    /// CPython `_randbelow_with_getrandbits(n)` for `n > 0`.
    pub fn randbelow(&mut self, n: usize) -> usize {
        assert!(n > 0);
        // Lib/random.py: k = n.bit_length()  (NOT n-1)
        let k = usize::BITS - n.leading_zeros();
        loop {
            let r = if k == 0 {
                0usize
            } else if k <= 32 {
                (self.getrandbits32() as usize) >> (32 - k)
            } else {
                let mut v = 0usize;
                let mut bits = 0u32;
                while bits < k {
                    v |= (self.getrandbits32() as usize) << bits;
                    bits += 32;
                }
                v & ((1usize << k) - 1)
            };
            if r < n {
                return r;
            }
        }
    }

    /// In-place Fisher–Yates matching `random.shuffle`.
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.randbelow(i + 1);
            items.swap(i, j);
        }
    }
}

/// Sort-stable helper used by filter_instances: shuffle with seed 42 after caller sorts.
pub fn python_shuffle<T>(items: &mut [T], seed: u64) {
    let mut rng = PythonRandom::new(seed);
    rng.shuffle(items);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_42_matches_cpython_getrandbits32() {
        let mut r = PythonRandom::new(42);
        let got: Vec<u32> = (0..10).map(|_| r.getrandbits32()).collect();
        assert_eq!(
            got,
            vec![
                2746317213, 478163327, 107420369, 3184935163, 1181241943, 1051802512, 958682846,
                599310825, 3163119785, 440213415
            ]
        );
    }

    #[test]
    fn seed_42_matches_cpython_random_floats() {
        let mut r = PythonRandom::new(42);
        let got: Vec<f64> = (0..5).map(|_| r.random()).collect();
        let expect = [
            0.6394267984578837,
            0.025010755222666936,
            0.27502931836911926,
            0.22321073814882275,
            0.7364712141640124,
        ];
        for (a, b) in got.iter().zip(expect) {
            assert!((a - b).abs() < 1e-15, "{a} != {b}");
        }
    }

    #[test]
    fn shuffle_n10_matches_cpython() {
        let mut ids: Vec<_> = (0..10).map(|i| format!("id{i:03}")).collect();
        ids.sort();
        python_shuffle(&mut ids, 42);
        assert_eq!(
            ids,
            vec![
                "id007", "id003", "id002", "id008", "id005", "id006", "id009", "id004", "id000",
                "id001"
            ]
        );
    }
}
