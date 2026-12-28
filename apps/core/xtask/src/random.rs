// MT19937 with the one-word seed initialization and 53-bit floats used by
// Python's Random. Keeping the original sequence preserves the drawings and bootstrap samples.
pub(crate) struct Random {
    state: [u32; 624],
    index: usize,
}

impl Random {
    pub(crate) fn new(seed: u32) -> Self {
        let mut state = [0_u32; 624];
        state[0] = 19_650_218;
        for i in 1..state.len() {
            state[i] = 1_812_433_253_u32
                .wrapping_mul(state[i - 1] ^ (state[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        let mut i = 1;
        for _ in 0..state.len() {
            let previous = state[i - 1];
            state[i] = (state[i] ^ (previous ^ (previous >> 30)).wrapping_mul(1_664_525))
                .wrapping_add(seed);
            Self::advance_seed(&mut state, &mut i);
        }
        for _ in 1..state.len() {
            let previous = state[i - 1];
            state[i] = (state[i] ^ (previous ^ (previous >> 30)).wrapping_mul(1_566_083_941))
                .wrapping_sub(i as u32);
            Self::advance_seed(&mut state, &mut i);
        }
        state[0] = 0x8000_0000;
        Self {
            index: state.len(),
            state,
        }
    }

    fn advance_seed(state: &mut [u32; 624], i: &mut usize) {
        *i += 1;
        if *i == state.len() {
            state[0] = state[state.len() - 1];
            *i = 1;
        }
    }

    fn word(&mut self) -> u32 {
        let n = self.state.len();
        if self.index == n {
            for i in 0..n {
                let combined =
                    (self.state[i] & 0x8000_0000) | (self.state[(i + 1) % n] & 0x7fff_ffff);
                self.state[i] = self.state[(i + 397) % n]
                    ^ (combined >> 1)
                    ^ ((combined & 1).wrapping_mul(0x9908_b0df));
            }
            self.index = 0;
        }
        let mut value = self.state[self.index];
        self.index += 1;
        value ^= value >> 11;
        value ^= (value << 7) & 0x9d2c_5680;
        value ^= (value << 15) & 0xefc6_0000;
        value ^ (value >> 18)
    }

    pub(crate) fn random(&mut self) -> f64 {
        let high = u64::from(self.word() >> 5);
        let low = u64::from(self.word() >> 6);
        ((high << 26) | low) as f64 / 9_007_199_254_740_992.0
    }

    pub(crate) fn uniform(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.random()
    }
}
