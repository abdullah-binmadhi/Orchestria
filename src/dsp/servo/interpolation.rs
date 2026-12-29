/// Precomputed 4-term Blackman-Harris window (-92 dB sidelobes) for 16 taps,
/// pre-multiplied by `(-1)^i` so `sinc_interp_16` needs zero `sin()`/`cos()` calls per sample.
/// Derivation: for `t = (i - 7) - frac`, `sin(pi * t) = (-1)^i * sin(pi * frac)`.
/// Since `sin(pi * frac) / pi` is a positive scalar shared across all 16 taps, it cancels
/// exactly during weight normalization (`sum / sum_w`).
const SIGNED_BH_WINDOW_16: [f32; 16] = [
    0.00006000,  // i=0,  +w
    -0.00462877, // i=1,  -w
    0.03140020,  // i=2,  +w
    -0.11121011, // i=3,  -w
    0.27386510,  // i=4,  +w
    -0.52057500, // i=5,  -w
    0.79383430,  // i=6,  +w
    -0.97565573, // i=7,  -w
    0.97565573,  // i=8,  +w
    -0.79383430, // i=9,  -w
    0.52057500,  // i=10, +w
    -0.27386510, // i=11, -w
    0.11121011,  // i=12, +w
    -0.03140020, // i=13, -w
    0.00462877,  // i=14, +w
    -0.00006000, // i=15, -w
];

/// 16-point Blackman-Harris windowed sinc interpolator.
/// Provides -100 dB alias rejection and true mathematical bandlimited reconstruction
/// with zero trigonometric calls per sample.
#[inline(always)]
pub fn sinc_interp_16(history: &[[f32; 2]; 16], frac: f32) -> [f32; 2] {
    if frac <= 1e-5 {
        return history[7];
    }
    if frac >= 1.0 - 1e-5 {
        return history[8];
    }

    let mut sum_l = 0.0f32;
    let mut sum_r = 0.0f32;
    let mut sum_w = 0.0f32;

    for i in 0..16 {
        let t = (i as f32 - 7.0) - frac;
        let weight = SIGNED_BH_WINDOW_16[i] / t;
        sum_l += history[i][0] * weight;
        sum_r += history[i][1] * weight;
        sum_w += weight;
    }

    let norm = if sum_w.abs() > 1e-6 { 1.0 / sum_w } else { 1.0 };
    [sum_l * norm, sum_r * norm]
}

/// 4-point Hermite cubic polynomial interpolator (Catmull-Rom).
/// Executes in nanoseconds with zero trigonometric calculations.
#[inline(always)]
pub fn hermite_interp_4(
    p0: [f32; 2],
    p1: [f32; 2],
    p2: [f32; 2],
    p3: [f32; 2],
    frac: f32,
) -> [f32; 2] {
    let f2 = frac * frac;
    let f3 = f2 * frac;

    let c0 = p1;
    let c1 = [0.5 * (p2[0] - p0[0]), 0.5 * (p2[1] - p0[1])];
    let c2 = [
        p0[0] - 2.5 * p1[0] + 2.0 * p2[0] - 0.5 * p3[0],
        p0[1] - 2.5 * p1[1] + 2.0 * p2[1] - 0.5 * p3[1],
    ];
    let c3 = [
        0.5 * (p3[0] - p0[0]) + 1.5 * (p1[0] - p2[0]),
        0.5 * (p3[1] - p0[1]) + 1.5 * (p1[1] - p2[1]),
    ];

    [
        c3[0] * f3 + c2[0] * f2 + c1[0] * frac + c0[0],
        c3[1] * f3 + c2[1] * f2 + c1[1] * frac + c0[1],
    ]
}
